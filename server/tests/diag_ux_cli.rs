//! Diagnostic-UX CLI flags: --min-severity, --fail-on, --ignore-code,
//! --baseline/--write-baseline, and the `explain` subcommand.

use std::path::{Path, PathBuf};
use std::process::Command;

fn fixture(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("hom-diagux-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("common/characters");
    std::fs::create_dir_all(&dir).expect("fixture dir");
    let file = dir.join("zz_test.txt");
    std::fs::write(
        &file,
        "characters = {\n\
         \tZZ_admiral = {\n\
         \t\tname = ZZ_admiral\n\
         \t\tnavy_leader = {\n\
         \t\t\tskill = 4\n\
         \t\t\tplanning_skill = 2\n\
         \t\t}\n\
         \t}\n\
         }\n",
    )
    .expect("fixture file");
    file
}

fn analyze(file: &Path, extra: &[&str]) -> (Option<i32>, serde_json::Value) {
    let out = Command::new(env!("CARGO_BIN_EXE_hom-lsp"))
        .arg("analyze")
        .arg(file)
        .arg("--no-game")
        .arg("--json")
        .args(extra)
        .output()
        .expect("run hom-lsp analyze");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let json = serde_json::from_str(&stdout).unwrap_or_else(|e| {
        panic!(
            "stdout is not JSON ({e}): {stdout}\nstderr: {}",
            String::from_utf8_lossy(&out.stderr)
        )
    });
    (out.status.code(), json)
}

fn diag_count(json: &serde_json::Value) -> usize {
    json["diagnostics"].as_array().map_or(0, |a| a.len())
}

#[test]
fn ignore_code_and_min_severity_filter_diagnostics() {
    let file = fixture("ignore");
    let (code, json) = analyze(&file, &["--ignore-code", "hom1005"]);
    assert_eq!(code, Some(0), "{json}");
    assert_eq!(diag_count(&json), 0);

    let (code, json) = analyze(&file, &["--min-severity", "error"]);
    assert_eq!(
        code,
        Some(0),
        "a warning is below --min-severity error: {json}"
    );
    assert_eq!(diag_count(&json), 0);
}

#[test]
fn fail_on_threshold_controls_the_exit_code() {
    let file = fixture("failon");
    let (code, json) = analyze(&file, &["--fail-on", "error"]);
    assert!(
        diag_count(&json) > 0,
        "the diagnostic is still printed: {json}"
    );
    assert_eq!(code, Some(0), "--fail-on error ignores warnings");

    let (code, _) = analyze(&file, &["--fail-on", "warning"]);
    assert_eq!(code, Some(1));
}

#[test]
fn baseline_write_then_filter_roundtrip() {
    let file = fixture("baseline");
    let baseline =
        std::env::temp_dir().join(format!("hom-diagux-base-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&baseline);

    let (code, _) = analyze(&file, &["--write-baseline", baseline.to_str().unwrap()]);
    assert_eq!(
        code,
        Some(0),
        "--write-baseline accepts the current findings"
    );
    assert!(baseline.exists(), "baseline file written");

    let (code, json) = analyze(&file, &["--baseline", baseline.to_str().unwrap()]);
    assert_eq!(code, Some(0));
    assert_eq!(diag_count(&json), 0, "baselined diagnostics are filtered");

    let (code, _) = analyze(&file, &[]);
    assert_eq!(
        code,
        Some(1),
        "without the baseline the diagnostic still fails"
    );
    let _ = std::fs::remove_file(&baseline);
}

#[test]
fn explain_subcommand_prints_the_code_description() {
    let out = Command::new(env!("CARGO_BIN_EXE_hom-lsp"))
        .args(["explain", "HOM1005"])
        .output()
        .expect("run hom-lsp explain");
    assert_eq!(out.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("WRONG_LEADER_ROLE_SKILL"), "{stdout}");
    assert!(stdout.contains("different leader role"), "{stdout}");

    let out = Command::new(env!("CARGO_BIN_EXE_hom-lsp"))
        .args(["explain", "NOPE999"])
        .output()
        .expect("run hom-lsp explain");
    assert_eq!(out.status.code(), Some(2));
}
