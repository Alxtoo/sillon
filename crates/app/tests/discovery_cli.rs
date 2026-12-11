//! The synthetic CLI exits before account paths, logging, services or GUI initialization.
use std::process::Command;

fn sim(mode: &str, signals: &str) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_ytm-revamped-cli"))
        .args([
            "shuffle-sim",
            "--mode",
            mode,
            "--signals",
            signals,
            "--tracks",
            "200",
            "--artists",
            "12",
            "--dupes",
            "0",
            "--suggested",
            "0",
            "--seed",
            "42",
            "--show",
            "200",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn discovery_cli_reports_bias_and_spacing_and_empty_matches_balanced() {
    let balanced = sim("balanced", "none");
    let empty = sim("discovery", "none");
    assert_eq!(
        balanced.lines().take(200).collect::<Vec<_>>(),
        empty.lines().take(200).collect::<Vec<_>>()
    );
    let discovery = sim("discovery", "synthetic");
    assert!(discovery.contains("adjacent_same_artist=0"));
    assert!(discovery.contains("users_before_suggestions=true"));
    let line = discovery.lines().last().unwrap();
    let positions: Vec<f64> = line
        .split_whitespace()
        .map(|field| field.split_once('=').unwrap().1.parse().unwrap())
        .collect();
    assert!(line.starts_with("never_played_mean_position="));
    assert!(line.contains("often_played_mean_position="));
    assert!(positions[0] + 50. < positions[1], "{line}");
    let again = sim("discovery", "synthetic");
    assert_eq!(
        discovery.lines().take(200).collect::<Vec<_>>(),
        again.lines().take(200).collect::<Vec<_>>()
    );
}
