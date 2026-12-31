//! HOI4 `error.log` ingestion: discovery, parsing and publication.
//!
//! The game writes `logs/error.log` into its user directory (overwritten per
//! launch). Lines carry a `[HH:MM:SS][source]:` preamble and often a script
//! location, either `in file: "path" near line: N` / `file: path line: N` or a
//! bare `path.ext:123` token. Entries that resolve to a file inside a
//! workspace root are published as diagnostics with source `HOI4 error.log`
//! and code `errorlog/<category>`; this never replaces the HOM diagnostics on
//! the same URI (the diagnostics service merges both per URI).

use crate::backend::Backend;
use crate::lsp::handler::ErrorLogStatusNotification;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use tower_lsp_server::ls_types::{
    Diagnostic, DiagnosticSeverity, NumberOrString, Position, Range, Uri,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum LogSeverity {
    Error,
    Warning,
}

pub(crate) struct LogEntry {
    pub severity: LogSeverity,
    pub message: String,
    pub file: Option<String>,
    /// 1-based line number from the log.
    pub line: Option<u32>,
    pub category: &'static str,
}

/// Parse an error.log body into entries. Handles the `[HH:MM:SS][source]:`
/// preamble, optional `[E]`/`[W]` tags, the `file: ... line: N` and
/// `path.ext:N` anchors, and multi-line `Script system error!` blocks.
pub(crate) fn parse_error_log(text: &str) -> Vec<LogEntry> {
    let mut out: Vec<LogEntry> = Vec::new();
    let mut pending_msg: Option<String> = None;
    let mut pending_anchor: Option<(String, Option<u32>)> = None;
    let mut pending_open = false;

    let flush = |out: &mut Vec<LogEntry>,
                 pending_open: &mut bool,
                 pending_msg: &mut Option<String>,
                 pending_anchor: &mut Option<(String, Option<u32>)>| {
        if *pending_open {
            if let Some(msg) = pending_msg.take() {
                let (file, line) = pending_anchor
                    .take()
                    .map_or((None, None), |(f, l)| (Some(f), l));
                out.push(LogEntry {
                    severity: LogSeverity::Error,
                    category: classify(&msg),
                    message: msg,
                    file,
                    line,
                });
            } else {
                *pending_anchor = None;
            }
            *pending_open = false;
        }
    };

    for raw in text.lines() {
        let line = raw.trim_end_matches('\r');
        if line.trim().is_empty() {
            flush(
                &mut out,
                &mut pending_open,
                &mut pending_msg,
                &mut pending_anchor,
            );
            continue;
        }
        if let Some((severity, body)) = split_preamble(line) {
            flush(
                &mut out,
                &mut pending_open,
                &mut pending_msg,
                &mut pending_anchor,
            );
            if body.starts_with("Script system error") {
                pending_open = true;
                pending_msg = None;
                pending_anchor = None;
                continue;
            }
            let (file, line_no) = extract_anchor(body);
            out.push(LogEntry {
                severity,
                category: classify(body),
                message: body.to_string(),
                file,
                line: line_no,
            });
            continue;
        }
        // Continuation line of a multi-line block.
        if pending_open {
            if let Some(pos) = body_ci_find(line, "script location:") {
                let rest = &line[pos + "script location:".len()..];
                let (file, line_no) = extract_anchor(rest);
                if let Some(f) = file {
                    pending_anchor = Some((f, line_no));
                }
            }
            if let Some(pos) = body_ci_find(line, "error:") {
                pending_msg = Some(line[pos + "error:".len()..].trim().to_string());
            }
        }
    }
    flush(
        &mut out,
        &mut pending_open,
        &mut pending_msg,
        &mut pending_anchor,
    );
    out
}

/// Split the `[..][..]:` preamble, returning severity and body.
fn split_preamble(line: &str) -> Option<(LogSeverity, &str)> {
    let mut rest = line;
    let mut sev = LogSeverity::Error;
    loop {
        let trimmed = rest;
        if !trimmed.starts_with('[') {
            break;
        }
        let close = trimmed.find(']')?;
        let tag = &trimmed[1..close];
        if tag.eq_ignore_ascii_case("E") {
            sev = LogSeverity::Error;
        } else if tag.eq_ignore_ascii_case("W") {
            sev = LogSeverity::Warning;
        }
        rest = &trimmed[close + 1..];
        if let Some(after) = rest.strip_prefix(':') {
            return Some((sev, after.trim_start()));
        }
    }
    None
}

fn extract_anchor(body: &str) -> (Option<String>, Option<u32>) {
    // `file: "x" near line: N` / `file: x line: N`
    if let Some(pos) = body_ci_find(body, "file:") {
        let after = body[pos + "file:".len()..].trim_start();
        let (path, rest) = if let Some(stripped) = after.strip_prefix('"') {
            match stripped.find('"') {
                Some(end) => (&stripped[..end], &stripped[end + 1..]),
                None => (stripped, ""),
            }
        } else {
            let end = after
                .find(|c: char| c.is_whitespace())
                .unwrap_or(after.len());
            (&after[..end], &after[end..])
        };
        if looks_like_path(path) {
            return (Some(path.to_string()), find_line_number(rest));
        }
    }
    // Bare `path.ext:123` token.
    for ext in [
        ".txt:", ".yml:", ".gui:", ".gfx:", ".asset:", ".mod:", ".info:",
    ] {
        if let Some(pos) = body_ci_find(body, ext) {
            let bytes = body.as_bytes();
            let mut start = pos;
            while start > 0
                && !bytes[start - 1].is_ascii_whitespace()
                && bytes[start - 1] != b'"'
                && bytes[start - 1] != b'('
            {
                start -= 1;
            }
            let path = &body[start..pos + ext.len() - 1];
            let digits_start = pos + ext.len();
            let digits_end = body[digits_start..]
                .find(|c: char| !c.is_ascii_digit())
                .map(|i| digits_start + i)
                .unwrap_or(body.len());
            if digits_end > digits_start {
                if let Ok(n) = body[digits_start..digits_end].parse::<u32>() {
                    return (Some(path.to_string()), Some(n));
                }
            }
        }
    }
    (None, None)
}

fn find_line_number(rest: &str) -> Option<u32> {
    let lower = rest.to_ascii_lowercase();
    let mut idx = lower.find("line:")?;
    let mut after = &lower[idx + "line:".len()..];
    if !after.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        // also accept `line 7`
        if let Some(pos2) = lower.find("line ") {
            idx = pos2;
            after = &lower[idx + "line ".len()..];
        }
    }
    let after = after.trim_start();
    let end = after
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(after.len());
    after[..end].parse::<u32>().ok()
}

fn looks_like_path(path: &str) -> bool {
    !path.is_empty() && (path.contains('.') || path.contains('/') || path.contains('\\'))
}

/// Case-insensitive search returning a byte index in `haystack`.
fn body_ci_find(haystack: &str, needle: &str) -> Option<usize> {
    haystack
        .to_ascii_lowercase()
        .find(&needle.to_ascii_lowercase())
}

pub(crate) fn classify(message: &str) -> &'static str {
    let m = message.to_ascii_lowercase();
    if m.contains("localisation") || m.contains("localization") {
        "localisation"
    } else if m.contains("unknown modifier") || m.contains("invalid modifier") {
        "modifier"
    } else if m.contains("unexpected token")
        || m.contains("malformed token")
        || m.contains("parsing error")
        || m.contains("parse error")
    {
        "syntax"
    } else if m.contains("descriptor") || m.contains("supported_version") {
        "descriptor"
    } else if m.contains("sprite")
        || m.contains("texture")
        || m.contains(".gfx")
        || m.contains("interface")
    {
        "gfx"
    } else if m.contains("invalid database object")
        || m.contains("unknown effect")
        || m.contains("unknown trigger")
        || m.contains("invalid effect")
        || m.contains("invalid trigger")
        || m.contains("invalid event target")
        || m.contains("unset event target")
        || m.contains("invalid scope")
        || m.contains("unknown scope")
    {
        "script"
    } else if m.contains("ai tried") || m.contains("ai ") {
        "ai"
    } else {
        "other"
    }
}

/// Locate the game's `error.log`: launcher-settings `gameDataPath`, the Steam
/// Proton prefix next to the game install, then the native per-platform user
/// directories.
pub(crate) fn discover_error_log(game_path: Option<&str>) -> Option<PathBuf> {
    if let Some(gp) = game_path {
        let game = Path::new(gp);
        if let Some(p) = launcher_settings_log_path(game) {
            if p.is_file() {
                return Some(p);
            }
        }
        if let Some(p) = proton_log_path(game) {
            if p.is_file() {
                return Some(p);
            }
        }
    }
    default_user_log_paths().into_iter().find(|p| p.is_file())
}

fn launcher_settings_log_path(game: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(game.join("launcher-settings.json")).ok()?;
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    let raw = json.get("gameDataPath")?.as_str()?;
    let expanded = expand_game_data_path(raw)?;
    let dir = if Path::new(&expanded).is_absolute() {
        PathBuf::from(&expanded)
    } else {
        let home = home_dir()?;
        let cand = home.join(&expanded);
        if !cand.exists() {
            return None;
        }
        cand
    };
    Some(dir.join("logs").join("error.log"))
}

fn expand_game_data_path(raw: &str) -> Option<String> {
    let home = home_dir();
    let mut s = raw.to_string();
    if let Some(rest) = s.strip_prefix("$LINUX_DATA_HOME") {
        let base = match std::env::var("XDG_DATA_HOME") {
            Ok(v) => PathBuf::from(v),
            Err(_) => home.as_ref()?.join(".local/share"),
        };
        s = format!("{}{}", base.display(), rest);
    } else if let Some(rest) = s.strip_prefix("$HOME") {
        s = format!("{}{}", home?.display(), rest);
    } else if let Some(rest) = s.strip_prefix("$WINDOWS_USER_DOCUMENTS") {
        s = format!("{}{}", home?.join("Documents").display(), rest);
    }
    if s.contains('$') {
        return None; // unknown variable
    }
    Some(s)
}

fn proton_log_path(game: &Path) -> Option<PathBuf> {
    let mut cur = Some(game);
    while let Some(dir) = cur {
        if dir.file_name().is_some_and(|n| n == "steamapps") {
            let prefix = dir
                .join("compatdata")
                .join("394360")
                .join("pfx")
                .join("drive_c")
                .join("users")
                .join("steamuser")
                .join("Documents")
                .join("Paradox Interactive")
                .join("Hearts of Iron IV")
                .join("logs")
                .join("error.log");
            return Some(prefix);
        }
        cur = dir.parent();
    }
    None
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

fn under(mut base: PathBuf, rel: &[&str]) -> PathBuf {
    for seg in rel {
        base.push(seg);
    }
    base
}

fn default_user_log_paths() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(home) = home_dir() {
        let rel = [
            "Paradox Interactive",
            "Hearts of Iron IV",
            "logs",
            "error.log",
        ];
        let data_home = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"));
        out.push(under(data_home, &rel));
        out.push(under(home.join("Documents"), &rel));
        out.push(under(home.join("OneDrive").join("Documents"), &rel));
    }
    out
}

fn resolve_workspace_file(roots: &[PathBuf], raw: &str) -> Option<PathBuf> {
    let norm = raw.replace('\\', "/");
    let p = Path::new(&norm);
    if p.is_absolute() {
        return roots
            .iter()
            .any(|r| p.starts_with(r))
            .then(|| p.to_path_buf())
            .filter(|p| p.is_file());
    }
    for root in roots {
        let cand = root.join(&norm);
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

impl Backend {
    /// Re-read `error.log` when it changed and republish the anchored entries
    /// as `HOI4 error.log` diagnostics. Cheap when the file is unchanged.
    pub(crate) async fn refresh_error_log(&self) {
        if !self.config.error_log_enabled() {
            if self.diagnostics.has_game_log_diagnostics() {
                self.diagnostics
                    .set_game_log_diagnostics(HashMap::new())
                    .await;
                let _ = self
                    .client
                    .send_notification::<ErrorLogStatusNotification>(serde_json::json!({
                        "enabled": false, "errors": 0, "warnings": 0, "entries": 0, "anchored": 0,
                    }))
                    .await;
            }
            return;
        }
        let game_path = self.config.game_path();
        let Some(log_path) = discover_error_log(game_path.as_deref()) else {
            return;
        };
        let Ok(meta) = std::fs::metadata(&log_path) else {
            return;
        };
        let stamp = (meta.len(), meta.modified().ok());
        {
            let mut guard = self.error_log_stamp.lock().unwrap();
            if *guard == Some(stamp) {
                return;
            }
            *guard = Some(stamp);
        }
        let Ok(bytes) = std::fs::read(&log_path) else {
            return;
        };
        let text = String::from_utf8_lossy(&bytes);
        let entries = parse_error_log(&text);

        let roots = self.workspace_roots.load();
        let mut per_uri: HashMap<String, Vec<Diagnostic>> = HashMap::new();
        let mut seen: HashSet<(String, u32, String)> = HashSet::new();
        let mut total = 0usize;
        let mut errors = 0usize;
        let mut warnings = 0usize;
        let mut anchored = 0usize;
        // Bound the publish volume: a long session's error.log can hold tens of
        // thousands of anchored lines, and publishing every one floods the
        // Problems panel (and the client's JSON-RPC buffer). 10k matches the
        // reference tools' entry cap.
        const MAX_DIAGNOSTICS: usize = 10_000;
        for entry in &entries {
            total += 1;
            match entry.severity {
                LogSeverity::Error => errors += 1,
                LogSeverity::Warning => warnings += 1,
            }
            if anchored >= MAX_DIAGNOSTICS {
                continue;
            }
            let (Some(file), Some(line)) = (entry.file.as_deref(), entry.line) else {
                continue;
            };
            let Some(path) = resolve_workspace_file(&roots, file) else {
                continue;
            };
            let Some(uri) = Uri::from_file_path(&path) else {
                continue;
            };
            if !seen.insert((uri.as_str().to_string(), line, entry.message.clone())) {
                continue;
            }
            let l = line.saturating_sub(1);
            let message: String = if entry.message.chars().count() > 500 {
                entry.message.chars().take(500).collect::<String>() + "..."
            } else {
                entry.message.clone()
            };
            let diag = Diagnostic {
                range: Range {
                    start: Position {
                        line: l,
                        character: 0,
                    },
                    end: Position {
                        line: l,
                        character: 400,
                    },
                },
                severity: Some(match entry.severity {
                    LogSeverity::Error => DiagnosticSeverity::ERROR,
                    LogSeverity::Warning => DiagnosticSeverity::WARNING,
                }),
                message,
                code: Some(NumberOrString::String(format!(
                    "errorlog/{}",
                    entry.category
                ))),
                source: Some("HOI4 error.log".to_string()),
                ..Default::default()
            };
            per_uri
                .entry(uri.as_str().to_string())
                .or_default()
                .push(diag);
            anchored += 1;
        }
        self.diagnostics.set_game_log_diagnostics(per_uri).await;
        let _ = self
            .client
            .send_notification::<ErrorLogStatusNotification>(serde_json::json!({
                "enabled": true,
                "errors": errors,
                "warnings": warnings,
                "entries": total,
                "anchored": anchored,
            }))
            .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_log_shapes() {
        let text = "\
[05:50:45][no_game_date]: Could not find DLC 'X' in store backend.\r\n\
[05:50:45][no_game_date]: Invalid supported_version in  file: mod/ugc_1.mod line: 7\r\n\
[05:50:50][no_game_date]: Error: \"Unexpected token: water_terrain, near line: 7\" in file: \"map/strategicregions/311-Sea of No Return.txt\" near line: 7\r\n\
[05:50:51][no_game_date]: common/buildings/00_buildings.txt:254 Trade Hubs is state building\r\n\
[05:50:52][W][x.cpp:1]: something harmless\r\n\
[05:50:53][E][y.cpp:2]: Unknown modifier: foo\r\n";
        let entries = parse_error_log(text);
        assert_eq!(entries.len(), 6);
        assert!(entries[0].file.is_none());
        assert_eq!(entries[1].file.as_deref(), Some("mod/ugc_1.mod"));
        assert_eq!(entries[1].line, Some(7));
        assert_eq!(entries[1].category, "descriptor");
        assert_eq!(
            entries[2].file.as_deref(),
            Some("map/strategicregions/311-Sea of No Return.txt")
        );
        assert_eq!(entries[2].line, Some(7));
        assert_eq!(entries[2].category, "syntax");
        assert_eq!(
            entries[3].file.as_deref(),
            Some("common/buildings/00_buildings.txt")
        );
        assert_eq!(entries[3].line, Some(254));
        assert_eq!(entries[4].severity, LogSeverity::Warning);
        assert_eq!(entries[5].severity, LogSeverity::Error);
        assert_eq!(entries[5].category, "modifier");
        assert_eq!(entries[5].file, None);
    }

    #[test]
    fn stitches_script_system_error_blocks() {
        let text = "\
[18:14:55][E][jomini_script_system.cpp:303]: Script system error!\n\
\tError: is_cultivator trigger [ Scoped object is not valid ]\n\
\tScript location: file: common/script_values/x.txt line: 25 (name)\n\
\n";
        let entries = parse_error_log(text);
        assert_eq!(entries.len(), 1, "a blank line flushes the block");

        let text2 = "\
[18:14:55][E][jomini_script_system.cpp:303]: Script system error!\n\
\tError: is_cultivator trigger [ Scoped object is not valid ]\n\
\tScript location: file: common/script_values/x.txt line: 25 (name)\n";
        let entries = parse_error_log(text2);
        assert_eq!(entries.len(), 1);
        assert_eq!(
            entries[0].file.as_deref(),
            Some("common/script_values/x.txt")
        );
        assert_eq!(entries[0].line, Some(25));
        assert!(entries[0].message.contains("is_cultivator"));
    }
}
