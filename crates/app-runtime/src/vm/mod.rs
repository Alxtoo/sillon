//! View-models (spec §3.1): all UI state and decisions, in plain Rust. Never import Slint here.

pub mod actions;
pub mod filter;
pub mod likes;
pub mod messages;
pub mod model;
pub mod nav;
pub mod organisation;
pub mod pages;
pub mod player;
pub mod ports;
pub mod rows;
pub mod search;

#[cfg(test)]
mod tests {
    #[test]
    fn view_models_do_not_use_renderer_types() {
        let needles = [
            concat!("sli", "nt::"),
            concat!("use sli", "nt"),
            concat!("sli", "nt!"),
        ];
        let uses_ui = |text: &str| {
            text.lines()
                .filter(|line| !line.trim_start().starts_with("//"))
                .any(|line| needles.iter().any(|needle| line.contains(needle)))
        };
        for sample in [
            concat!("use sli", "nt::Model;"),
            concat!("sli", "nt::Image"),
            concat!("sli", "nt! {}"),
        ] {
            assert!(uses_ui(sample), "the scan must detect UI use");
        }
        assert!(!uses_ui(concat!("// use sli", "nt::Model;")));
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/vm");
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let text = std::fs::read_to_string(&path).unwrap();
            assert!(!uses_ui(&text), "{} uses UI types", path.display());
        }
    }
}

pub mod smart_editor;
pub mod smart_tree;
pub mod stats_view;

#[cfg(test)]
mod account_boundary_tests;
