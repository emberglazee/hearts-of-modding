//! Selection ranges: the Expand Selection ladder for each editor language.
//!
//! Every request answers one ladder per cursor position, innermost first.
//! Ranges are collected as byte spans, filtered to those containing the
//! cursor, sorted by length and kept only while they strictly contain the
//! previous span. That guarantees the first range contains the position, every
//! parent contains its child, and the last range is the whole document.
//!
//! Script files use the fresh AST for statement, block and quoted-string
//! structure plus one lexical pass for comments and braces (the parser drops
//! comments inside blocks). Localization and line-data files are line-oriented
//! and get their ladders from their line grammar; line data also splits the
//! cursor line on `;` for cells.

use crate::lsp::folding_range_handler::loc_language_header;
use crate::parser::ast;
use crate::parser::parser::is_identifier_char;
use crate::utils::lsp_convert::{RangeMapper, to_byte_position};
use tower_lsp_server::ls_types::{Position, SelectionRange};

/// Byte span into the document text; `end` is exclusive.
type Span = (usize, usize);

// ── Line offsets ──────────────────────────────────────────────────────────

struct LineOffsets {
    starts: Vec<usize>,
    text_len: usize,
}

impl LineOffsets {
    fn new(text: &str) -> Self {
        let mut starts = vec![0usize];
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' {
                starts.push(i + 1);
            }
        }
        Self {
            starts,
            text_len: text.len(),
        }
    }

    fn line_count(&self) -> usize {
        self.starts.len()
    }

    fn line_of(&self, offset: usize) -> usize {
        let offset = offset.min(self.text_len);
        match self.starts.binary_search(&offset) {
            Ok(i) => i,
            Err(i) => i.saturating_sub(1),
        }
    }

    fn col_of(&self, offset: usize) -> usize {
        offset.min(self.text_len) - self.starts[self.line_of(offset)]
    }

    fn line_start(&self, line: usize) -> usize {
        self.starts.get(line).copied().unwrap_or(self.text_len)
    }

    /// End of `line` without its `\n` / `\r\n` terminator.
    fn line_end(&self, text: &str, line: usize) -> usize {
        let end = if line + 1 < self.starts.len() {
            self.starts[line + 1] - 1
        } else {
            self.text_len
        };
        if end > self.line_start(line) && text.as_bytes()[end - 1] == b'\r' {
            end - 1
        } else {
            end
        }
    }

    fn offset(&self, line: u32, byte_col: u32) -> usize {
        (self.line_start(line as usize) + byte_col as usize).min(self.text_len)
    }

    fn to_ast_range(&self, span: Span) -> crate::parser::ast::Range {
        crate::parser::ast::Range {
            start_line: self.line_of(span.0) as u32,
            start_col: self.col_of(span.0) as u32,
            end_line: self.line_of(span.1) as u32,
            end_col: self.col_of(span.1) as u32,
        }
    }

    fn ast_to_span(&self, range: &crate::parser::ast::Range) -> Span {
        let start = self.offset(range.start_line, range.start_col);
        let end = self.offset(range.end_line, range.end_col);
        if start <= end {
            (start, end)
        } else {
            (end, start)
        }
    }
}

// ── Shared span helpers ───────────────────────────────────────────────────

/// Strip a leading BOM for scanning; returns the clean slice and the byte
/// length removed, so spans found on the slice can be shifted back to editor
/// coordinates (a BOM in the buffer is one UTF-16 unit at line 0).
fn strip_bom(text: &str) -> (&str, usize) {
    match text.strip_prefix('\u{feff}') {
        Some(rest) => (rest, text.len() - rest.len()),
        None => (text, 0),
    }
}

fn trimmed_span(text: &str, span: Span) -> Option<Span> {
    let slice = text.get(span.0..span.1)?;
    let lead = slice.len() - slice.trim_start().len();
    let trail = slice.len() - slice.trim_end().len();
    if lead + trail >= slice.len() {
        return None;
    }
    Some((span.0 + lead, span.1 - trail))
}

/// The HOI4 identifier run touching `cursor` (its end boundary counts as
/// inside, so a cursor after a word still selects the word).
fn token_at(text: &str, cursor: usize) -> Option<Span> {
    let cursor = cursor.min(text.len());
    if !text.is_char_boundary(cursor) {
        return None;
    }
    let mut start = cursor;
    while start > 0 {
        let Some((i, c)) = text[..start].char_indices().next_back() else {
            break;
        };
        if !is_identifier_char(c) {
            break;
        }
        start = i;
    }
    let mut end = cursor;
    while let Some(c) = text[end..].chars().next() {
        if !is_identifier_char(c) {
            break;
        }
        end += c.len_utf8();
    }
    (start < end).then_some((start, end))
}

struct LexicalScan {
    comments: Vec<Span>,
    quoted: Vec<Span>,
    brace_inner: Vec<Span>,
}

/// One byte pass over the text: `#` comments (to end of line), `"` strings
/// (backslash escapes; multi-byte UTF-8 bodies are skipped bytewise safely
/// because ASCII delimiters never occur in continuation bytes), and brace
/// pairs with their interior span.
fn scan_lexical(text: &str) -> LexicalScan {
    let mut scan = LexicalScan {
        comments: Vec::new(),
        quoted: Vec::new(),
        brace_inner: Vec::new(),
    };
    let bytes = text.as_bytes();
    let mut braces: Vec<usize> = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'#' => {
                let start = i;
                while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
                    i += 1;
                }
                scan.comments.push((start, i));
            }
            b'"' => {
                let start = i;
                i += 1;
                while i < bytes.len() {
                    match bytes[i] {
                        b'\\' => i += 2,
                        b'"' => {
                            i += 1;
                            break;
                        }
                        _ => i += 1,
                    }
                }
                scan.quoted.push((start, i.min(bytes.len())));
            }
            b'{' => {
                braces.push(i);
                i += 1;
            }
            b'}' => {
                if let Some(open) = braces.pop() {
                    if i > open + 1 {
                        scan.brace_inner.push((open + 1, i));
                    }
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    scan
}

/// Build the innermost-first selection chain from a candidate pool.
///
/// Only spans that contain the cursor (inclusive endpoints) and are non-empty
/// survive; sorting small to large and keeping strict supersets means the
/// emitted chain is a valid parent ladder ending in the whole document.
fn build_chain(
    mut candidates: Vec<Span>,
    cursor: usize,
    text: &str,
    offsets: &LineOffsets,
    mapper: &RangeMapper,
) -> SelectionRange {
    let cursor = cursor.min(text.len());
    candidates.retain(|&(s, e)| s < e && s <= cursor && cursor <= e);
    candidates.sort_by_key(|&(s, e)| (e - s, s, e));
    candidates.dedup();

    let mut chain: Vec<Span> = Vec::new();
    for span in candidates {
        let fits = match chain.last() {
            None => true,
            Some(&(ps, pe)) => span.0 <= ps && span.1 >= pe && (span.0 < ps || span.1 > pe),
        };
        if fits {
            chain.push(span);
        }
    }

    let doc = (0, text.len());
    if chain.is_empty() {
        chain.push(doc);
    } else if let Some(&(s, e)) = chain.last() {
        if (s, e) != doc && doc.0 <= s && doc.1 >= e && (doc.0 < s || doc.1 > e) {
            chain.push(doc);
        }
    }

    let mut node: Option<SelectionRange> = None;
    for &span in chain.iter().rev() {
        node = Some(SelectionRange {
            range: mapper.range(&offsets.to_ast_range(span)),
            parent: node.map(Box::new),
        });
    }
    node.expect("the chain always contains at least the document range")
}

/// Selection-range ladder for line-data documents (`*.csv`, `map/*.txt` tables).
pub(crate) fn line_selection_ranges(text: &str, positions: &[Position]) -> Vec<SelectionRange> {
    let (clean, shift) = strip_bom(text);
    let offsets = LineOffsets::new(text);
    let mapper = RangeMapper::new(text);
    let scan = scan_lexical(clean);

    let mut base: Vec<Span> = Vec::new();
    for &(s, e) in &scan.comments {
        base.push((s + shift, e + shift));
    }
    for &(s, e) in &scan.quoted {
        base.push((s + shift, e + shift));
        if e > s + 2 {
            base.push((s + 1 + shift, e - 1 + shift));
        }
    }

    positions
        .iter()
        .map(|position| {
            let byte_pos = to_byte_position(text, *position);
            let line = byte_pos.line as usize;
            let cursor = offsets.offset(byte_pos.line, byte_pos.character);
            let mut candidates = base.clone();

            if line < offsets.line_count() {
                let raw = (offsets.line_start(line), offsets.line_end(text, line));
                match trimmed_span(text, raw) {
                    Some(trimmed) if trimmed.0 <= cursor && cursor <= trimmed.1 => {
                        candidates.push(trimmed);
                    }
                    _ => candidates.push(raw),
                }
                // `;`-delimited cells: the raw span covers padding, the trimmed
                // span covers the value itself.
                let line_text = &text[raw.0..raw.1];
                let mut seg_start = raw.0;
                for part in line_text.split(';') {
                    let seg_end = seg_start + part.len();
                    if seg_start <= cursor && cursor <= seg_end {
                        candidates.push((seg_start, seg_end));
                        if let Some(trimmed) = trimmed_span(text, (seg_start, seg_end)) {
                            candidates.push(trimmed);
                        }
                        break;
                    }
                    seg_start = seg_end + 1;
                }
            }

            if cursor >= shift {
                if let Some((s, e)) = token_at(clean, cursor - shift) {
                    candidates.push((s + shift, e + shift));
                }
            }

            build_chain(candidates, cursor, text, &offsets, &mapper)
        })
        .collect()
}

/// Selection-range ladder for script documents (`hoi4`).
pub(crate) fn script_selection_ranges(
    script: &ast::Script,
    positions: &[Position],
) -> Vec<SelectionRange> {
    let text: &str = &script.source;
    let offsets = LineOffsets::new(text);
    let mapper = RangeMapper::new(text);
    let scan = scan_lexical(text);

    let mut base: Vec<Span> = Vec::new();
    collect_ast_candidates(&script.entries, &offsets, &mut base);
    base.extend(scan.comments);
    for &(s, e) in &scan.quoted {
        base.push((s, e));
        if e > s + 2 {
            base.push((s + 1, e - 1));
        }
    }
    base.extend(scan.brace_inner);

    positions
        .iter()
        .map(|position| {
            let byte_pos = to_byte_position(text, *position);
            let line = byte_pos.line as usize;
            let cursor = offsets.offset(byte_pos.line, byte_pos.character);
            let mut candidates = base.clone();

            if line < offsets.line_count() {
                let raw = (offsets.line_start(line), offsets.line_end(text, line));
                match trimmed_span(text, raw) {
                    Some(trimmed) if trimmed.0 <= cursor && cursor <= trimmed.1 => {
                        candidates.push(trimmed);
                    }
                    _ => candidates.push(raw),
                }
            }
            if let Some(token) = token_at(text, cursor) {
                candidates.push(token);
            }

            build_chain(candidates, cursor, text, &offsets, &mapper)
        })
        .collect()
}

fn collect_ast_candidates(entries: &[ast::Entry], offsets: &LineOffsets, out: &mut Vec<Span>) {
    for entry in entries {
        match entry {
            ast::Entry::Assignment(assignment) => {
                let key = offsets.ast_to_span(&assignment.key_range);
                let value = offsets.ast_to_span(&assignment.value.range);
                out.push(key);
                out.push((key.0.min(value.0), key.1.max(value.1)));
                if !matches!(
                    &assignment.value.value,
                    ast::Value::Block(_) | ast::Value::TaggedBlock(..)
                ) {
                    out.push(value);
                }
                collect_value_candidates(&assignment.value, offsets, out);
            }
            ast::Entry::Value(nodeed) => {
                out.push(offsets.ast_to_span(&nodeed.range));
                collect_value_candidates(nodeed, offsets, out);
            }
            ast::Entry::Comment(_, range) => {
                out.push(offsets.ast_to_span(range));
            }
        }
    }
}

fn collect_value_candidates(nodeed: &ast::NodeedValue, offsets: &LineOffsets, out: &mut Vec<Span>) {
    let outer = offsets.ast_to_span(&nodeed.range);
    match &nodeed.value {
        ast::Value::QuotedString(_) => {
            if outer.1 > outer.0 + 2 {
                out.push((outer.0 + 1, outer.1 - 1));
            }
        }
        ast::Value::Block(entries) => {
            // `outer` spans `{`..after `}`; only the interior is a new step,
            // the statement/entry span already covers the braces.
            if outer.1 > outer.0 + 2 {
                out.push((outer.0 + 1, outer.1 - 1));
            }
            collect_ast_candidates(entries, offsets, out);
        }
        ast::Value::TaggedBlock(_, entries, block_range) => {
            let braces = offsets.ast_to_span(block_range);
            if braces.1 > braces.0 + 2 {
                out.push((braces.0 + 1, braces.1 - 1));
            }
            collect_ast_candidates(entries, offsets, out);
        }
        _ => {}
    }
}

/// Selection-range ladder for localization files (`hoi4-localisation`).
pub(crate) fn loc_selection_ranges(text: &str, positions: &[Position]) -> Vec<SelectionRange> {
    let (clean, shift) = strip_bom(text);
    let offsets = LineOffsets::new(text);
    let mapper = RangeMapper::new(text);
    let scan = scan_lexical(clean);

    let mut base: Vec<Span> = Vec::new();
    for &(s, e) in &scan.comments {
        base.push((s + shift, e + shift));
    }
    for &(s, e) in &scan.quoted {
        base.push((s + shift, e + shift));
        if e > s + 2 {
            base.push((s + 1 + shift, e - 1 + shift));
        }
    }

    let lines: Vec<&str> = clean.lines().collect();
    let clean_offsets = LineOffsets::new(clean);

    // Language bodies run from the header line through the last non-empty
    // line of the section, capped at the next language header.
    let headers: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| loc_language_header(line).is_some())
        .map(|(i, _)| i)
        .collect();
    let last_content = lines.iter().rposition(|line| !line.trim().is_empty());
    for (i, &start) in headers.iter().enumerate() {
        let end = headers
            .get(i + 1)
            .map(|&next| next.saturating_sub(1))
            .unwrap_or(lines.len().saturating_sub(1));
        let end = match last_content {
            Some(last) => end.min(last),
            None => end,
        };
        if end > start {
            // Use the editor text's own line boundaries so a leading BOM stays
            // inside line 0 and every section contains its header line.
            base.push((offsets.line_start(start), offsets.line_end(text, end)));
        }
    }

    for (i, line) in lines.iter().enumerate() {
        let line_base = clean_offsets.line_start(i);
        for span in loc_entry_spans(line, line_base) {
            base.push((span.0 + shift, span.1 + shift));
        }
    }

    positions
        .iter()
        .map(|position| {
            let byte_pos = to_byte_position(text, *position);
            let line = byte_pos.line as usize;
            let cursor = offsets.offset(byte_pos.line, byte_pos.character);
            let mut candidates = base.clone();

            if line < offsets.line_count() {
                let raw = (offsets.line_start(line), offsets.line_end(text, line));
                match trimmed_span(text, raw) {
                    Some(trimmed) if trimmed.0 <= cursor && cursor <= trimmed.1 => {
                        candidates.push(trimmed);
                    }
                    _ => candidates.push(raw),
                }
            }
            if cursor >= shift {
                if let Some((s, e)) = token_at(clean, cursor - shift) {
                    candidates.push((s + shift, e + shift));
                }
            }

            build_chain(candidates, cursor, text, &offsets, &mapper)
        })
        .collect()
}

fn is_loc_key_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-'
}

/// Spans of a localization entry on one line: key, quoted value, value
/// interior and the whole entry from key to closing quote. Empty when the
/// line is not a `KEY:ver "value"` entry (comments, headers, blanks).
fn loc_entry_spans(line: &str, base: usize) -> Vec<Span> {
    let mut spans = Vec::new();
    let bytes = line.as_bytes();
    let lead = line.len() - line.trim_start().len();
    let mut p = lead;
    let key_start = p;
    while p < line.len() {
        let Some(c) = line[p..].chars().next() else {
            break;
        };
        if !is_loc_key_char(c) {
            break;
        }
        p += c.len_utf8();
    }
    let key_end = p;
    if key_end == key_start || bytes.get(p) != Some(&b':') {
        return spans;
    }
    p += 1;
    while p < line.len() && bytes[p].is_ascii_digit() {
        p += 1;
    }
    while p < line.len() && matches!(bytes[p], b' ' | b'\t') {
        p += 1;
    }
    if bytes.get(p) != Some(&b'"') {
        return spans;
    }
    let open = p;
    p += 1;
    let mut close = None;
    while p < line.len() {
        match bytes[p] {
            b'\\' => p += 2,
            b'"' => {
                p += 1;
                close = Some(p);
                break;
            }
            _ => p += 1,
        }
    }
    let Some(close) = close else {
        return spans;
    };
    spans.push((base + key_start, base + key_end));
    spans.push((base + open, base + close));
    if close > open + 2 {
        spans.push((base + open + 1, base + close - 1));
    }
    spans.push((base + key_start, base + close));
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chain(range: &SelectionRange) -> Vec<((u32, u32), (u32, u32))> {
        let mut out = Vec::new();
        let mut node = Some(range);
        while let Some(current) = node {
            out.push((
                (current.range.start.line, current.range.start.character),
                (current.range.end.line, current.range.end.character),
            ));
            node = current.parent.as_deref();
        }
        out
    }

    fn pos(line: u32, character: u32) -> Position {
        Position { line, character }
    }

    #[test]
    fn token_boundaries_follow_identifier_chars() {
        assert_eq!(token_at("abc def", 2), Some((0, 3)));
        assert_eq!(token_at("abc def", 3), Some((0, 3)));
        assert_eq!(token_at("abc def", 4), Some((4, 7)));
        assert_eq!(token_at("abc = 1", 4), None);
        let text = "café = 1";
        assert_eq!(token_at(text, 5), Some((0, 5)));
    }

    #[test]
    fn line_cells_split_on_semicolons() {
        let text = "1; my_terrain ;0\n";
        let result = line_selection_ranges(text, &[pos(0, 5)]);
        assert_eq!(
            chain(&result[0]),
            vec![
                ((0, 3), (0, 13)),
                ((0, 2), (0, 14)),
                ((0, 0), (0, 16)),
                ((0, 0), (1, 0)),
            ]
        );
    }

    #[test]
    fn line_whitespace_inside_a_cell_starts_at_the_raw_cell() {
        let text = "1; my_terrain ;0\n";
        let result = line_selection_ranges(text, &[pos(0, 2)]);
        assert_eq!(
            chain(&result[0]),
            vec![((0, 2), (0, 14)), ((0, 0), (0, 16)), ((0, 0), (1, 0)),]
        );
    }
    fn script(text: &str) -> crate::parser::ast::Script {
        crate::parser::parser::parse_script(text).0
    }

    #[test]
    fn script_ladder_walks_token_statement_block_and_definition() {
        let text = "focus_tree = {\n    focus = {\n        id = my_focus\n    }\n}\n";
        let result = script_selection_ranges(&script(text), &[pos(2, 14)]);
        assert_eq!(
            chain(&result[0]),
            vec![
                ((2, 13), (2, 21)),
                ((2, 8), (2, 21)),
                ((1, 13), (3, 4)),
                ((1, 4), (3, 5)),
                ((0, 14), (4, 0)),
                ((0, 0), (4, 1)),
                ((0, 0), (5, 0)),
            ]
        );
    }

    #[test]
    fn script_quoted_string_steps_through_content_and_quotes() {
        let text = "title = \"Hello world\"\n";
        let result = script_selection_ranges(&script(text), &[pos(0, 10)]);
        assert_eq!(
            chain(&result[0]),
            vec![
                ((0, 9), (0, 14)),
                ((0, 9), (0, 20)),
                ((0, 8), (0, 21)),
                ((0, 0), (0, 21)),
                ((0, 0), (1, 0)),
            ]
        );
    }

    #[test]
    fn script_comment_in_block_steps_to_block_body() {
        let text = "a = {\n    # note here\n    b = 1\n}\n";
        let result = script_selection_ranges(&script(text), &[pos(1, 7)]);
        assert_eq!(
            chain(&result[0]),
            vec![
                ((1, 6), (1, 10)),
                ((1, 4), (1, 15)),
                ((0, 5), (3, 0)),
                ((0, 0), (3, 1)),
                ((0, 0), (4, 0)),
            ]
        );
    }

    #[test]
    fn script_whitespace_position_starts_at_its_line() {
        let text = "a = {\n    b = 1\n}\n";
        let result = script_selection_ranges(&script(text), &[pos(1, 1)]);
        assert_eq!(
            chain(&result[0]),
            vec![
                ((1, 0), (1, 9)),
                ((0, 5), (2, 0)),
                ((0, 0), (2, 1)),
                ((0, 0), (3, 0)),
            ]
        );
    }

    #[test]
    fn script_ranges_use_utf16_columns() {
        let text = "a = \"café\"\n";
        let result = script_selection_ranges(&script(text), &[pos(0, 6)]);
        assert_eq!(
            chain(&result[0]),
            vec![
                ((0, 5), (0, 9)),
                ((0, 4), (0, 10)),
                ((0, 0), (0, 10)),
                ((0, 0), (1, 0)),
            ]
        );
    }

    #[test]
    fn empty_positions_return_empty_result() {
        assert!(script_selection_ranges(&script("a = 1\n"), &[]).is_empty());
    }

    #[test]
    fn loc_value_ladder_key_entry_section_document() {
        let text = "l_english:\n KEY:0 \"Hello world\"\n # note\nl_french:\n AUTRE: \"Bonjour\"\n";
        let result = loc_selection_ranges(text, &[pos(1, 16)]);
        assert_eq!(
            chain(&result[0]),
            vec![
                ((1, 14), (1, 19)),
                ((1, 8), (1, 19)),
                ((1, 7), (1, 20)),
                ((1, 1), (1, 20)),
                ((0, 0), (2, 7)),
                ((0, 0), (5, 0)),
            ]
        );
    }

    #[test]
    fn loc_key_selects_entry_then_section() {
        let text = "l_english:\n KEY: \"v\"\n";
        let result = loc_selection_ranges(text, &[pos(1, 2)]);
        assert_eq!(
            chain(&result[0]),
            vec![
                ((1, 1), (1, 4)),
                ((1, 1), (1, 5)),
                ((1, 1), (1, 9)),
                ((0, 0), (1, 9)),
                ((0, 0), (2, 0)),
            ]
        );
    }

    #[test]
    fn loc_comment_stops_at_section_and_document() {
        let text = "l_english:\n KEY:0 \"Hello world\"\n # note\n";
        let result = loc_selection_ranges(text, &[pos(2, 4)]);
        assert_eq!(
            chain(&result[0]),
            vec![
                ((2, 3), (2, 7)),
                ((2, 1), (2, 7)),
                ((0, 0), (2, 7)),
                ((0, 0), (3, 0)),
            ]
        );
    }

    #[test]
    fn loc_bom_header_token_maps_to_utf16_columns() {
        let text = "\u{feff}l_english:\n KEY: \"v\"\n";
        let result = loc_selection_ranges(text, &[pos(0, 3)]);
        assert_eq!(
            chain(&result[0]),
            vec![
                ((0, 1), (0, 11)),
                ((0, 0), (0, 11)),
                ((0, 0), (1, 9)),
                ((0, 0), (2, 0)),
            ]
        );
    }
}
