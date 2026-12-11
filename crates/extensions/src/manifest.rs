use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const MAX_MANIFEST: u64 = 16 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Capability {
    #[serde(rename = "events.track")]
    Track,
    #[serde(rename = "events.playback")]
    Playback,
    #[serde(rename = "events.position")]
    Position,
    #[serde(rename = "read.queue")]
    ReadQueue,
    #[serde(rename = "commands.playback")]
    ControlPlayback,
    #[serde(rename = "commands.queue")]
    ControlQueue,
}

impl Capability {
    pub fn description(self) -> &'static str {
        match self {
            Self::Track => "see what's playing",
            Self::Playback => "see playback state",
            Self::Position => "see playback position",
            Self::ReadQueue => "read the queue",
            Self::ControlPlayback => "control playback",
            Self::ControlQueue => "add songs to the queue",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub api_version: u32,
    #[serde(default)]
    pub description: String,
    pub node: Option<String>,
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    pub capabilities: BTreeSet<Capability>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Consent {
    pub enabled: bool,
    pub capabilities: BTreeSet<Capability>,
}
pub type Preferences = BTreeMap<String, Consent>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Validated {
    pub manifest: Manifest,
    pub folder: PathBuf,
    pub executable: PathBuf,
}

#[derive(Debug, Clone)]
pub struct Discovered {
    pub id: String,
    pub result: Result<Validated, &'static str>,
}

pub fn valid_id(id: &str) -> bool {
    (3..=40).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn text(value: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&value.chars().count()) && !value.chars().any(char::is_control)
}

pub fn no_reparse(path: &Path) -> Result<(), &'static str> {
    let meta = std::fs::symlink_metadata(path).map_err(|_| "Cannot read extension files")?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err("Reparse points are not allowed");
        }
    }
    if meta.file_type().is_symlink() {
        return Err("Symbolic links are not allowed");
    }
    Ok(())
}

// Bound directory traversal as well as manifest size; never follow junctions.
fn check_tree(root: &Path) -> Result<(), &'static str> {
    let mut pending = vec![root.to_path_buf()];
    let mut count = 0;
    while let Some(path) = pending.pop() {
        count += 1;
        if count > 4096 {
            return Err("Extension has too many files (maximum 4096)");
        }
        no_reparse(&path)?;
        if path.is_dir() {
            for entry in std::fs::read_dir(path).map_err(|_| "Cannot read extension folder")? {
                pending.push(entry.map_err(|_| "Cannot read extension folder")?.path());
                if pending.len() + count > 4096 {
                    return Err("Extension has too many files (maximum 4096)");
                }
            }
        }
    }
    Ok(())
}

pub fn validate(folder: &Path) -> Result<Validated, &'static str> {
    check_tree(folder)?;
    let folder = folder
        .canonicalize()
        .map_err(|_| "Cannot resolve extension folder")?;
    let path = folder.join("extension.toml");
    let file = std::fs::File::open(path).map_err(|_| "Missing extension.toml")?;
    let mut bytes = Vec::new();
    file.take(MAX_MANIFEST + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Cannot read manifest")?;
    if bytes.len() as u64 > MAX_MANIFEST {
        return Err("Manifest exceeds 16 KiB");
    }
    let m: Manifest =
        toml::from_str(std::str::from_utf8(&bytes).map_err(|_| "Manifest is not UTF-8")?)
            .map_err(|_| "Invalid manifest: check fields, types and capabilities")?;
    if !valid_id(&m.id) || folder.file_name().and_then(|n| n.to_str()) != Some(&m.id) {
        return Err("ID must match folder and use 3–40 lowercase letters, digits or hyphens");
    }
    if !text(&m.name, 1, 60) || !text(&m.description, 0, 200) {
        return Err("Name or description is invalid or too long");
    }
    if !text(&m.version, 1, 60) {
        return Err("Version must be 1–60 printable characters");
    }
    if m.api_version != 1 {
        return Err("Unsupported API version (expected 1)");
    }
    if m.args.len() > 16 || m.args.iter().any(|a| !text(a, 0, 200)) {
        return Err("Arguments must be at most 16 printable strings of at most 200 characters");
    }
    let entry = match (&m.node, &m.command) {
        (Some(p), None) | (None, Some(p)) => p,
        _ => return Err("Specify exactly one of node or command"),
    };
    let relative = Path::new(entry);
    if entry.is_empty()
        || entry.contains([':', '\0'])
        || relative
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
        || entry.split(['/', '\\']).any(|p| p == ".." || p == ".")
    {
        return Err("Entry path must be relative without dot or parent components");
    }
    let executable = folder
        .join(relative)
        .canonicalize()
        .map_err(|_| "Entry file is missing")?;
    if !executable.starts_with(&folder) || !executable.is_file() {
        return Err("Entry file must stay inside the extension folder");
    }
    if m.command.is_some() && executable.extension().and_then(|s| s.to_str()) != Some("exe") {
        return Err("Native command must be an .exe file");
    }
    Ok(Validated {
        manifest: m,
        folder,
        executable,
    })
}

pub fn scan(root: &Path) -> Vec<Discovered> {
    if no_reparse(root).is_err() {
        return Vec::new();
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    entries
        .take(20)
        .filter_map(Result::ok)
        .map(|e| Discovered {
            id: e.file_name().to_string_lossy().into_owned(),
            result: validate(&e.path()),
        })
        .collect()
}

pub fn reconcile(preferences: &mut Preferences, discovered: &[Discovered]) {
    for (id, consent) in preferences {
        if !discovered.iter().any(|d| {
            &d.id == id
                && d.result
                    .as_ref()
                    .is_ok_and(|v| v.manifest.capabilities == consent.capabilities)
        }) {
            consent.enabled = false;
        }
    }
}
