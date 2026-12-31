//! Inline diagnostic suppression comments.
//!
//! Two directives, in the `#` comment of a script or localisation file:
//!
//! ```text
//! key = value            # hom-ignore HOM004
//! # hom-ignore-next-line HOM002a HOM3007
//! key = another
//! # hom-ignore
//! anything = here
//! ```
//!
//! `# hom-ignore` suppresses on its own line, `# hom-ignore-next-line` on the
//! following line. An empty code list suppresses every diagnostic on the target
//! line; codes are matched case-insensitively. A `#` inside a double-quoted
//! string is not a comment.

use std::collections::HashMap;
use tower_lsp_server::ls_types::{Diagnostic, NumberOrString};

/// Drop the diagnostics suppressed by `# hom-ignore` comments in `content`.
pub(crate) fn apply_inline_suppressions(content: &str, diagnostics: &mut Vec<Diagnostic>) {
    let table = parse_suppressions(content);
    if table.is_empty() {
        return;
    }
    diagnostics.retain(|d| {
        let line = d.range.start.line as usize;
        let Some(suppressed) = table.get(&line) else {
            return true;
        };
        let Some(codes) = suppressed else {
            return false; // bare directive: suppress every code on the line
        };
        match d.code.as_ref() {
            Some(NumberOrString::String(s)) => !codes.iter().any(|c| c.eq_ignore_ascii_case(s)),
            Some(NumberOrString::Number(n)) => {
                !codes.iter().any(|c| c.parse::<i32>().ok() == Some(*n))
            }
            None => true,
        }
    });
}

/// line index -> codes to suppress; `None` means the bare form (all codes).
fn parse_suppressions(content: &str) -> HashMap<usize, Option<Vec<String>>> {
    let lines: Vec<&str> = content.lines().collect();
    let mut map: HashMap<usize, Option<Vec<String>>> = HashMap::new();
    for (i, line) in lines.iter().enumerate() {
        let Some(comment) = comment_text(line) else {
            continue;
        };
        let trimmed = comment.trim();
        let lower = trimmed.to_ascii_lowercase();
        let (rest, target) = if let Some(rest) = lower.strip_prefix("hom-ignore-next-line") {
            if !directive_boundary(rest) {
                continue;
            }
            (&trimmed["hom-ignore-next-line".len()..], i + 1)
        } else if let Some(rest) = lower.strip_prefix("hom-ignore") {
            if !directive_boundary(rest) {
                continue;
            }
            (&trimmed["hom-ignore".len()..], i)
        } else {
            continue;
        };
        if target >= lines.len() {
            continue;
        }
        let codes: Vec<String> = rest
            .split(|c: char| c.is_whitespace() || c == ',')
            .map(|s| s.trim_matches(|c| c == '`' || c == ':' || c == ';'))
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .collect();
        let entry = map.entry(target).or_insert_with(|| Some(Vec::new()));
        if codes.is_empty() {
            // A bare directive wins over code lists on the same line.
            *entry = None;
        } else if let Some(list) = entry {
            list.extend(codes);
        }
    }
    map
}

fn directive_boundary(rest: &str) -> bool {
    rest.is_empty() || rest.starts_with(|c: char| c.is_whitespace() || c == ',')
}

/// Text after the first `#` outside a double-quoted string, if any.
fn comment_text(line: &str) -> Option<&str> {
    let mut in_string = false;
    let mut escaped = false;
    for (i, c) in line.char_indices() {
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
        } else if c == '#' {
            return Some(&line[i + 1..]);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use tower_lsp_server::ls_types::{Position, Range};

    fn diag(line: u32, code: &str) -> Diagnostic {
        Diagnostic {
            range: Range {
                start: Position { line, character: 0 },
                end: Position { line, character: 1 },
            },
            code: Some(NumberOrString::String(code.to_string())),
            ..Default::default()
        }
    }

    fn kept(content: &str, diags: Vec<Diagnostic>) -> Vec<String> {
        let mut diags = diags;
        apply_inline_suppressions(content, &mut diags);
        diags
            .iter()
            .map(|d| match d.code.as_ref().unwrap() {
                NumberOrString::String(s) => s.clone(),
                other => format!("{other:?}"),
            })
            .collect()
    }

    #[test]
    fn same_line_directive_suppresses_listed_codes() {
        let content = "a = b # hom-ignore HOM004 hom3007\nc = d\n";
        assert_eq!(kept(content, vec![diag(0, "HOM004")]), Vec::<String>::new());
        assert_eq!(
            kept(content, vec![diag(0, "HOM3007")]),
            Vec::<String>::new()
        );
        assert_eq!(kept(content, vec![diag(0, "HOM005")]), vec!["HOM005"]);
        assert_eq!(kept(content, vec![diag(1, "HOM004")]), vec!["HOM004"]);
    }

    #[test]
    fn next_line_directive_and_bare_form() {
        let content = "# hom-ignore-next-line HOM001\n{\n# hom-ignore\nx = 1 # hom-ignore\n";
        assert_eq!(kept(content, vec![diag(1, "HOM001")]), Vec::<String>::new());
        assert_eq!(kept(content, vec![diag(1, "HOM002a")]), vec!["HOM002a"]);
        assert_eq!(kept(content, vec![diag(3, "HOM004")]), Vec::<String>::new());
        // A bare same-line directive does NOT reach the following line.
        let same_line = "x = 1 # hom-ignore\ny = 2\n";
        assert_eq!(
            kept(same_line, vec![diag(0, "HOM004")]),
            Vec::<String>::new()
        );
        assert_eq!(kept(same_line, vec![diag(1, "HOM004")]), vec!["HOM004"]);
    }

    #[test]
    fn hash_inside_string_is_not_a_comment() {
        let content = "name = \"# hom-ignore HOM004\"\n";
        assert_eq!(kept(content, vec![diag(0, "HOM004")]), vec!["HOM004"]);
    }
}
