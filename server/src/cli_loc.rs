//! `hom-lsp loc-report` and `hom-lsp loc-sync`: localisation coverage and
//! missing-key stub generation.
//!
//! `loc-report <mod-root> [--json]` compares every language folder under
//! `localisation/` against the English keys and prints coverage counts.
//!
//! `loc-sync <mod-root> <lang> [--dry-run]` writes
//! `localisation/<lang>/zz_sync_l_<lang>.yml` containing every English key the
//! language is missing (with the English text as placeholder), BOM included.
//! An existing stub is only replaced when it carries the generated marker.

use crate::parser::loc_parser;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

fn loc_root(root: &Path) -> Option<PathBuf> {
    for name in ["localisation", "localization"] {
        let p = root.join(name);
        if p.is_dir() {
            return Some(p);
        }
    }
    None
}

fn yml_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in rd.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if ft.is_dir() {
            out.extend(yml_files(&path));
        } else if ft.is_file()
            && path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("yml"))
        {
            out.push(path);
        }
    }
    out
}

/// Lower-case key -> (original spelling, value).
fn read_language_folder(dir: &Path) -> BTreeMap<String, (String, String)> {
    let mut keys = BTreeMap::new();
    for file in yml_files(dir) {
        let Ok(content) = std::fs::read_to_string(&file) else {
            continue;
        };
        let path_str = file.to_string_lossy().to_string();
        let (map, _, _) = loc_parser::parse_loc_file(&content, &path_str);
        for entry in map.values() {
            keys.insert(
                entry.key.to_string().to_ascii_lowercase(),
                (entry.key.to_string(), entry.value.clone()),
            );
        }
    }
    keys
}

fn language_folders(root: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let Some(loc) = loc_root(root) else {
        return out;
    };
    let Ok(rd) = std::fs::read_dir(&loc) else {
        return out;
    };
    for entry in rd.flatten() {
        if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let header = format!("l_{}", name.to_ascii_lowercase());
        if loc_parser::VALID_LOC_LANGUAGES
            .iter()
            .any(|l| l.eq_ignore_ascii_case(&header))
        {
            out.push((name.to_ascii_lowercase(), entry.path()));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Coverage report. Returns the process exit code.
pub(crate) fn loc_report(root: &Path, json: bool) -> i32 {
    let Some(loc) = loc_root(root) else {
        eprintln!(
            "loc-report: no localisation/ folder under {}",
            root.display()
        );
        return 2;
    };
    let english_dir = loc.join("english");
    if !english_dir.is_dir() {
        eprintln!(
            "loc-report: no localisation/english folder under {}",
            root.display()
        );
        return 2;
    }
    let english = read_language_folder(&english_dir);
    let english_keys: Vec<String> = english.keys().cloned().collect();

    let mut languages: Vec<(String, Vec<String>)> = Vec::new();
    for (lang, dir) in language_folders(root) {
        if lang == "english" {
            continue;
        }
        let keys = read_language_folder(&dir);
        let missing: Vec<String> = english
            .iter()
            .filter(|(lower, _)| !keys.contains_key(*lower))
            .map(|(_, (orig, _))| orig.clone())
            .collect();
        languages.push((lang, missing));
    }

    if json {
        let obj = serde_json::json!({
            "english_keys": english_keys.len(),
            "languages": languages.iter().map(|(lang, missing)| {
                (lang.clone(), serde_json::json!({
                    "missing_count": missing.len(),
                    "missing": missing,
                }))
            }).collect::<serde_json::Map<String, serde_json::Value>>(),
        });
        println!("{}", serde_json::to_string(&obj).unwrap());
    } else {
        println!("English keys: {}", english_keys.len());
        for (lang, missing) in &languages {
            let translated = english_keys.len().saturating_sub(missing.len());
            let pct = if english_keys.is_empty() {
                0.0
            } else {
                100.0 * translated as f64 / english_keys.len() as f64
            };
            println!(
                "{}: {}/{} ({:.0}%), {} missing",
                lang,
                translated,
                english_keys.len(),
                pct,
                missing.len()
            );
        }
    }
    0
}

/// Missing-key stub generator. Returns the process exit code.
pub(crate) fn loc_sync(root: &Path, lang: &str, dry_run: bool) -> i32 {
    let lang = lang.to_ascii_lowercase();
    let header = format!("l_{}", lang);
    if !loc_parser::VALID_LOC_LANGUAGES
        .iter()
        .any(|l| l.eq_ignore_ascii_case(&header))
    {
        eprintln!("loc-sync: unknown language '{lang}'");
        return 2;
    }
    let Some(loc) = loc_root(root) else {
        eprintln!("loc-sync: no localisation/ folder under {}", root.display());
        return 2;
    };
    let english_dir = loc.join("english");
    if !english_dir.is_dir() {
        eprintln!(
            "loc-sync: no localisation/english folder under {}",
            root.display()
        );
        return 2;
    }
    let english = read_language_folder(&english_dir);
    let target_dir = loc.join(&lang);
    let existing_keys = if target_dir.is_dir() {
        read_language_folder(&target_dir)
            .into_keys()
            .collect::<BTreeSet<_>>()
    } else {
        BTreeSet::new()
    };
    let missing: Vec<(&String, &(String, String))> = english
        .iter()
        .filter(|(lower, _)| !existing_keys.contains(*lower))
        .collect();
    if missing.is_empty() {
        println!("loc-sync: {lang} has no missing keys");
        return 0;
    }

    let stub = target_dir.join(format!("zz_sync_l_{}.yml", lang));
    const MARKER: &str = "# Generated by hom-lsp loc-sync";
    if let Ok(prev) = std::fs::read_to_string(&stub) {
        if !prev.contains(MARKER) {
            eprintln!(
                "loc-sync: {} exists and was not generated by loc-sync; refusing to overwrite",
                stub.display()
            );
            return 2;
        }
    }

    let mut content = String::new();
    content.push('\u{feff}');
    content.push_str(MARKER);
    content.push('\n');
    content.push_str(&format!("{}:\n", header));
    for (_, (key, value)) in &missing {
        let escaped = value.replace('"', "\\\"").replace(['\r', '\n'], " ");
        content.push_str(&format!(" {}:0 \"{}\"\n", key, escaped));
    }

    if dry_run {
        println!(
            "loc-sync: would write {} ({} entries)",
            stub.display(),
            missing.len()
        );
        return 0;
    }
    if let Err(e) = std::fs::create_dir_all(&target_dir) {
        eprintln!("loc-sync: cannot create {}: {e}", target_dir.display());
        return 2;
    }
    if let Err(e) = std::fs::write(&stub, content) {
        eprintln!("loc-sync: cannot write {}: {e}", stub.display());
        return 2;
    }
    println!(
        "loc-sync: wrote {} ({} entries)",
        stub.display(),
        missing.len()
    );
    0
}
