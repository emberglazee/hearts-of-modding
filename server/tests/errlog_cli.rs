//! `hom-lsp errlog`: hermetic CLI test over a fixture log file.

use std::process::Command;

#[test]
fn errlog_groups_and_counts_entries() {
    let path = std::env::temp_dir().join(format!("hom-errlog-{}.log", std::process::id()));
    std::fs::write(
        &path,
        "[05:50:45][no_game_date]: Invalid supported_version in  file: mod/ugc_1.mod line: 7\r\n\
         [05:50:51][no_game_date]: Error: \"Unknown modifier: foo\" in file: \"common/ideas/a.txt\" near line: 21\r\n\
         [05:50:52][no_game_date]: Error: \"Unknown modifier: bar\" in file: \"common/ideas/b.txt\" near line: 41\r\n\
         [05:50:53][no_game_date]: common/buildings/00_buildings.txt:254 something is wrong\r\n",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_hom-lsp"))
        .args(["errlog", path.to_str().unwrap(), "--json", "--top", "2"])
        .output()
        .expect("run hom-lsp errlog");
    assert_eq!(out.status.code(), Some(0));
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).expect("stdout is JSON");
    assert_eq!(json["entries"], 4);
    assert_eq!(json["anchored"], 4);
    assert_eq!(json["categories"]["descriptor"], 1);
    assert_eq!(json["categories"]["modifier"], 2);
    let groups = json["groups"].as_array().expect("groups");
    assert_eq!(groups.len(), 2);
    assert_eq!(
        groups[0]["count"], 2,
        "the two Unknown modifier lines group together"
    );
    assert_eq!(groups[0]["category"], "modifier");
    assert!(groups[0]["message"].as_str().unwrap().contains("in file:"));
    let _ = std::fs::remove_file(&path);
}
