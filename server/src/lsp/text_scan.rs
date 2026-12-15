//! Shared lexical helpers for the text-oriented LSP handlers.
//!
//! Selection ranges and document highlights both work on byte spans
//! `(start, end)` (end exclusive) against the live document text, convert
//! client UTF-16 positions once at the entry (`to_byte_position`) and emit
//! UTF-16 ranges through `RangeMapper`. The line-offset table, token scan and
//! localization entry grammar live here so the two handlers cannot drift.

use crate::parser::parser::is_identifier_char;

/// Byte span into the document text; `end` is exclusive.
pub(crate) type Span = (usize, usize);

// ── Line offsets ──────────────────────────────────────────────────────────

pub(crate) struct LineOffsets {
    starts: Vec<usize>,
    text_len: usize,
}

impl LineOffsets {
    pub(crate) fn new(text: &str) -> Self {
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

    pub(crate) fn line_count(&self) -> usize {
        self.starts.len()
    }

    pub(crate) fn line_of(&self, offset: usize) -> usize {
        let offset = offset.min(self.text_len);
        match self.starts.binary_search(&offset) {
            Ok(i) => i,
            Err(i) => i.saturating_sub(1),
        }
    }

    pub(crate) fn col_of(&self, offset: usize) -> usize {
        offset.min(self.text_len) - self.starts[self.line_of(offset)]
    }

    pub(crate) fn line_start(&self, line: usize) -> usize {
        self.starts.get(line).copied().unwrap_or(self.text_len)
    }

    /// End of `line` without its `\n` / `\r\n` terminator.
    pub(crate) fn line_end(&self, text: &str, line: usize) -> usize {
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

    pub(crate) fn offset(&self, line: u32, byte_col: u32) -> usize {
        (self.line_start(line as usize) + byte_col as usize).min(self.text_len)
    }

    pub(crate) fn to_ast_range(&self, span: Span) -> crate::parser::ast::Range {
        crate::parser::ast::Range {
            start_line: self.line_of(span.0) as u32,
            start_col: self.col_of(span.0) as u32,
            end_line: self.line_of(span.1) as u32,
            end_col: self.col_of(span.1) as u32,
        }
    }

    pub(crate) fn ast_to_span(&self, range: &crate::parser::ast::Range) -> Span {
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
pub(crate) fn strip_bom(text: &str) -> (&str, usize) {
    match text.strip_prefix('\u{feff}') {
        Some(rest) => (rest, text.len() - rest.len()),
        None => (text, 0),
    }
}

pub(crate) fn trimmed_span(text: &str, span: Span) -> Option<Span> {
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
pub(crate) fn token_at(text: &str, cursor: usize) -> Option<Span> {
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

/// Every maximal `is_identifier_char` run in `text`, as byte spans. Used by
/// document highlights for the plain-text fallback (comments, unparsed
/// regions, line-data files).
pub(crate) fn identifier_spans(text: &str) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut start: Option<usize> = None;
    for (i, c) in text.char_indices() {
        if is_identifier_char(c) {
            if start.is_none() {
                start = Some(i);
            }
        } else if let Some(s) = start.take() {
            spans.push((s, i));
        }
    }
    if let Some(s) = start {
        spans.push((s, text.len()));
    }
    spans
}

pub(crate) struct LexicalScan {
    pub comments: Vec<Span>,
    pub quoted: Vec<Span>,
    pub brace_inner: Vec<Span>,
}

/// One byte pass over the text: `#` comments (to end of line), `"` strings
/// (backslash escapes; multi-byte UTF-8 bodies are skipped bytewise safely
/// because ASCII delimiters never occur in continuation bytes), and brace
/// pairs with their interior span.
pub(crate) fn scan_lexical(text: &str) -> LexicalScan {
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

/// Whether a `scan_lexical` quoted span ends with an unescaped closing quote
/// (a span that ran to EOF may end inside the literal). Counts the backslash
/// run before the final byte so `\\"` still closes while `\"` does not.
pub(crate) fn quoted_span_is_closed(text: &str, span: Span) -> bool {
    let (start, end) = span;
    if end < start + 2 || text.as_bytes().get(end - 1) != Some(&b'"') {
        return false;
    }
    let bytes = text.as_bytes();
    let mut backslashes = 0usize;
    let mut i = end - 1;
    while i > start + 1 && bytes[i - 1] == b'\\' {
        backslashes += 1;
        i -= 1;
    }
    backslashes.is_multiple_of(2)
}

/// The raw text between a quoted span's quotes (escapes untouched). An
/// unterminated span's content runs to the end of the file.
pub(crate) fn quoted_inner(text: &str, span: Span) -> Option<&str> {
    let (start, end) = span;
    let slice = text.get(start..end)?;
    if !slice.starts_with('"') {
        return None;
    }
    let inner_end = if quoted_span_is_closed(text, span) {
        end.checked_sub(1)?
    } else {
        end
    };
    text.get(start + 1..inner_end)
}

// ── Localization entries ──────────────────────────────────────────────────

pub(crate) fn is_loc_key_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-'
}

/// Structured spans of a localization entry on one line (`KEY:ver "value"`),
/// in byte offsets relative to `base` (the line start).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LocEntrySpans {
    pub key: Span,
    pub quoted: Span,
    pub inner: Option<Span>,
    pub whole: Span,
}

/// Parse one localization line against `base`. Returns `None` for comments,
/// headers, blanks and lines without a quoting value.
pub(crate) fn loc_entry_on_line(line: &str, base: usize) -> Option<LocEntrySpans> {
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
        return None;
    }
    p += 1;
    while p < line.len() && bytes[p].is_ascii_digit() {
        p += 1;
    }
    while p < line.len() && matches!(bytes[p], b' ' | b'\t') {
        p += 1;
    }
    if bytes.get(p) != Some(&b'"') {
        return None;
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
    let close = close?;
    Some(LocEntrySpans {
        key: (base + key_start, base + key_end),
        quoted: (base + open, base + close),
        inner: (close > open + 2).then_some((base + open + 1, base + close - 1)),
        whole: (base + key_start, base + close),
    })
}

// ── Localization placeholders ─────────────────────────────────────────────

/// A `$NAME$` reference inside a localization value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LocPlaceholder {
    /// Key name inside the `$...$` sigils.
    pub name: Span,
    /// The whole `$NAME$` placeholder, for cursor hit-testing.
    pub full: Span,
}

/// Parse `$NAME$` references out of a localization value interior starting at
/// byte offset `base`.
pub(crate) fn collect_placeholder_refs(inner: &str, base: usize, out: &mut Vec<LocPlaceholder>) {
    let bytes = inner.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'$' {
            let Some(rel) = bytes[i + 1..].iter().position(|&b| b == b'$') else {
                break;
            };
            let close = i + 1 + rel;
            if close > i + 1 {
                out.push(LocPlaceholder {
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

/// Parsed entries and `$NAME$` references of a localization file in clean
/// (BOM-stripped) coordinates.
pub(crate) struct LocFileData {
    pub entries: Vec<LocEntrySpans>,
    pub refs: Vec<LocPlaceholder>,
}

pub(crate) fn collect_loc_data(clean: &str) -> LocFileData {
    let offsets = LineOffsets::new(clean);
    let mut data = LocFileData {
        entries: Vec::new(),
        refs: Vec::new(),
    };
    for (i, line) in clean.lines().enumerate() {
        let base = offsets.line_start(i);
        let Some(entry) = loc_entry_on_line(line, base) else {
            continue;
        };
        if let Some((is, ie)) = entry.inner {
            if let Some(inner_text) = clean.get(is..ie) {
                collect_placeholder_refs(inner_text, is, &mut data.refs);
            }
        }
        data.entries.push(entry);
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoted_inner_handles_closed_escaped_and_unterminated() {
        assert_eq!(quoted_inner("\"ab\"", (0, 4)), Some("ab"));
        assert_eq!(quoted_inner("\"a\\\"b\"", (0, 6)), Some("a\\\"b"));
        assert_eq!(quoted_inner("\"ab", (0, 3)), Some("ab"));
        assert_eq!(quoted_inner("\"\"", (0, 2)), Some(""));
    }

    #[test]
    fn loc_entry_on_line_parses_key_and_value_spans() {
        let entry = loc_entry_on_line(" KEY:0 \"Hello world\"", 100).unwrap();
        assert_eq!(entry.key, (101, 104));
        assert_eq!(entry.quoted, (107, 120));
        assert_eq!(entry.inner, Some((108, 119)));
        assert_eq!(entry.whole, (101, 120));
        assert!(loc_entry_on_line("l_english:", 0).is_none());
        assert!(loc_entry_on_line(" # note", 0).is_none());
    }

    #[test]
    fn identifier_spans_are_maximal_runs() {
        assert_eq!(identifier_spans("a = { b:2 }"), vec![(0, 1), (6, 9)]);
    }

    #[test]
    fn collect_loc_data_finds_entries_and_placeholders() {
        let data = collect_loc_data("l_english:\n KEY: \"Uses $OTHER$ here\"\n");
        assert_eq!(data.entries.len(), 1);
        assert_eq!(data.entries[0].key, (12, 15));
        assert_eq!(data.refs.len(), 1);
        assert_eq!(data.refs[0].name, (24, 29));
        assert_eq!(data.refs[0].full, (23, 30));
    }
}
