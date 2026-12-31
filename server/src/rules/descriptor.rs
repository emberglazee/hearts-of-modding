//! `descriptor.mod` / launcher `.mod` shape validation (HOM7xxx).
//!
//! Both files are small key = value lists the launcher reads before the game
//! starts. Bad keys or malformed values break the launcher listing, a wrong
//! `supported_version` hides the mod from the version filter, and duplicate
//! `replace_path` entries silently widen what the mod wipes from vanilla.
//! Rules follow the reference tools (hearty's descriptor lint, dsh-hoi4-modding
//! `check_descriptor`):
//!
//! * unknown keys → HOM7001
//! * missing required keys (`name`, `supported_version`; the launcher `.mod`
//!   also needs `path` or `archive`) → HOM7002
//! * `supported_version` must match `\d+\.\d+(\.\d+)*(\.\*)?` → HOM7003
//! * duplicate `replace_path` after normalising slashes → HOM7004
//! * a scalar key written twice → HOM7005
//! * malformed `replace_path` (empty, backslashes) → HOM7006
//! * launcher `path` with backslashes or non-ASCII characters → HOM7007
//!
//! The two-file cross-check (replace_path sets identical in `descriptor.mod`
//! and the sibling launcher `.mod`) is not implemented: the launcher file
//! lives in the user's mod registry folder, outside the workspace tree.

use crate::parser::ast;
use crate::rules::{ValidationContext, ValidationRule};
use tower_lsp_server::ls_types::{Diagnostic, DiagnosticSeverity, NumberOrString};

pub(crate) struct DescriptorRule;

const KNOWN_KEYS: [&str; 11] = [
    "name",
    "version",
    "tags",
    "picture",
    "supported_version",
    "path",
    "dependencies",
    "replace_path",
    "remote_file_id",
    "archive",
    "user_dir",
];

impl ValidationRule for DescriptorRule {
    fn check_block(
        &self,
        _entries: &[ast::Entry],
        ctx: &ValidationContext,
        diags: &mut Vec<Diagnostic>,
    ) {
        if !is_descriptor_uri(ctx.uri) {
            return;
        }
        check_descriptor(ctx, diags);
    }
}

/// True for `descriptor.mod` and launcher `.mod` documents.
pub(crate) fn is_descriptor_uri(uri: &str) -> bool {
    let norm = uri.replace('\\', "/").to_ascii_lowercase();
    norm.ends_with(".mod")
}

fn check_descriptor(ctx: &ValidationContext, diags: &mut Vec<Diagnostic>) {
    let norm_uri = ctx.uri.replace('\\', "/").to_ascii_lowercase();
    // `descriptor.mod` lives inside the mod folder; any other `.mod` is the
    // launcher copy in the mod registry and is only valid with a `path`.
    let is_launcher = !norm_uri.ends_with("/descriptor.mod") && norm_uri != "descriptor.mod";

    let mut seen_scalar: Vec<String> = Vec::new();
    let mut seen_replace: Vec<String> = Vec::new();
    let mut has_name = false;
    let mut has_supported = false;
    let mut has_path = false;
    let mut has_archive = false;
    let mut depth: i32 = 0;

    for (line_idx, line) in ctx.source.lines().enumerate() {
        let code = strip_comment(line);
        if depth == 0 {
            if let Some((key, key_col, value, value_col)) = split_assignment(code) {
                let key_lower = key.to_ascii_lowercase();
                if !KNOWN_KEYS.contains(&key_lower.as_str()) {
                    diags.push(diag(
                        ctx,
                        line_idx,
                        key_col,
                        key.len(),
                        DiagnosticSeverity::WARNING,
                        crate::validation::advanced_validation::DESCRIPTOR_UNKNOWN_KEY,
                        format!(
                            "'{key}' is not a mod descriptor key. Valid keys are: {}.",
                            KNOWN_KEYS.join(", ")
                        ),
                    ));
                } else {
                    let scalar = matches!(
                        key_lower.as_str(),
                        "name"
                            | "version"
                            | "picture"
                            | "supported_version"
                            | "path"
                            | "remote_file_id"
                            | "archive"
                            | "user_dir"
                    );
                    if scalar {
                        if seen_scalar.contains(&key_lower) {
                            diags.push(diag(
                                ctx,
                                line_idx,
                                key_col,
                                key.len(),
                                DiagnosticSeverity::WARNING,
                                crate::validation::advanced_validation::DUPLICATE_DESCRIPTOR_KEY,
                                format!(
                                    "'{key}' is set more than once; the launcher only reads one of the values."
                                ),
                            ));
                        } else {
                            seen_scalar.push(key_lower.clone());
                        }
                    }
                    match key_lower.as_str() {
                        "name" => has_name = true,
                        "supported_version" => {
                            has_supported = true;
                            let unquoted = unquote(value);
                            if !valid_supported_version(unquoted) {
                                diags.push(diag(
                                    ctx,
                                    line_idx,
                                    value_col,
                                    value.len(),
                                    DiagnosticSeverity::WARNING,
                                    crate::validation::advanced_validation::INVALID_SUPPORTED_VERSION,
                                    format!(
                                        "'{unquoted}' is not a valid supported_version. Write version numbers, e.g. \"1.19.*\" or \"1.19.4\"."
                                    ),
                                ));
                            }
                        }
                        "path" => {
                            has_path = true;
                            let unquoted = unquote(value);
                            if unquoted.contains('\\') || !unquoted.is_ascii() {
                                diags.push(diag(
                                    ctx,
                                    line_idx,
                                    value_col,
                                    value.len(),
                                    DiagnosticSeverity::WARNING,
                                    crate::validation::advanced_validation::DESCRIPTOR_PATH_BAD_FORMAT,
                                    format!(
                                        "path '{unquoted}' should use forward slashes and plain ASCII characters; the launcher resolves it relative to the mod folder."
                                    ),
                                ));
                            }
                        }
                        "archive" => has_archive = true,
                        "replace_path" => {
                            let unquoted = unquote(value);
                            if unquoted.is_empty() {
                                diags.push(diag(
                                    ctx,
                                    line_idx,
                                    value_col,
                                    value.len(),
                                    DiagnosticSeverity::WARNING,
                                    crate::validation::advanced_validation::REPLACE_PATH_BAD_FORMAT,
                                    "replace_path is empty. Name a folder like \"common/ideas\"."
                                        .to_string(),
                                ));
                            } else if unquoted.contains('\\') {
                                diags.push(diag(
                                    ctx,
                                    line_idx,
                                    value_col,
                                    value.len(),
                                    DiagnosticSeverity::WARNING,
                                    crate::validation::advanced_validation::REPLACE_PATH_BAD_FORMAT,
                                    format!(
                                        "replace_path '{unquoted}' uses backslashes. Use forward slashes, e.g. \"common/ideas\"."
                                    ),
                                ));
                            }
                            let normalized = unquoted
                                .replace('\\', "/")
                                .trim_matches('/')
                                .to_ascii_lowercase();
                            if !normalized.is_empty() {
                                if seen_replace.contains(&normalized) {
                                    diags.push(diag(
                                        ctx,
                                        line_idx,
                                        value_col,
                                        value.len(),
                                        DiagnosticSeverity::WARNING,
                                        crate::validation::advanced_validation::DUPLICATE_REPLACE_PATH,
                                        format!(
                                            "replace_path '{unquoted}' is listed more than once. The game only needs one entry per folder."
                                        ),
                                    ));
                                } else {
                                    seen_replace.push(normalized);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        depth = (depth + brace_delta(code)).max(0);
    }

    if !has_name {
        diags.push(missing_key(ctx, "name"));
    }
    if !has_supported {
        diags.push(missing_key(ctx, "supported_version"));
    }
    if is_launcher && !has_path && !has_archive {
        diags.push(missing_key(ctx, "path"));
    }
}

fn missing_key(ctx: &ValidationContext, key: &str) -> Diagnostic {
    diag(
        ctx,
        0,
        0,
        1,
        DiagnosticSeverity::WARNING,
        crate::validation::advanced_validation::DESCRIPTOR_MISSING_REQUIRED_KEY,
        format!("The mod descriptor is missing the required '{key}' key."),
    )
}

#[allow(clippy::too_many_arguments)]
fn diag(
    ctx: &ValidationContext,
    line: usize,
    col: usize,
    len: usize,
    severity: DiagnosticSeverity,
    code: &str,
    message: String,
) -> Diagnostic {
    let range = ast::Range {
        start_line: line as u32,
        start_col: col as u32,
        end_line: line as u32,
        end_col: (col + len.max(1)) as u32,
    };
    Diagnostic {
        range: ctx.range(&range),
        severity: Some(severity),
        message,
        code: Some(NumberOrString::String(code.to_string())),
        source: Some("Hearts of Modding".to_string()),
        ..Default::default()
    }
}

/// Remove a trailing `#` comment, respecting double-quoted strings.
fn strip_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut in_string = false;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => in_string = !in_string,
            b'\\' if in_string => i += 1,
            b'#' if !in_string => return &line[..i],
            _ => {}
        }
        i += 1;
    }
    line
}

/// Split `key = value` at the first `=` outside quotes. Returns
/// `(key, key_byte_col, value, value_byte_col)`.
fn split_assignment(code: &str) -> Option<(&str, usize, &str, usize)> {
    let eq = find_char_outside_string(code, '=')?;
    let key_region = &code[..eq];
    let after_ws = key_region.trim_start();
    let key_start = key_region.len() - after_ws.len();
    let key = after_ws.trim_end();
    if key.is_empty()
        || !key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return None;
    }
    let after_eq = &code[eq + 1..];
    let value = after_eq.trim();
    let value_col = eq + 1 + (after_eq.len() - after_eq.trim_start().len());
    Some((key, key_start, value, value_col))
}

fn find_char_outside_string(s: &str, needle: char) -> Option<usize> {
    let mut in_string = false;
    let mut escaped = false;
    for (i, c) in s.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_string {
            if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        if c == '"' {
            in_string = true;
        } else if c == needle {
            return Some(i);
        }
    }
    None
}

/// Net `{` minus `}` count on a line, ignoring quoted strings and comments.
fn brace_delta(code: &str) -> i32 {
    let mut delta = 0;
    let mut in_string = false;
    let mut escaped = false;
    for c in code.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_string {
            if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        match c {
            '"' => in_string = true,
            '{' => delta += 1,
            '}' => delta -= 1,
            _ => {}
        }
    }
    delta
}

fn unquote(v: &str) -> &str {
    let v = v.trim();
    let v = v.strip_prefix('"').unwrap_or(v);
    v.strip_suffix('"').unwrap_or(v)
}

/// `\d+\.\d+(\.\d+)*(\.\*)?` — the format the HOI4 launcher accepts.
fn valid_supported_version(v: &str) -> bool {
    let parts: Vec<&str> = v.split('.').collect();
    if parts.len() < 2 {
        return false;
    }
    for (i, part) in parts.iter().enumerate() {
        if i == parts.len() - 1 && *part == "*" {
            return parts.len() >= 3;
        }
        if part.is_empty() || !part.chars().all(|c| c.is_ascii_digit()) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parser;
    use crate::utils::lsp_convert::RangeMapper;

    const URI: &str = "/mod/descriptor.mod";
    const MOD_URI: &str = "/registry/MyMod.mod";

    fn diags_for(source: &str, uri: &str) -> Vec<Diagnostic> {
        let (script, _) = parser::parse_script(source);
        let test_ctx = crate::test_support::TestCtx::new();
        let range_mapper = RangeMapper::new(&script.source);
        let ctx = test_ctx.build_context(uri, &script.source, &range_mapper);
        let mut diags = Vec::new();
        DescriptorRule.check_block(&script.entries, &ctx, &mut diags);
        diags
    }

    fn codes(diags: &[Diagnostic]) -> Vec<String> {
        diags
            .iter()
            .map(|d| match d.code.as_ref().unwrap() {
                NumberOrString::String(s) => s.clone(),
                other => format!("{other:?}"),
            })
            .collect()
    }

    const CLEAN: &str = "\
version=\"2.0.8\"
tags={
\t\"Alternative History\"
\t\"Map\"
}
picture=\"Thumbnail.png\"
replace_path=\"common/ideas\"
name=\"Test Mod\"
supported_version=\"1.19.*\"
";

    #[test]
    fn clean_descriptor_is_silent() {
        assert!(diags_for(CLEAN, URI).is_empty());
    }

    #[test]
    fn unknown_key_is_warned() {
        let src = format!("{CLEAN}unknown_key=\"x\"\n");
        let diags = diags_for(&src, URI);
        assert_eq!(codes(&diags), vec!["HOM7001"]);
    }

    #[test]
    fn missing_required_keys_are_warned() {
        let diags = diags_for("version=\"1.0\"\n", URI);
        assert_eq!(codes(&diags), vec!["HOM7002", "HOM7002"]);
        let mod_diags = diags_for("name=\"x\"\nsupported_version=\"1.19.*\"\n", MOD_URI);
        assert_eq!(codes(&mod_diags), vec!["HOM7002"]);
        let mod_ok = diags_for(
            "name=\"x\"\nsupported_version=\"1.19.*\"\npath=\"/tmp/x\"\n",
            MOD_URI,
        );
        assert!(mod_ok.is_empty());
    }

    #[test]
    fn supported_version_format_is_checked() {
        let bad = format!("{}\n", CLEAN.replace("1.19.*", "1.19.x"));
        assert_eq!(codes(&diags_for(&bad, URI)), vec!["HOM7003"]);
        assert!(valid_supported_version("1.19.4"));
        assert!(valid_supported_version("1.19.4.2"));
        assert!(!valid_supported_version("1.*"));
        assert!(!valid_supported_version("1"));
    }

    #[test]
    fn duplicate_replace_path_after_normalising() {
        let src = format!("{CLEAN}replace_path=\"/common/ideas/\"\n");
        let diags = diags_for(&src, URI);
        assert_eq!(codes(&diags), vec!["HOM7004"]);
    }

    #[test]
    fn duplicate_scalar_key_is_warned() {
        let src = format!("{CLEAN}name=\"Other Name\"\n");
        assert_eq!(codes(&diags_for(&src, URI)), vec!["HOM7005"]);
    }

    #[test]
    fn malformed_replace_path_is_warned() {
        let src = format!("{CLEAN}replace_path=\"common\\\\ideas2\"\n");
        assert_eq!(codes(&diags_for(&src, URI)), vec!["HOM7006"]);
    }

    #[test]
    fn launcher_path_sanity_is_checked() {
        let bad = "name=\"x\"\nsupported_version=\"1.19.*\"\npath=\"mod\\\\mymod\"\n";
        assert_eq!(codes(&diags_for(bad, MOD_URI)), vec!["HOM7007"]);
        let non_ascii = "name=\"x\"\nsupported_version=\"1.19.*\"\npath=\"mod/mymodü\"\n";
        assert_eq!(codes(&diags_for(non_ascii, MOD_URI)), vec!["HOM7007"]);
        let good = "name=\"x\"\nsupported_version=\"1.19.*\"\npath=\"mod/mymod\"\n";
        assert!(diags_for(good, MOD_URI).is_empty());
    }

    #[test]
    fn block_content_is_not_treated_as_keys() {
        let src = "\
name=\"x\"
supported_version=\"1.19.*\"
tags={
\t\"Map\"
\t\"Gameplay\"
}
dependencies={
\t\"Base Mod\"
}
";
        assert!(diags_for(src, URI).is_empty());
    }

    #[test]
    fn non_descriptor_files_are_ignored() {
        assert!(diags_for("unknown_key = yes\n", "/mod/common/ideas/x.txt").is_empty());
    }
}
