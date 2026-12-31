//! `hom-lsp errlog`: triage HOI4 `error.log`.
//!
//! `hom-lsp errlog [<log-path>] [--json] [--top N]` parses the log (discovered
//! from the native per-platform user directory when no path is given),
//! counts entries per category, normalises digits in messages so repeats
//! group together, and prints the most frequent groups.

use std::path::PathBuf;

fn normalize_message(message: &str) -> String {
    // Quoted literals collapse to "X" so `Unknown modifier: foo` and
    // `Unknown modifier: bar` land in one group.
    let mut unquoted = String::with_capacity(message.len());
    let mut in_quote = false;
    for c in message.chars() {
        if c == '"' {
            if !in_quote {
                unquoted.push('"');
            }
            in_quote = !in_quote;
            if !in_quote {
                unquoted.push('"');
            }
            continue;
        }
        if in_quote {
            continue;
        }
        unquoted.push(c);
    }
    // Path-like tokens collapse to <file>; digit runs collapse to #.
    let mut out = String::with_capacity(unquoted.len());
    for token in unquoted.split_whitespace() {
        let lower = token.to_ascii_lowercase();
        let is_path = token.contains('/')
            || token.contains('\\')
            || [".txt", ".yml", ".gui", ".gfx", ".asset", ".mod", ".info"]
                .iter()
                .any(|ext| lower.trim_end_matches('"').ends_with(ext));
        if !out.is_empty() {
            out.push(' ');
        }
        if is_path {
            out.push_str("<file>");
            continue;
        }
        let mut last_digit = false;
        for c in token.chars() {
            if c.is_ascii_digit() {
                if !last_digit {
                    out.push('#');
                }
                last_digit = true;
            } else {
                out.push(c);
                last_digit = false;
            }
        }
    }
    out
}

pub(crate) fn errlog(path: Option<PathBuf>, json: bool, top: usize) -> i32 {
    let log_path = path.or_else(|| crate::error_log::discover_error_log(None));
    let Some(log_path) = log_path else {
        eprintln!("errlog: no error.log found (pass the log path explicitly)");
        return 2;
    };
    let bytes = match std::fs::read(&log_path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("errlog: cannot read {}: {e}", log_path.display());
            return 2;
        }
    };
    let text = String::from_utf8_lossy(&bytes);
    let entries = crate::error_log::parse_error_log(&text);

    let mut errors = 0usize;
    let mut warnings = 0usize;
    let mut anchored = 0usize;
    let mut categories: std::collections::BTreeMap<&'static str, usize> =
        std::collections::BTreeMap::new();
    let mut groups: std::collections::HashMap<(String, &'static str), usize> =
        std::collections::HashMap::new();
    for e in &entries {
        match e.severity {
            crate::error_log::LogSeverity::Error => errors += 1,
            crate::error_log::LogSeverity::Warning => warnings += 1,
        }
        if e.file.is_some() && e.line.is_some() {
            anchored += 1;
        }
        *categories.entry(e.category).or_default() += 1;
        *groups
            .entry((normalize_message(&e.message), e.category))
            .or_default() += 1;
    }
    let mut group_list: Vec<(usize, String, &'static str)> = groups
        .into_iter()
        .map(|((msg, cat), count)| (count, msg, cat))
        .collect();
    group_list.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let group_list: Vec<(usize, String, &'static str)> = group_list.into_iter().take(top).collect();

    if json {
        let payload = serde_json::json!({
            "log": log_path.display().to_string(),
            "entries": entries.len(),
            "errors": errors,
            "warnings": warnings,
            "anchored": anchored,
            "categories": categories,
            "groups": group_list.iter().map(|(count, message, category)| {
                serde_json::json!({"count": count, "category": category, "message": message})
            }).collect::<Vec<_>>(),
        });
        println!("{}", serde_json::to_string(&payload).unwrap_or_default());
    } else {
        println!("log: {}", log_path.display());
        println!(
            "entries: {} (errors {}, warnings {}), anchored {}",
            entries.len(),
            errors,
            warnings,
            anchored
        );
        println!("categories:");
        for (cat, count) in &categories {
            println!("  {cat}: {count}");
        }
        println!("top groups:");
        for (count, message, category) in &group_list {
            println!("  {count:>5}  [{category}] {message}");
        }
    }
    0
}
