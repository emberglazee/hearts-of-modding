//! Folding ranges: brace blocks, comment runs and `###` section banners.
//!
//! Input is the live document text, never the AST cache. `parse_block` calls
//! `skip_ws_comments` before every entry, so inner comments never reach
//! `Script.entries`, and `get_or_parse_ast` would re-parse the document on
//! every request inside the `did_change` debounce window. One lexical pass is
//! always fresh, O(n), and independent of parse recovery.

use crate::parser::loc_parser::VALID_LOC_LANGUAGES;
use tower_lsp_server::ls_types::{FoldingRange, FoldingRangeKind};

pub(crate) fn script_folding_ranges(text: &str) -> Vec<FoldingRange> {
    let text = strip_bom(text);
    let lines: Vec<&str> = text.lines().collect();
    let braces = brace_folds(text, lines.len());
    let mut ranges = braces.clone();
    ranges.extend(comment_folds(&lines));
    ranges.extend(section_folds(&lines, &braces));
    ranges
}

fn strip_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

pub(crate) fn loc_folding_ranges(text: &str) -> Vec<FoldingRange> {
    let text = strip_bom(text);
    let lines: Vec<&str> = text.lines().collect();
    let bodies = loc_body_folds(&lines);
    let mut ranges = bodies.clone();
    ranges.extend(comment_folds(&lines));
    ranges.extend(section_folds(&lines, &bodies));
    ranges
}

/// Line-data files (`*.csv`, `map/*.txt` tables): no braces, no loc headers.
pub(crate) fn line_folding_ranges(text: &str) -> Vec<FoldingRange> {
    let text = strip_bom(text);
    let lines: Vec<&str> = text.lines().collect();
    let mut ranges = comment_folds(&lines);
    ranges.extend(section_folds(&lines, &[]));
    ranges
}

/// `l_<language>:` header lines accepted in localization files. Shared with
/// `selection_range_handler` so header detection cannot drift.
pub(crate) fn loc_language_header(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    let (name, rest) = trimmed.split_once(':')?;
    if !rest.trim().is_empty() {
        return None;
    }
    let name = name.trim();
    VALID_LOC_LANGUAGES
        .iter()
        .any(|lang| lang.eq_ignore_ascii_case(name))
        .then_some(name)
}

fn loc_body_folds(lines: &[&str]) -> Vec<FoldingRange> {
    let headers: Vec<u32> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| loc_language_header(line).is_some())
        .map(|(i, _)| i as u32)
        .collect();
    if headers.is_empty() {
        return Vec::new();
    }
    let last_content = lines
        .iter()
        .rposition(|line| !line.trim().is_empty())
        .map(|i| i as u32)
        .unwrap_or(0);
    let mut ranges = Vec::new();
    for (i, &start) in headers.iter().enumerate() {
        let end = headers
            .get(i + 1)
            .map(|&next| next.saturating_sub(1))
            .unwrap_or(last_content)
            .min(last_content);
        if end > start {
            ranges.push(FoldingRange {
                start_line: start,
                end_line: end,
                ..Default::default()
            });
        }
    }
    ranges
}

fn comment_folds(lines: &[&str]) -> Vec<FoldingRange> {
    let mut ranges = Vec::new();
    let mut run_start: Option<u32> = None;
    let mut run_end: u32 = 0;

    for (i, line) in lines.iter().enumerate() {
        let i = i as u32;
        let trimmed = line.trim_start();
        let is_comment = trimmed.starts_with('#');
        let is_heading = is_section_heading(line);

        if is_comment && !is_heading {
            if run_start.is_none() {
                run_start = Some(i);
            }
            run_end = i;
        } else if let Some(start) = run_start.take() {
            if run_end > start {
                ranges.push(FoldingRange {
                    start_line: start,
                    end_line: run_end,
                    kind: Some(FoldingRangeKind::Comment),
                    ..Default::default()
                });
            }
        }
    }
    if let Some(start) = run_start {
        if run_end > start {
            ranges.push(FoldingRange {
                start_line: start,
                end_line: run_end,
                kind: Some(FoldingRangeKind::Comment),
                ..Default::default()
            });
        }
    }
    ranges
}

fn is_section_heading(line: &str) -> bool {
    let trimmed = line.trim_start();
    let hashes = trimmed.bytes().take_while(|b| *b == b'#').count();
    if hashes < 3 {
        return false;
    }
    let rest = trimmed[hashes..].trim_start_matches([' ', '\t']);
    rest.chars()
        .next()
        .is_some_and(|c| c != '#' && !c.is_whitespace())
}

fn section_folds(lines: &[&str], blockers: &[FoldingRange]) -> Vec<FoldingRange> {
    let last_line = lines.len().saturating_sub(1) as u32;
    let headings: Vec<u32> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| is_section_heading(line))
        .map(|(i, _)| i as u32)
        .collect();
    let mut ranges = Vec::new();

    for (i, &start) in headings.iter().enumerate() {
        let mut end = headings
            .get(i + 1)
            .map(|&next| next.saturating_sub(1))
            .unwrap_or(last_line);
        // A heading inside a block stops at the innermost enclosed range.
        if let Some(inside_end) = blockers
            .iter()
            .filter(|b| b.start_line <= start && start <= b.end_line)
            .map(|b| b.end_line)
            .min()
        {
            end = end.min(inside_end);
        }
        if end <= start {
            continue;
        }
        let crosses = blockers.iter().any(|b| {
            (b.start_line > start && b.start_line <= end && b.end_line > end)
                || (b.start_line < start && b.end_line >= start && b.end_line < end)
        });
        if crosses {
            continue;
        }
        ranges.push(FoldingRange {
            start_line: start,
            end_line: end,
            kind: Some(FoldingRangeKind::Region),
            ..Default::default()
        });
    }
    ranges
}

fn brace_folds(text: &str, line_count: usize) -> Vec<FoldingRange> {
    let mut ranges = Vec::new();
    let mut stack: Vec<u32> = Vec::new();
    let mut line: u32 = 0;
    let mut in_string = false;
    let mut escaped = false;
    let mut in_comment = false;

    for c in text.chars() {
        if c == '\n' {
            line += 1;
            in_comment = false;
            in_string = false;
            escaped = false;
            continue;
        }
        if in_comment || c == '\r' {
            continue;
        }
        if in_string {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        match c {
            '#' => in_comment = true,
            '"' => in_string = true,
            '{' => stack.push(line),
            '}' => {
                if let Some(start) = stack.pop() {
                    let end = line.saturating_sub(1);
                    if end > start {
                        ranges.push(FoldingRange {
                            start_line: start,
                            end_line: end,
                            ..Default::default()
                        });
                    }
                }
            }
            _ => {}
        }
    }

    let last_line = line_count.saturating_sub(1) as u32;
    for start in stack {
        if last_line > start {
            ranges.push(FoldingRange {
                start_line: start,
                end_line: last_line,
                ..Default::default()
            });
        }
    }
    ranges
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ranges(ranges: &[FoldingRange]) -> Vec<(u32, u32, Option<FoldingRangeKind>)> {
        let mut out: Vec<_> = ranges
            .iter()
            .map(|r| (r.start_line, r.end_line, r.kind.clone()))
            .collect();
        out.sort_by_key(|r| (r.0, r.1));
        out
    }

    #[test]
    fn script_braces_keep_closing_line_visible() {
        let text = "outer = {\n    inner = {\n        x = 1\n    }\n}\n";
        assert_eq!(
            ranges(&script_folding_ranges(text)),
            vec![(0, 3, None), (1, 2, None)]
        );
    }

    #[test]
    fn script_single_line_braces_do_not_fold() {
        assert!(script_folding_ranges("x = { a = 1 }\n").is_empty());
        assert!(script_folding_ranges("empty = {}\n").is_empty());
    }

    #[test]
    fn script_ignores_braces_in_comments_and_strings() {
        let text = "a = { # }\n    name = \"{\\\" }\"\n    b = 1\n}\n";
        assert_eq!(ranges(&script_folding_ranges(text)), vec![(0, 2, None)]);
    }

    #[test]
    fn script_unclosed_brace_folds_to_last_line() {
        let text = "a = {\n    b = 1\n";
        assert_eq!(ranges(&script_folding_ranges(text)), vec![(0, 1, None)]);
    }

    #[test]
    fn script_comment_runs_of_two_or_more_fold() {
        let text = "# one\n# two\nx = 1\n\n# lonely\n# a\n# b\n";
        assert_eq!(
            ranges(&script_folding_ranges(text)),
            vec![
                (0, 1, Some(FoldingRangeKind::Comment)),
                (4, 6, Some(FoldingRangeKind::Comment)),
            ]
        );
    }

    #[test]
    fn script_section_headings_fold_to_next_heading() {
        let text = "### First\nx = 1\ny = 2\n### Second\nz = 3\n";
        assert_eq!(
            ranges(&script_folding_ranges(text)),
            vec![
                (0, 2, Some(FoldingRangeKind::Region)),
                (3, 4, Some(FoldingRangeKind::Region)),
            ]
        );
    }

    #[test]
    fn script_heading_breaks_comment_runs() {
        let text = "# a\n# b\n### Section\n# c\n# d\nx = 1\n";
        assert_eq!(
            ranges(&script_folding_ranges(text)),
            vec![
                (0, 1, Some(FoldingRangeKind::Comment)),
                (2, 5, Some(FoldingRangeKind::Region)),
                (3, 4, Some(FoldingRangeKind::Comment)),
            ]
        );
    }

    #[test]
    fn script_section_crossing_brace_is_dropped() {
        // The top line is the vanilla `### search_filters = {...}` shape: its
        // candidate fold would start before the block and end inside it, so
        // the brace fold must win and the section must disappear.
        let text =
            "### search_filters = {A}\nfocus_tree = {\n    id = x\n    ### Branch\n    a = 1\n}\n";
        assert_eq!(
            ranges(&script_folding_ranges(text)),
            vec![(1, 4, None), (3, 4, Some(FoldingRangeKind::Region))]
        );
    }

    #[test]
    fn heading_shape_predicate() {
        assert!(is_section_heading("### Alpha"));
        assert!(is_section_heading("  #### Banner ####"));
        assert!(is_section_heading("###nospace"));
        assert!(!is_section_heading("## two"));
        assert!(!is_section_heading("#####"));
        assert!(!is_section_heading("# plain"));
        assert!(!is_section_heading("### ###"));
        assert!(!is_section_heading("x = 1"));
    }

    #[test]
    fn loc_body_folds_with_bom_and_comment_run() {
        let text = "\u{feff}l_english:\n # banner one\n # banner two\n KEY: \"value\"\n";
        assert_eq!(
            ranges(&loc_folding_ranges(text)),
            vec![(0, 3, None), (1, 2, Some(FoldingRangeKind::Comment)),]
        );
    }

    #[test]
    fn loc_multiple_language_headers_fold_independently() {
        let text = "l_english:\n KEY: \"v\"\nL_FRENCH:\n KEY2: \"v\"\n";
        assert_eq!(
            ranges(&loc_folding_ranges(text)),
            vec![(0, 1, None), (2, 3, None)]
        );
    }

    #[test]
    fn line_mode_has_comment_folds_but_no_brace_folds() {
        let text = "# note one\n# note two\n1;2;3\n{\nunclosed\n";
        assert_eq!(
            ranges(&line_folding_ranges(text)),
            vec![(0, 1, Some(FoldingRangeKind::Comment))]
        );
    }
}
