//! Document highlights: every occurrence of the symbol under the cursor in
//! the current file, with Write/Read/Text kinds.
//!
//! Script files walk the fresh AST: assignment keys and tagged-block names are
//! WRITE (comparison operators such as `check_variable = { x > 0 }` are READ),
//! unquoted identifier values are READ, and quoted strings, numbers and
//! booleans are TEXT. Localization files match loc keys (WRITE) and `$KEY$`
//! references (READ, range is the key name inside the sigils). When the cursor
//! is on something the grammar does not model (a comment word, prose in a loc
//! value, a region the parser could not recover) the handler falls back to
//! plain token occurrences with TEXT, keeping the editor's built-in word
//! highlighting behaviour. Line-data files only ever use the TEXT fallback.

use crate::lsp::text_scan::{
    LineOffsets, LocEntrySpans, Span, identifier_spans, loc_entry_on_line, quoted_inner,
    scan_lexical, strip_bom, token_at,
};
use crate::parser::ast;
use crate::utils::lsp_convert::{RangeMapper, to_byte_position};
use tower_lsp_server::ls_types::{DocumentHighlight, DocumentHighlightKind, Position};

fn kind_rank(kind: DocumentHighlightKind) -> u8 {
    if kind == DocumentHighlightKind::WRITE {
        0
    } else if kind == DocumentHighlightKind::READ {
        1
    } else {
        2
    }
}

/// Sort by document position and drop duplicate spans, keeping the strongest
/// kind when two sources landed on the same range (WRITE > READ > TEXT).
fn finish_highlights(
    mut items: Vec<(Span, DocumentHighlightKind)>,
    offsets: &LineOffsets,
    mapper: &RangeMapper,
) -> Option<Vec<DocumentHighlight>> {
    items.sort_by_key(|&(span, kind)| (span.0, span.1, kind_rank(kind)));
    items.dedup_by(|a, b| a.0 == b.0);
    if items.is_empty() {
        return None;
    }
    Some(
        items
            .into_iter()
            .map(|(span, kind)| DocumentHighlight {
                range: mapper.range(&offsets.to_ast_range(span)),
                kind: Some(kind),
            })
            .collect(),
    )
}

// ── Script ────────────────────────────────────────────────────────────────

fn collect_script_occurrences(
    entries: &[ast::Entry],
    source: &str,
    offsets: &LineOffsets,
    symbol: &str,
    out: &mut Vec<(Span, DocumentHighlightKind)>,
) {
    for entry in entries {
        match entry {
            ast::Entry::Assignment(assignment) => {
                let key = offsets.ast_to_span(&assignment.key_range);
                if source.get(key.0..key.1) == Some(symbol) {
                    let kind = if matches!(assignment.operator, ast::Operator::Equals) {
                        DocumentHighlightKind::WRITE
                    } else {
                        DocumentHighlightKind::READ
                    };
                    out.push((key, kind));
                }
                collect_value_occurrences(&assignment.value, source, offsets, symbol, out);
            }
            ast::Entry::Value(nodeed) => {
                collect_value_occurrences(nodeed, source, offsets, symbol, out);
            }
            ast::Entry::Comment(_, _) => {}
        }
    }
}

fn collect_value_occurrences(
    nodeed: &ast::NodeedValue,
    source: &str,
    offsets: &LineOffsets,
    symbol: &str,
    out: &mut Vec<(Span, DocumentHighlightKind)>,
) {
    match &nodeed.value {
        ast::Value::String(byte_span) => {
            let span = (byte_span.start, byte_span.end);
            if source.get(span.0..span.1) == Some(symbol) {
                out.push((span, DocumentHighlightKind::READ));
            }
        }
        ast::Value::QuotedString(_) => {
            // Quoted literals are matched by raw inner text from the lexical
            // scan so escaped and unterminated strings stay in one place.
        }
        ast::Value::Number(_) | ast::Value::Boolean(_) => {
            let span = offsets.ast_to_span(&nodeed.range);
            if source.get(span.0..span.1) == Some(symbol) {
                out.push((span, DocumentHighlightKind::TEXT));
            }
        }
        ast::Value::Block(entries) => {
            collect_script_occurrences(entries, source, offsets, symbol, out);
        }
        ast::Value::TaggedBlock(tag, entries, _) => {
            let tag_span = (tag.start, tag.end);
            if source.get(tag_span.0..tag_span.1) == Some(symbol) {
                out.push((tag_span, DocumentHighlightKind::WRITE));
            }
            collect_script_occurrences(entries, source, offsets, symbol, out);
        }
    }
}

fn push_quoted_matches(
    text: &str,
    quoted: &[Span],
    symbol: &str,
    out: &mut Vec<(Span, DocumentHighlightKind)>,
) {
    for &span in quoted {
        if quoted_inner(text, span) == Some(symbol) {
            out.push((span, DocumentHighlightKind::TEXT));
        }
    }
}

/// Document highlights for a script document (`hoi4`).
pub(crate) fn script_highlights(
    script: &ast::Script,
    position: Position,
) -> Option<Vec<DocumentHighlight>> {
    let text: &str = &script.source;
    let offsets = LineOffsets::new(text);
    let mapper = RangeMapper::new(text);
    let scan = scan_lexical(text);

    let byte_pos = to_byte_position(text, position);
    if byte_pos.line as usize >= offsets.line_count() {
        return None;
    }
    let cursor = offsets.offset(byte_pos.line, byte_pos.character);

    let quoted_symbol = scan.quoted.iter().find_map(|&span| {
        if span.0 <= cursor && cursor <= span.1 {
            quoted_inner(text, span)
        } else {
            None
        }
    });
    let symbol: &str = match quoted_symbol {
        Some(inner) if !inner.is_empty() => inner,
        Some(_) => return None,
        None => {
            let token = token_at(text, cursor)?;
            text.get(token.0..token.1)?
        }
    };

    let mut items: Vec<(Span, DocumentHighlightKind)> = Vec::new();
    collect_script_occurrences(&script.entries, text, &offsets, symbol, &mut items);
    push_quoted_matches(text, &scan.quoted, symbol, &mut items);

    if items.iter().any(|&((s, e), _)| s <= cursor && cursor <= e) {
        finish_highlights(items, &offsets, &mapper)
    } else {
        let fallback = identifier_spans(text)
            .into_iter()
            .filter(|&(s, e)| text.get(s..e) == Some(symbol))
            .map(|span| (span, DocumentHighlightKind::TEXT))
            .collect();
        finish_highlights(fallback, &offsets, &mapper)
    }
}

// ── Localization ──────────────────────────────────────────────────────────

struct LocRef {
    /// Key name inside the `$...$` sigils.
    name: Span,
    /// The whole `$KEY$` placeholder, for cursor hit-testing.
    full: Span,
}

fn collect_placeholder_refs(inner: &str, base: usize, out: &mut Vec<LocRef>) {
    let bytes = inner.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'$' {
            let Some(rel) = bytes[i + 1..].iter().position(|&b| b == b'$') else {
                break;
            };
            let close = i + 1 + rel;
            if close > i + 1 {
                out.push(LocRef {
                    name: (base + i + 1, base + close),
                    full: (base + i, base + close + 1),
                });
            }
            i = close + 1;
        } else {
            i += 1;
        }
    }
}

fn collect_loc_data(clean: &str) -> (Vec<LocEntrySpans>, Vec<LocRef>) {
    let offsets = LineOffsets::new(clean);
    let mut entries = Vec::new();
    let mut refs = Vec::new();
    for (i, line) in clean.lines().enumerate() {
        let base = offsets.line_start(i);
        let Some(entry) = loc_entry_on_line(line, base) else {
            continue;
        };
        if let Some((is, ie)) = entry.inner {
            if let Some(inner_text) = clean.get(is..ie) {
                collect_placeholder_refs(inner_text, is, &mut refs);
            }
        }
        entries.push(entry);
    }
    (entries, refs)
}

/// Document highlights for a localization file (`hoi4-localisation`).
pub(crate) fn loc_highlights(text: &str, position: Position) -> Option<Vec<DocumentHighlight>> {
    let (clean, shift) = strip_bom(text);
    let offsets = LineOffsets::new(text);
    let mapper = RangeMapper::new(text);
    let byte_pos = to_byte_position(text, position);
    if byte_pos.line as usize >= offsets.line_count() {
        return None;
    }
    let cursor = offsets.offset(byte_pos.line, byte_pos.character);
    let clean_cursor = cursor.checked_sub(shift)?;

    let (entries, refs) = collect_loc_data(clean);
    let to_orig = |span: Span| (span.0 + shift, span.1 + shift);

    let ref_hit = refs
        .iter()
        .find(|r| r.full.0 <= clean_cursor && clean_cursor <= r.full.1)
        .map(|r| r.name);
    let key_hit = entries
        .iter()
        .find(|e| e.key.0 <= clean_cursor && clean_cursor <= e.key.1)
        .map(|e| e.key);

    let mut items: Vec<(Span, DocumentHighlightKind)> = Vec::new();
    if let Some(symbol_span) = ref_hit.or(key_hit) {
        let symbol = clean.get(symbol_span.0..symbol_span.1)?;
        for entry in &entries {
            if clean.get(entry.key.0..entry.key.1) == Some(symbol) {
                items.push((to_orig(entry.key), DocumentHighlightKind::WRITE));
            }
        }
        for reference in &refs {
            if clean.get(reference.name.0..reference.name.1) == Some(symbol) {
                items.push((to_orig(reference.name), DocumentHighlightKind::READ));
            }
        }
    } else {
        let token = token_at(clean, clean_cursor)?;
        let symbol = clean.get(token.0..token.1)?;
        for span in identifier_spans(clean) {
            if clean.get(span.0..span.1) == Some(symbol) {
                items.push((to_orig(span), DocumentHighlightKind::TEXT));
            }
        }
    }
    finish_highlights(items, &offsets, &mapper)
}

// ── Line data ─────────────────────────────────────────────────────────────

/// Document highlights for line-data documents (`*.csv`, `map/*.txt` tables):
/// identical tokens as TEXT.
pub(crate) fn line_highlights(text: &str, position: Position) -> Option<Vec<DocumentHighlight>> {
    let offsets = LineOffsets::new(text);
    let mapper = RangeMapper::new(text);
    let byte_pos = to_byte_position(text, position);
    if byte_pos.line as usize >= offsets.line_count() {
        return None;
    }
    let cursor = offsets.offset(byte_pos.line, byte_pos.character);
    let token = token_at(text, cursor)?;
    let symbol = text.get(token.0..token.1)?;
    let items = identifier_spans(text)
        .into_iter()
        .filter(|&(s, e)| text.get(s..e) == Some(symbol))
        .map(|span| (span, DocumentHighlightKind::TEXT))
        .collect();
    finish_highlights(items, &offsets, &mapper)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parser::parse_script;

    fn script(text: &str) -> ast::Script {
        parse_script(text).0
    }

    fn pos(line: u32, character: u32) -> Position {
        Position { line, character }
    }

    fn as_tuples(result: Option<Vec<DocumentHighlight>>) -> Vec<((u32, u32), (u32, u32), u8)> {
        result
            .unwrap_or_default()
            .into_iter()
            .map(|h| {
                let kind = match h.kind {
                    Some(k) if k == DocumentHighlightKind::WRITE => 3,
                    Some(k) if k == DocumentHighlightKind::READ => 2,
                    _ => 1,
                };
                (
                    (h.range.start.line, h.range.start.character),
                    (h.range.end.line, h.range.end.character),
                    kind,
                )
            })
            .collect()
    }

    #[test]
    fn script_key_highlights_writes_and_reads() {
        let text = "ideas = {\n    my_category = {\n        my_idea = { picture = foo }\n    }\n}\nadd_ideas = my_idea\n";
        assert_eq!(
            as_tuples(script_highlights(&script(text), pos(2, 9))),
            vec![((2, 8), (2, 15), 3), ((5, 12), (5, 19), 2),]
        );
    }

    #[test]
    fn script_comparison_operand_is_read() {
        let text = "check_variable = { my_var > 0 }\nmy_var = 4\n";
        assert_eq!(
            as_tuples(script_highlights(&script(text), pos(0, 20))),
            vec![((0, 19), (0, 25), 2), ((1, 0), (1, 6), 3),]
        );
    }

    #[test]
    fn script_quoted_string_matches_identical_literals() {
        let text = "a = \"Trial of Allegiance\"\nb = \"Trial of Allegiance\"\nc = \"Other\"\n";
        assert_eq!(
            as_tuples(script_highlights(&script(text), pos(0, 6))),
            vec![((0, 4), (0, 25), 1), ((1, 4), (1, 25), 1),]
        );
    }

    #[test]
    fn script_comment_falls_back_to_text_occurrences() {
        let text = "add_political_power = 10\n# add_political_power note\n";
        assert_eq!(
            as_tuples(script_highlights(&script(text), pos(1, 5))),
            vec![((0, 0), (0, 19), 1), ((1, 2), (1, 21), 1),]
        );
    }

    #[test]
    fn script_highlights_use_utf16_columns() {
        let text = "a = \"caf\u{e9}\"\nb = \"caf\u{e9}\"\n";
        assert_eq!(
            as_tuples(script_highlights(&script(text), pos(0, 6))),
            vec![((0, 4), (0, 10), 1), ((1, 4), (1, 10), 1),]
        );
    }

    #[test]
    fn loc_key_and_placeholder_share_highlights() {
        let text =
            "l_english:\n KEY_A: \"Value\"\n KEY_B: \"Uses $KEY_A$ here\"\n KEY_A: \"Duplicate\"\n";
        let expected = vec![
            ((1, 1), (1, 6), 3),
            ((2, 15), (2, 20), 2),
            ((3, 1), (3, 6), 3),
        ];
        assert_eq!(as_tuples(loc_highlights(text, pos(1, 2))), expected);
        assert_eq!(as_tuples(loc_highlights(text, pos(2, 16))), expected);
    }

    #[test]
    fn loc_value_text_falls_back_to_token_occurrences() {
        let text = "l_english:\n KEY: \"German Reich\"\n OTHER: \"German Empire\"\n";
        assert_eq!(
            as_tuples(loc_highlights(text, pos(1, 10))),
            vec![((1, 7), (1, 13), 1), ((2, 9), (2, 15), 1),]
        );
    }

    #[test]
    fn loc_bom_key_highlights_map_to_utf16_columns() {
        let text = "\u{feff}l_english:\n KEY: \"v\"\n KEY: \"w\"\n";
        assert_eq!(
            as_tuples(loc_highlights(text, pos(1, 2))),
            vec![((1, 1), (1, 4), 3), ((2, 1), (2, 4), 3),]
        );
    }

    #[test]
    fn line_data_highlights_identical_tokens() {
        let text = "1;land;forest\n2;sea;forest\n3;land;plains\n";
        assert_eq!(
            as_tuples(line_highlights(text, pos(0, 2))),
            vec![((0, 2), (0, 6), 1), ((2, 2), (2, 6), 1),]
        );
    }
}
