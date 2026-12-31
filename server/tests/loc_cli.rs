//! `hom-lsp loc-report` / `loc-sync`: hermetic CLI integration tests.
//! Spawns the shipped binary against a temp fixture mod (no game install).

use std::path::PathBuf;
use std::process::Command;

fn fixture(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("hom-loc-cli-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("localisation/english")).unwrap();
    std::fs::create_dir_all(root.join("localisation/russian")).unwrap();
    std::fs::write(
        root.join("localisation/english/keys_l_english.yml"),
        "\u{feff}l_english:\n key_a:0 \"Alpha\"\n key_b:0 \"Beta\"\n key_c:0 \"Gamma\"\n",
    )
    .unwrap();
    std::fs::write(
        root.join("localisation/russian/keys_l_russian.yml"),
        "\u{feff}l_russian:\n key_a:0 \"Альфа\"\n",
    )
    .unwrap();
    root
}

fn run(args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_hom-lsp"))
        .args(args)
        .output()
        .expect("run hom-lsp");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

#[test]
fn loc_report_json_counts_missing_keys() {
    let root = fixture("report");
    let (code, stdout, _) = run(&["loc-report", root.to_str().unwrap(), "--json"]);
    assert_eq!(code, Some(0));
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(json["english_keys"], 3);
    assert_eq!(json["languages"]["russian"]["missing_count"], 2);
    let missing: Vec<&str> = json["languages"]["russian"]["missing"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(missing, vec!["key_b", "key_c"]);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn loc_sync_writes_bom_stub_and_refuses_non_stub() {
    let root = fixture("sync");
    let (code, _, _) = run(&["loc-sync", root.to_str().unwrap(), "russian", "--dry-run"]);
    assert_eq!(code, Some(0));
    let stub = root.join("localisation/russian/zz_sync_l_russian.yml");
    assert!(!stub.exists(), "dry-run must not write");

    let (code, _, _) = run(&["loc-sync", root.to_str().unwrap(), "russian"]);
    assert_eq!(code, Some(0));
    let bytes = std::fs::read(&stub).unwrap();
    assert!(bytes.starts_with(&[0xEF, 0xBB, 0xBF]), "stub needs a BOM");
    let text = String::from_utf8_lossy(&bytes[3..]).to_string();
    assert!(text.contains("l_russian:"));
    assert!(text.contains(" key_b:0 \"Beta\""));
    assert!(text.contains(" key_c:0 \"Gamma\""));

    std::fs::write(&stub, "\u{feff}l_russian:\n key_x:0 \"hand written\"\n").unwrap();
    let (code, _, stderr) = run(&["loc-sync", root.to_str().unwrap(), "russian"]);
    assert_eq!(
        code,
        Some(2),
        "must refuse to overwrite a hand-written file"
    );
    assert!(stderr.contains("refusing"));
    let _ = std::fs::remove_dir_all(&root);
}
