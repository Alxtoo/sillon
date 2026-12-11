//! Release-only update signing (docs/release.md "Updates"). Not part of the app.
//!
//!   cargo run -p ytm-app-runtime --example update-sign -- keygen --out <secret key> --pub <public key>
//!   cargo run -p ytm-app-runtime --example update-sign -- sign --key <secret key> --file <setup.exe> --version <v>
//!
//! `keygen` writes an unencrypted Ed25519 minisign key pair, never over an existing file and never
//! inside any git worktree of this repository. `sign` signs the installer and writes `latest.json`
//! beside it. It signs only an installer whose own version (the ProductVersion that
//! packaging/installer.iss stamps) is `--version` and this checkout's version, then checks the
//! result with the app's own parser and verifier against `updates/public_key.txt`.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, bail, ensure};
use minisign::{KeyAlgorithm, KeyPair, PublicKey, SecretKeyBox};
use semver::Version;
use ytm_app_runtime::updates;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| -> anyhow::Result<PathBuf> {
        let at = args
            .iter()
            .position(|a| a == name)
            .with_context(|| format!("missing {name}"))?;
        Ok(PathBuf::from(
            args.get(at + 1)
                .with_context(|| format!("{name} needs a value"))?,
        ))
    };
    match args.first().map(String::as_str) {
        Some("keygen") => keygen(&flag("--out")?, &flag("--pub")?),
        Some("sign") => sign(
            &flag("--key")?,
            &flag("--file")?,
            &flag("--version")?.to_string_lossy(),
        ),
        _ => bail!(
            "usage: update-sign keygen --out <secret key> --pub <public key>\n       update-sign sign --key <secret key> --file <setup.exe> --version <version>"
        ),
    }
}

/// Every registered worktree of this repository. Without git the key paths cannot be checked, so
/// nothing is written or signed.
fn worktrees() -> anyhow::Result<Vec<PathBuf>> {
    let out = Command::new("git")
        // Inherited from a hook or shell, these would list another repository's worktrees.
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_COMMON_DIR")
        .args([
            "-C",
            env!("CARGO_MANIFEST_DIR"),
            "worktree",
            "list",
            "--porcelain",
        ])
        .output()
        .context("git is needed to keep update keys out of the repository")?;
    ensure!(
        out.status.success(),
        "git worktree list failed: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    );
    let roots = String::from_utf8(out.stdout)?
        .lines()
        .filter_map(|line| line.strip_prefix("worktree "))
        .map(|root| resolve(Path::new(root)))
        .collect::<anyhow::Result<Vec<_>>>()?;
    let here = resolve(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    ensure!(
        roots.iter().any(|root| here.starts_with(root)),
        "git did not list this checkout"
    );
    Ok(roots)
}

/// Absolute, with its longest existing ancestor canonicalized (links and 8.3 names resolved).
/// Creates nothing.
fn resolve(path: &Path) -> anyhow::Result<PathBuf> {
    let path = std::path::absolute(path)?;
    let mut tail = Vec::new();
    let mut existing = path.as_path();
    loop {
        if let Ok(found) = existing.canonicalize() {
            return Ok(tail.iter().rev().fold(found, |p, name| p.join(name)));
        }
        tail.push(
            existing
                .file_name()
                .with_context(|| format!("cannot resolve {}", path.display()))?,
        );
        existing = existing
            .parent()
            .with_context(|| format!("cannot resolve {}", path.display()))?;
    }
}

/// Key files must stay outside every worktree of this repository so they can never be committed.
fn outside_repo(path: &Path) -> anyhow::Result<PathBuf> {
    let resolved = resolve(path)?;
    // Windows paths are case-insensitive; folding everywhere only refuses more.
    let fold = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
    for root in worktrees()? {
        ensure!(
            !fold(&resolved).starts_with(fold(&root)),
            "refusing a key path inside the repository worktree {}: {}",
            root.display(),
            resolved.display()
        );
    }
    Ok(resolved)
}

fn create_new(path: &Path, text: &str) -> anyhow::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .with_context(|| format!("refusing to overwrite or create {}", path.display()))?;
    file.write_all(text.as_bytes())?;
    Ok(())
}

fn keygen(secret: &Path, public: &Path) -> anyhow::Result<()> {
    let secret = outside_repo(secret)?;
    let public = outside_repo(public)?;
    ensure!(secret != public, "--out and --pub must be different files");
    for path in [&secret, &public] {
        ensure!(!path.exists(), "refusing to overwrite {}", path.display());
    }
    let pair = KeyPair::generate_unencrypted_keypair(KeyAlgorithm::Ed25519)?;
    let public_text = pair.pk.to_box()?.into_string();
    updates::public_key(&public_text)
        .map_err(|_| anyhow::anyhow!("the new key is not an Ed25519 minisign key"))?;
    for path in [&secret, &public] {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
    }
    create_new(
        &secret,
        &pair
            .sk
            .to_box(Some("Sillon update secret key"))?
            .into_string(),
    )?;
    create_new(&public, &public_text)?;
    println!(
        "Secret key: {} (keep it private and backed up; never commit it)",
        secret.display()
    );
    println!("Public key: {}", public.display());
    println!(
        "Paste the public key file's contents into crates/app-runtime/src/updates/public_key.txt."
    );
    Ok(())
}

fn sign(secret: &Path, file: &Path, version: &str) -> anyhow::Result<()> {
    let version = Version::parse(version).context("--version is not semver")?;
    // Sign only the version Setup installs: packaging/installer.iss stamps the Cargo version that
    // tools/package.ps1 checked against the staged app, and this checkout's key and version must
    // be that release's.
    let file = &file
        .canonicalize()
        .with_context(|| format!("opening {}", file.display()))?;
    let stamped = product_version(file)?;
    ensure!(
        stamped == version.to_string(),
        "{} is version {stamped}, not --version {version}",
        file.display()
    );
    ensure!(
        version.to_string() == env!("CARGO_PKG_VERSION"),
        "this checkout is version {}, not {version}: sign from the release's checkout",
        env!("CARGO_PKG_VERSION")
    );
    let secret = outside_repo(secret)?;
    let sk = SecretKeyBox::from_string(&std::fs::read_to_string(&secret)?)?
        .into_unencrypted_secret_key()?;
    ensure!(
        sk.algorithm() == KeyAlgorithm::Ed25519,
        "the update signing key must be Ed25519"
    );
    let pk = PublicKey::from_secret_key(&sk)?;
    let app_key = updates::public_key(updates::PUBLIC_KEY_TEXT).map_err(|_| {
        anyhow::anyhow!("crates/app-runtime/src/updates/public_key.txt has no Ed25519 public key")
    })?;
    let data = std::fs::read(file).with_context(|| format!("reading {}", file.display()))?;
    ensure!(
        data.len() <= updates::MAX_INSTALLER,
        "the installer exceeds the app's download cap"
    );
    let signature = minisign::sign(
        Some(&pk),
        &sk,
        data.as_slice(),
        Some(&updates::trusted_comment(&version)),
        Some("Sillon update installer signature"),
    )?
    .into_string();
    let name = file
        .file_name()
        .and_then(|n| n.to_str())
        .context("the installer name is not UTF-8")?;
    let manifest = serde_json::json!({
        "version": version.to_string(),
        "notes": format!("https://github.com/Alxtoo/sillon/releases/tag/v{version}"),
        "pub_date": pub_date(),
        "url": format!("https://github.com/Alxtoo/sillon/releases/download/v{version}/{name}"),
        "signature": signature,
    });
    let text = serde_json::to_string_pretty(&manifest)?;
    // The app must accept what we publish, with the key it was built with.
    let parsed = updates::parse_manifest(text.as_bytes(), &Version::new(0, 0, 0))
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .context("the manifest version is not newer than 0.0.0")?;
    updates::verify(&app_key, &data, &parsed.signature, &parsed.version).map_err(|_| {
        anyhow::anyhow!(
            "the signing key does not match crates/app-runtime/src/updates/public_key.txt"
        )
    })?;
    let out = file.with_file_name("latest.json");
    std::fs::write(&out, text)?;
    println!("Manifest: {}", out.display());
    Ok(())
}

/// UTC date, informational only.
fn pub_date() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    ytm_core::history::stats::CivilDate::from_ordinal((secs / 86_400) as i64).iso()
}

/// The ProductVersion string of a Windows executable's version resource.
#[cfg(windows)]
fn product_version(file: &Path) -> anyhow::Result<String> {
    use windows::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
    };
    use windows::core::HSTRING;
    let name = HSTRING::from(file.as_os_str());
    // SAFETY: a NUL-terminated path; the optional handle out-parameter is unused.
    let size = unsafe { GetFileVersionInfoSizeW(&name, None) };
    ensure!(size > 0, "{} has no version resource", file.display());
    let mut data = vec![0u8; size as usize];
    // SAFETY: `data` is `size` bytes long.
    unsafe { GetFileVersionInfoW(&name, None, size, data.as_mut_ptr().cast()) }
        .with_context(|| format!("reading the version of {}", file.display()))?;
    let value = |sub: &str| -> Option<(*const u16, usize)> {
        let mut ptr = std::ptr::null_mut();
        let mut len = 0u32;
        // SAFETY: `data` holds the version block read above and outlives the returned pointer.
        let found = unsafe {
            VerQueryValueW(
                data.as_ptr().cast(),
                &HSTRING::from(sub),
                &mut ptr,
                &mut len,
            )
        };
        (found.as_bool() && !ptr.is_null()).then_some((ptr.cast_const().cast(), len as usize))
    };
    // Translation: (language, code page) pairs of u16, its length in bytes.
    let (pair, _) = value(r"\VarFileInfo\Translation")
        .filter(|&(_, len)| len >= 4)
        .with_context(|| format!("{} has no version translation", file.display()))?;
    // SAFETY: at least two u16 values were found above.
    let (language, code_page) = unsafe { (*pair, *pair.add(1)) };
    let (text, chars) = value(&format!(
        r"\StringFileInfo\{language:04x}{code_page:04x}\ProductVersion"
    ))
    .with_context(|| format!("{} has no ProductVersion", file.display()))?;
    // SAFETY: a string value of `chars` UTF-16 units inside `data`.
    let text = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, chars) });
    // Inno Setup pads its version strings with spaces.
    Ok(text
        .split('\0')
        .next()
        .unwrap_or_default()
        .trim()
        .to_owned())
}

#[cfg(not(windows))]
fn product_version(_: &Path) -> anyhow::Result<String> {
    bail!("signing reads the installer's Windows version resource; run it on Windows")
}
