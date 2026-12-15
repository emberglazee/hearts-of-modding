//! Inlay hints: virtual text the editor draws without touching the document.
//!
//! Four providers, each gated by its own setting so noise stays controllable:
//! - the implicit `GFX_idea_` prefix on idea `picture` values;
//! - resolved English localization text after localization-key values
//!   (`title = KEY` shows the text behind `KEY`), plus a `missing loc` label
//!   when a strictly localization-typed key has no entry;
//! - the value of a file-local `@name = <scalar>` constant at every use;
//! - in non-English localization files, the English text beside each entry
//!   (the translator's reference overlay).
//!
//! Hints are annotations, never edits: they never change the file checksum.
//! Every position is UTF-16 (built through `RangeMapper`), and every hint is
//! filtered against the requested visible `range` because the client asks
//! again on scroll.

use std::collections::{HashMap, HashSet};

use dashmap::DashMap;
use tower_lsp_server::ls_types::{
    InlayHint, InlayHintLabel, InlayHintTooltip, MarkupContent, MarkupKind, Position, Range,
};

use crate::data::interner::InternedStr;
use crate::data::layered_value::LayeredValue;
use crate::lsp::folding_range_handler::loc_language_header;
use crate::lsp::text_scan::{LineOffsets, loc_entry_on_line, strip_bom};
use crate::parser::ast;
use crate::parser::loc_parser::LocEntry;
use crate::rules::localization::looks_like_literal_value;
use crate::rules::sprites::IDEA_PICTURE_PREFIX;
use crate::rules::visitor::is_idea_structure_key;
use crate::utils::loc_preview::{
    LocKeyKind, loc_reference_kind, localization_entry_markdown, plain_preview,
};
use crate::utils::lsp_convert::RangeMapper;

const LOC_PREVIEW_MAX_CHARS: usize = 60;
const TRANSLATION_PREVIEW_MAX_CHARS: usize = 80;
const CONSTANT_VALUE_MAX_CHARS: usize = 40;

/// Collect the `GFX_idea_` prefix hints for one document.
///
/// `range` is the editor's visible range in UTF-16 positions; only hints that
/// start inside it are returned (the client asks again on scroll).
pub(crate) fn idea_picture_prefix_hints(script: &ast::Script, range: &Range) -> Vec<InlayHint> {
    let mapper = RangeMapper::new(&script.source);
    let mut hints = Vec::new();
    let mut stack: Vec<&str> = Vec::new();
    walk_entries(
        &script.entries,
        &script.source,
        &mut stack,
        &mapper,
        range,
        &mut hints,
    );
    hints
}

fn walk_entries<'a>(
    entries: &'a [ast::Entry],
    source: &'a str,
    stack: &mut Vec<&'a str>,
    mapper: &RangeMapper,
    range: &Range,
    out: &mut Vec<InlayHint>,
) {
    for entry in entries {
        match entry {
            ast::Entry::Assignment(ass) => {
                let key = ass.key_text(source);

                if key.eq_ignore_ascii_case("picture") && is_idea_body(stack) {
                    if let Some(hint) = picture_hint(ass, source, mapper, range) {
                        out.push(hint);
                    }
                }

                match &ass.value.value {
                    ast::Value::Block(inner) | ast::Value::TaggedBlock(_, inner, _) => {
                        stack.push(key);
                        walk_entries(inner, source, stack, mapper, range, out);
                        stack.pop();
                    }
                    _ => {}
                }
            }
            // Blocks without a key (`Entry::Value`) are transparent here: they
            // do not add a level to the idea nesting.
            ast::Entry::Value(val) => match &val.value {
                ast::Value::Block(inner) | ast::Value::TaggedBlock(_, inner, _) => {
                    walk_entries(inner, source, stack, mapper, range, out);
                }
                _ => {}
            },
            ast::Entry::Comment(..) => {}
        }
    }
}

/// True when the entries currently being visited are an idea definition body.
///
/// The stack holds the enclosing block keys, so a `picture` value inside
/// `ideas > country > TAG_idea` sits at `["ideas", "country", "TAG_idea"]` and
/// one inside `hidden_ideas > TAG_idea` at `["hidden_ideas", "TAG_idea"]`. The
/// innermost key names the idea and must not be one of the idea structure keys
/// (`picture`, `allowed`, `modifier`, …) — those are properties, not ideas.
fn is_idea_body(stack: &[&str]) -> bool {
    let Some(anchor) = stack.first() else {
        return false;
    };
    let anchored =
        anchor.eq_ignore_ascii_case("ideas") || anchor.eq_ignore_ascii_case("hidden_ideas");
    if !anchored || !(stack.len() == 2 || stack.len() == 3) {
        return false;
    }
    stack.last().is_some_and(|key| !is_idea_structure_key(key))
}

fn picture_hint(
    ass: &ast::Assignment,
    source: &str,
    mapper: &RangeMapper,
    range: &Range,
) -> Option<InlayHint> {
    // Bare values only. A quoted value is a literal by construction, and the
    // engine's own files never quote a picture name.
    let ast::Value::String(span) = &ass.value.value else {
        return None;
    };
    let value = span.resolve(source);

    // Nothing to show when the prefix is already written out, and a dynamic
    // name (`[GetX]`) has no static resolution to display.
    if value.is_empty()
        || value.starts_with(IDEA_PICTURE_PREFIX)
        || value.contains('[')
        || value.contains(']')
    {
        return None;
    }

    let value_range = mapper.range(&ass.value.range);
    if !range_contains(range, &value_range.start) {
        return None;
    }

    Some(InlayHint {
        position: value_range.start,
        label: InlayHintLabel::String(IDEA_PICTURE_PREFIX.to_string()),
        kind: None,
        text_edits: None,
        tooltip: Some(InlayHintTooltip::String(
            "HOI4 loads an idea picture as the sprite GFX_idea_<name>".to_string(),
        )),
        padding_left: Some(false),
        // The hint must read as one token with the value it prefixes.
        padding_right: Some(false),
        data: None,
    })
}

// ── Localization preview / missing-loc hints ────────────────────────────────

struct LocHintCtx<'a> {
    source: &'a str,
    localization: &'a DashMap<InternedStr, LayeredValue<LocEntry>>,
    color_map: Option<&'a DashMap<InternedStr, String>>,
    mapper: RangeMapper,
    range: &'a Range,
    previews: bool,
    missing: bool,
    /// In `common/scripted_localisation/`, `name` and `text` are defined_text
    /// identifiers, not loc keys (same exclusion HOM005 applies).
    skip_scripted_loc_identifiers: bool,
    out: Vec<InlayHint>,
}

/// Localization previews and `missing loc` labels for a script document.
///
/// Only bare (`Value::String`) values are considered: a quoted value is inline
/// display text, matching the HOM005 rule. Dynamic values (`[Root.GetName]`)
/// have no static resolution and are skipped. The key table and both display
/// forms are shared with the hover handler (`utils/loc_preview.rs`).
pub(crate) fn localization_hints(
    script: &ast::Script,
    localization: &DashMap<InternedStr, LayeredValue<LocEntry>>,
    color_map: Option<&DashMap<InternedStr, String>>,
    range: &Range,
    previews: bool,
    missing: bool,
    skip_scripted_loc_identifiers: bool,
) -> Vec<InlayHint> {
    if !previews && !missing {
        return Vec::new();
    }
    let mut ctx = LocHintCtx {
        source: &script.source,
        localization,
        color_map,
        mapper: RangeMapper::new(&script.source),
        range,
        previews,
        missing,
        skip_scripted_loc_identifiers,
        out: Vec::new(),
    };
    walk_loc_entries(&script.entries, &mut ctx);
    ctx.out
}

fn walk_loc_entries(entries: &[ast::Entry], ctx: &mut LocHintCtx<'_>) {
    for entry in entries {
        match entry {
            ast::Entry::Assignment(ass) => {
                let key = ass.key_text(ctx.source);
                if let Some(kind) = loc_reference_kind(key) {
                    let skip_identifier = ctx.skip_scripted_loc_identifiers
                        && kind == LocKeyKind::Broad
                        && (key.eq_ignore_ascii_case("name") || key.eq_ignore_ascii_case("text"));
                    if !skip_identifier {
                        if let Some(hint) = loc_value_hint(ass, kind, ctx) {
                            ctx.out.push(hint);
                        }
                    }
                }
                match &ass.value.value {
                    ast::Value::Block(inner) | ast::Value::TaggedBlock(_, inner, _) => {
                        walk_loc_entries(inner, ctx);
                    }
                    _ => {}
                }
            }
            ast::Entry::Value(val) => match &val.value {
                ast::Value::Block(inner) | ast::Value::TaggedBlock(_, inner, _) => {
                    walk_loc_entries(inner, ctx);
                }
                _ => {}
            },
            ast::Entry::Comment(..) => {}
        }
    }
}

fn loc_value_hint(
    ass: &ast::Assignment,
    kind: LocKeyKind,
    ctx: &LocHintCtx<'_>,
) -> Option<InlayHint> {
    let ast::Value::String(span) = &ass.value.value else {
        return None;
    };
    let value = span.resolve(ctx.source);
    if value.is_empty() || value.contains('[') || value.contains(']') {
        return None;
    }

    let value_range = ctx.mapper.range(&ass.value.range);
    if !range_contains(ctx.range, &value_range.end) {
        return None;
    }

    if let Some(layered) = ctx.localization.get(value) {
        if !ctx.previews {
            return None;
        }
        let entry = layered.resolve();
        let label = plain_preview(&entry.value, Some(ctx.localization), LOC_PREVIEW_MAX_CHARS)?;
        return Some(InlayHint {
            position: value_range.end,
            label: InlayHintLabel::String(label),
            kind: None,
            text_edits: None,
            tooltip: Some(InlayHintTooltip::MarkupContent(MarkupContent {
                kind: MarkupKind::Markdown,
                value: localization_entry_markdown(
                    &entry.key,
                    &entry.value,
                    Some(ctx.localization),
                    ctx.color_map,
                    &|_| None,
                ),
            })),
            padding_left: Some(true),
            padding_right: None,
            data: None,
        });
    }

    if !ctx.missing || kind != LocKeyKind::Strict {
        return None;
    }
    // An empty loc index means the workspace scan has not populated English
    // localization yet — claiming every key is missing would be wrong.
    if ctx.localization.is_empty() || looks_like_literal_value(value) {
        return None;
    }

    Some(InlayHint {
        position: value_range.end,
        label: InlayHintLabel::String("missing loc".to_string()),
        kind: None,
        text_edits: None,
        tooltip: Some(InlayHintTooltip::String(format!(
            "No localization entry for {value}."
        ))),
        padding_left: Some(true),
        padding_right: None,
        data: None,
    })
}

// ── File-local `@name` constant value hints ─────────────────────────────────

struct ConstantDecl {
    value: String,
}

/// The value of every file-local `@name = <scalar>` constant, shown at each
/// use as an inlay hint (`= 10`).
///
/// `@name = value` binds a name for the whole file (the engine substitutes the
/// text while loading the file). Declarations may be indented inside blocks —
/// vanilla `common/technologies/*.txt` defines them inside `technologies = {}`
/// and uses them in nested `position` blocks — so the whole entry tree is
/// walked. Lookup is case-insensitive like every other script name; first
/// declaration wins. Attached uses (`resource@iron`), loc icons (`@icon!`),
/// comments and quoted strings are skipped.
pub(crate) fn constant_value_hints(script: &ast::Script, range: &Range) -> Vec<InlayHint> {
    let source: &str = &script.source;
    let offsets = LineOffsets::new(source);
    let mut decls: HashMap<String, ConstantDecl> = HashMap::new();
    let mut declaration_spans: HashSet<(usize, usize)> = HashSet::new();
    collect_constant_decls(
        &script.entries,
        source,
        &offsets,
        &mut decls,
        &mut declaration_spans,
    );
    if decls.is_empty() {
        return Vec::new();
    }

    let mapper = RangeMapper::new(source);
    let line_count = offsets.line_count();
    let start_line = range.start.line as usize;
    let end_line = (range.end.line as usize).min(line_count.saturating_sub(1));
    if start_line >= line_count || start_line > end_line {
        return Vec::new();
    }

    let mut hints = Vec::new();
    for line_no in start_line..=end_line {
        let line_start = offsets.line_start(line_no);
        let line_end = offsets.line_end(source, line_no);
        let Some(line) = source.get(line_start..line_end) else {
            continue;
        };
        let bytes = line.as_bytes();
        let mut i = 0;
        let mut quoted = false;
        while i < bytes.len() {
            let b = bytes[i];
            if quoted {
                match b {
                    b'\\' => i += 2,
                    b'"' => {
                        quoted = false;
                        i += 1;
                    }
                    _ => i += 1,
                }
                continue;
            }
            match b {
                b'#' => break,
                b'"' => {
                    quoted = true;
                    i += 1;
                }
                b'@' => {
                    let attached = line[..i]
                        .chars()
                        .next_back()
                        .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.');
                    let mut j = i + 1;
                    while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_')
                    {
                        j += 1;
                    }
                    if !attached && j > i + 1 {
                        let name = &line[i + 1..j];
                        if let Some(decl) = decls.get(&name.to_ascii_lowercase()) {
                            let abs_start = line_start + i;
                            let abs_end = line_start + j;
                            let is_declaration = declaration_spans.contains(&(abs_start, abs_end));
                            let is_loc_icon = bytes.get(j) == Some(&b'!');
                            if !is_declaration && !is_loc_icon {
                                let pos = mapper
                                    .range(&offsets.to_ast_range((abs_end, abs_end)))
                                    .start;
                                if range_contains(range, &pos) {
                                    let shown =
                                        truncate_chars(&decl.value, CONSTANT_VALUE_MAX_CHARS);
                                    hints.push(InlayHint {
                                        position: pos,
                                        label: InlayHintLabel::String(format!("= {shown}")),
                                        kind: None,
                                        text_edits: None,
                                        tooltip: Some(InlayHintTooltip::String(format!(
                                            "File-local constant @{name} = {}\nThis name only works in this file.",
                                            decl.value
                                        ))),
                                        padding_left: Some(true),
                                        padding_right: None,
                                        data: None,
                                    });
                                }
                            }
                        }
                        i = j;
                        continue;
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }
    hints
}

fn collect_constant_decls(
    entries: &[ast::Entry],
    source: &str,
    offsets: &LineOffsets,
    out: &mut HashMap<String, ConstantDecl>,
    declaration_spans: &mut HashSet<(usize, usize)>,
) {
    for entry in entries {
        match entry {
            ast::Entry::Assignment(ass) => {
                if let Some(name) = ass.key_text(source).strip_prefix('@') {
                    if !name.is_empty()
                        && !matches!(
                            ass.value.value,
                            ast::Value::Block(_) | ast::Value::TaggedBlock(..)
                        )
                    {
                        // Every scalar declaration is skipped as a use,
                        // including a duplicate that loses first-wins.
                        declaration_spans.insert((ass.key.start, ass.key.end));
                        let span = offsets.ast_to_span(&ass.value.range);
                        let value = source
                            .get(span.0..span.1)
                            .map(str::trim)
                            .unwrap_or_default();
                        if !value.is_empty() {
                            out.entry(name.to_ascii_lowercase())
                                .or_insert_with(|| ConstantDecl {
                                    value: value.to_string(),
                                });
                        }
                    }
                }
                match &ass.value.value {
                    ast::Value::Block(inner) | ast::Value::TaggedBlock(_, inner, _) => {
                        collect_constant_decls(inner, source, offsets, out, declaration_spans);
                    }
                    _ => {}
                }
            }
            ast::Entry::Value(val) => match &val.value {
                ast::Value::Block(inner) | ast::Value::TaggedBlock(_, inner, _) => {
                    collect_constant_decls(inner, source, offsets, out, declaration_spans);
                }
                _ => {}
            },
            ast::Entry::Comment(..) => {}
        }
    }
}

// ── Translation reference overlay ───────────────────────────────────────────

/// In a non-English localization file, show the English text beside each entry
/// whose key exists in the scanned English localization index.
///
/// The scanner indexes English files only, so this is the translator's
/// reference overlay. Entries are grouped under their nearest `l_<language>:`
/// header; English sections and keyless lines get nothing. The hint sits right
/// after the entry's closing quote and carries the full English text and its
/// source location in the tooltip.
pub(crate) fn translation_reference_hints(
    text: &str,
    localization: &DashMap<InternedStr, LayeredValue<LocEntry>>,
    color_map: Option<&DashMap<InternedStr, String>>,
    range: &Range,
) -> Vec<InlayHint> {
    if localization.is_empty() {
        return Vec::new();
    }
    let (clean, shift) = strip_bom(text);
    let offsets = LineOffsets::new(text);
    let mapper = RangeMapper::new(text);
    let mut hints = Vec::new();
    let mut current_language: Option<String> = None;

    for (line_no, line) in clean.lines().enumerate() {
        if let Some(header) = loc_language_header(line) {
            current_language = Some(header.to_ascii_lowercase());
            continue;
        }
        // Headers are scanned across the whole file so a viewport that starts
        // inside a language body still knows which language it is in; entry
        // parsing and index lookups stay bounded to the visible lines.
        if (line_no as u32) < range.start.line || (line_no as u32) > range.end.line {
            continue;
        }
        let Some(language) = current_language.as_deref() else {
            continue;
        };
        if language == "l_english" {
            continue;
        }
        let base = offsets.line_start(line_no) + if line_no == 0 { shift } else { 0 };
        let Some(entry) = loc_entry_on_line(line, base) else {
            continue;
        };
        let Some(key) = text.get(entry.key.0..entry.key.1) else {
            continue;
        };
        let Some(layered) = localization.get(key) else {
            continue;
        };
        let pos = mapper
            .range(&offsets.to_ast_range((entry.whole.1, entry.whole.1)))
            .start;
        if !range_contains(range, &pos) {
            continue;
        }
        let reference = layered.resolve();
        let Some(label) = plain_preview(
            &reference.value,
            Some(localization),
            TRANSLATION_PREVIEW_MAX_CHARS,
        ) else {
            continue;
        };
        hints.push(InlayHint {
            position: pos,
            label: InlayHintLabel::String(format!("⟵ English: {label}")),
            kind: None,
            text_edits: None,
            tooltip: Some(InlayHintTooltip::MarkupContent(MarkupContent {
                kind: MarkupKind::Markdown,
                value: localization_entry_markdown(
                    &reference.key,
                    &reference.value,
                    Some(localization),
                    color_map,
                    &|_| None,
                ),
            })),
            padding_left: Some(true),
            padding_right: None,
            data: None,
        });
    }
    hints
}

// ── Shared helpers ──────────────────────────────────────────────────────────

/// Sort hints by position so providers combine into one stable order.
pub(crate) fn sort_hints(hints: &mut [InlayHint]) {
    hints.sort_by_key(|hint| (hint.position.line, hint.position.character));
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars).collect();
    out.push('…');
    out
}

fn range_contains(range: &Range, pos: &Position) -> bool {
    if pos.line < range.start.line || pos.line > range.end.line {
        return false;
    }
    if pos.line == range.start.line && pos.character < range.start.character {
        return false;
    }
    if pos.line == range.end.line && pos.character > range.end.character {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parser::parse_script;
    use std::sync::Arc;
    use tower_lsp_server::ls_types::{InlayHintLabel, Position};

    fn full_range() -> Range {
        Range {
            start: Position::new(0, 0),
            end: Position::new(u32::MAX, 0),
        }
    }

    fn hint_labels(hints: &[InlayHint]) -> Vec<&str> {
        hints
            .iter()
            .map(|h| match &h.label {
                InlayHintLabel::String(s) => s.as_str(),
                other => panic!("expected string label, got {other:?}"),
            })
            .collect()
    }

    fn loc_entry(key: &str, value: &str, path: &str, line: u32) -> LocEntry {
        LocEntry {
            key: Arc::from(key),
            value: value.to_string(),
            range: ast::Range {
                start_line: line,
                start_col: 0,
                end_line: line,
                end_col: key.chars().count() as u32,
            },
            path: Arc::from(path),
            value_start_col: 0,
            version: None,
            version_range: None,
        }
    }

    fn insert_loc(
        map: &DashMap<InternedStr, LayeredValue<LocEntry>>,
        key: &str,
        value: &str,
        path: &str,
        line: u32,
    ) {
        map.insert(
            Arc::from(key),
            LayeredValue::new(loc_entry(key, value, path, line)),
        );
    }

    fn loc_map(key: &str, value: &str) -> DashMap<InternedStr, LayeredValue<LocEntry>> {
        let map = DashMap::new();
        insert_loc(
            &map,
            key,
            value,
            "/ws/localisation/english/test_l_english.yml",
            1,
        );
        map
    }

    /// Column of the end of `needle` on 0-based `line` in `content`, in UTF-16
    /// units, computed from the fixture so a test edit cannot leave a stale
    /// hardcoded column.
    fn end_col(content: &str, line: usize, needle: &str) -> u32 {
        let line_text = content.lines().nth(line).expect("line exists");
        let byte_end = line_text.find(needle).expect("needle on line") + needle.len();
        line_text[..byte_end].encode_utf16().count() as u32
    }

    // ── Idea picture prefix ────────────────────────────────────────────────

    fn hints_for(content: &str) -> Vec<InlayHint> {
        let (script, _) = parse_script(content);
        idea_picture_prefix_hints(&script, &full_range())
    }

    #[test]
    fn test_bare_picture_gets_prefix_hint() {
        let content = "\
ideas = {
    country = {
        TWN_dream_stans_idea = {
            picture = TWN_dream_stans
            modifier = {
                political_power_factor = -0.1
            }
        }
    }
}
";
        let hints = hints_for(content);
        assert_eq!(hints.len(), 1, "exactly one picture, one hint: {hints:#?}");
        assert_eq!(hints[0].position, Position::new(3, 22), "value start");
        match &hints[0].label {
            InlayHintLabel::String(s) => assert_eq!(s, "GFX_idea_"),
            other => panic!("expected string label, got {other:?}"),
        }
        assert_eq!(hints[0].padding_right, Some(false));
    }

    #[test]
    fn test_prefixed_picture_gets_no_hint() {
        // Both forms vanilla ships: the prefix is already there, so there is
        // nothing implicit to show.
        let content = "\
ideas = {
    country = {
        A = {
            picture = GFX_idea_DEN_resistance
        }
    }
}
";
        assert!(hints_for(content).is_empty());
    }

    #[test]
    fn test_hidden_ideas_shape_gets_hint() {
        let content = "\
ideas = {
    hidden_ideas = {
        TAG_hidden = {
            picture = TAG_pic
        }
    }
}
";
        let hints = hints_for(content);
        assert_eq!(hints.len(), 1, "hidden_ideas is an idea body: {hints:#?}");
    }

    #[test]
    fn test_nested_picture_in_effect_is_not_an_idea_picture() {
        // `create_country_leader` has its own `picture` (a portrait file path).
        // It sits deeper than an idea body, so it must not be prefixed.
        let content = "\
ideas = {
    country = {
        TAG_idea = {
            on_add = {
                create_country_leader = {
                    name = \"Test\"
                    picture = \"gfx/leaders/test.dds\"
                }
            }
        }
    }
}
";
        assert!(hints_for(content).is_empty(), "not an idea picture");
    }

    #[test]
    fn test_picture_outside_ideas_gets_no_hint() {
        let content = "\
country_event = {
    picture = some_event_picture
}
";
        assert!(hints_for(content).is_empty());
    }

    #[test]
    fn test_structure_key_block_is_not_an_idea_body() {
        // `slot_ledgers` is an idea structure key: a `picture` directly inside
        // it is not an idea definition, even at the right depth.
        let content = "\
ideas = {
    slot_ledgers = {
        ledger = {
            picture = something
        }
    }
}
";
        // `ledger` is also a structure key, so the innermost key check rejects it.
        assert!(hints_for(content).is_empty());
    }

    #[test]
    fn test_dynamic_picture_gets_no_hint() {
        // A name assembled at runtime has no static prefix decision to show.
        let content = "\
ideas = {
    country = {
        A = {
            picture = GFX_[GetPictureName]
        }
    }
}
";
        assert!(hints_for(content).is_empty());
    }

    #[test]
    fn test_hint_filtered_by_requested_range() {
        let content = "\
ideas = {
    country = {
        A = {
            picture = first_pic
        }
        B = {
            picture = second_pic
        }
    }
}
";
        let (script, _) = parse_script(content);
        // Only the second idea body (line 6) is in view.
        let visible = Range {
            start: Position::new(6, 0),
            end: Position::new(8, 0),
        };
        let hints = idea_picture_prefix_hints(&script, &visible);
        assert_eq!(hints.len(), 1, "one hint inside the visible range");
        assert_eq!(hints[0].position.line, 6);
    }

    // ── Localization preview / missing loc ─────────────────────────────────

    fn loc_hints(
        content: &str,
        map: &DashMap<InternedStr, LayeredValue<LocEntry>>,
        previews: bool,
        missing: bool,
    ) -> Vec<InlayHint> {
        let (script, _) = parse_script(content);
        localization_hints(&script, map, None, &full_range(), previews, missing, false)
    }

    #[test]
    fn test_loc_preview_shown_after_loc_key_values() {
        let content = "\
country_event = {
    id = test.1
    title = TEST_TITLE
    option = {
        name = TEST_OPTION
        custom_tooltip = TEST_TIP
    }
}
";
        let map = DashMap::new();
        insert_loc(&map, "TEST_TITLE", "A §YTitle§! here", "loc.yml", 1);
        insert_loc(&map, "TEST_OPTION", "Option text", "loc.yml", 4);
        insert_loc(&map, "TEST_TIP", "Tooltip\\ntext", "loc.yml", 6);
        let hints = loc_hints(content, &map, true, false);
        assert_eq!(
            hint_labels(&hints),
            vec!["A Title here", "Option text", "Tooltip text"],
            "only loc-bearing keys preview"
        );
        assert_eq!(
            hints[0].position,
            Position::new(2, end_col(content, 2, "TEST_TITLE"))
        );
        let text = match &hints[0].tooltip {
            Some(InlayHintTooltip::MarkupContent(m)) => {
                assert!(matches!(m.kind, MarkupKind::Markdown));
                m.value.as_str()
            }
            other => panic!("expected markdown tooltip, got {other:?}"),
        };
        assert!(
            text.starts_with("### 🌐 Localization: TEST_TITLE"),
            "same heading as the hover section: {text}"
        );
        assert!(
            text.contains("**Raw:** `A §YTitle§! here`"),
            "raw value preserved: {text}"
        );
        assert!(
            text.contains("**Preview:**") && text.contains("data:image/svg+xml;base64,"),
            "rendered preview image present: {text}"
        );
        assert_eq!(
            text,
            crate::utils::loc_preview::localization_entry_markdown(
                "TEST_TITLE",
                "A §YTitle§! here",
                Some(&map),
                None,
                &|_| None,
            ),
            "the inlay tooltip must be the hover localization display verbatim"
        );
    }

    #[test]
    fn test_loc_preview_skips_non_loc_keys_dynamic_and_quoted_values() {
        let content = "\
country = {
    tag = TEST_TITLE
    add_ideas = TEST_TITLE
    title = [Root.GetTitle]
    desc = \"TEST_TITLE\"
}
";
        let map = loc_map("TEST_TITLE", "Title text");
        let hints = loc_hints(content, &map, true, true);
        assert!(hints.is_empty(), "unexpected hints: {hints:#?}");
    }

    #[test]
    fn test_missing_loc_only_for_strict_keys_with_loaded_index() {
        let content = "\
country_event = {
    title = MISSING_TITLE
    desc = MISSING_DESC
    option = {
        name = MISSING_OPTION
    }
}
";
        let map = loc_map("OTHER_KEY", "Other");
        let hints = loc_hints(content, &map, true, true);
        assert_eq!(hint_labels(&hints), vec!["missing loc", "missing loc"]);
        assert_eq!(hints[0].position.line, 1);
        assert_eq!(hints[1].position.line, 2);

        // Broad `name` gets no missing label.
        assert!(hints.iter().all(|h| h.position.line != 4));

        // An empty loc index (scan not finished) suppresses the label entirely.
        let empty = DashMap::new();
        assert!(loc_hints(content, &empty, true, true).is_empty());
        // Turning the missing provider off leaves nothing either.
        assert!(loc_hints(content, &map, true, false).is_empty());
    }

    #[test]
    fn test_missing_loc_skips_literal_looking_values() {
        let content = "\
country_event = {
    title = SomeTitle
    desc = 12345
}
";
        let map = loc_map("OTHER_KEY", "Other");
        let hints = loc_hints(content, &map, true, true);
        assert!(
            hints.is_empty(),
            "literal-looking values are not keys: {hints:#?}"
        );
    }

    #[test]
    fn test_loc_preview_respects_requested_range() {
        let content = "\
country_event = {
    title = FIRST
    title = SECOND
}
";
        let map = DashMap::new();
        insert_loc(&map, "FIRST", "First", "loc.yml", 1);
        insert_loc(&map, "SECOND", "Second", "loc.yml", 2);
        let (script, _) = parse_script(content);
        let visible = Range {
            start: Position::new(2, 0),
            end: Position::new(3, 0),
        };
        let hints = localization_hints(&script, &map, None, &visible, true, false, false);
        assert_eq!(hint_labels(&hints), vec!["Second"]);
    }

    #[test]
    fn test_loc_preview_emits_utf16_columns_after_non_ascii_value() {
        let content = "    title = КЛЮЧ\n";
        let map = loc_map("КЛЮЧ", "Имя");
        let hints = loc_hints(content, &map, true, false);
        assert_eq!(hints.len(), 1);
        assert_eq!(
            hints[0].position,
            Position::new(0, 16),
            "4 spaces + 'title' + ' = ' + 4 Cyrillic chars = 16 UTF-16 units"
        );
    }

    #[test]
    fn test_loc_preview_truncates_long_text_by_chars() {
        let long: String = "ж".repeat(70);
        let map = loc_map("KEY", &long);
        let hints = loc_hints("title = KEY\n", &map, true, false);
        let label = hint_labels(&hints)[0];
        assert_eq!(label.chars().count(), LOC_PREVIEW_MAX_CHARS + 1);
        assert!(label.ends_with('…'));
    }

    #[test]
    fn test_scripted_localisation_name_is_skipped() {
        let content = "\
defined_text = {
    name = IDENTIFIER
    localization_key = KEY
}
";
        let map = DashMap::new();
        insert_loc(&map, "IDENTIFIER", "Not this", "loc.yml", 1);
        insert_loc(&map, "KEY", "Localized", "loc.yml", 2);
        let (script, _) = parse_script(content);
        let hints = localization_hints(&script, &map, None, &full_range(), true, false, true);
        assert_eq!(hint_labels(&hints), vec!["Localized"]);
    }

    // ── File-local `@name` constants ────────────────────────────────────────

    fn constant_hints(content: &str) -> Vec<InlayHint> {
        let (script, _) = parse_script(content);
        constant_value_hints(&script, &full_range())
    }

    #[test]
    fn test_constant_value_hint_at_use_not_declaration() {
        let content = "@SPE_BASE = 10\nbase = @SPE_BASE\n";
        let hints = constant_hints(content);
        assert_eq!(hint_labels(&hints), vec!["= 10"]);
        assert_eq!(
            hints[0].position,
            Position::new(1, end_col(content, 1, "@SPE_BASE"))
        );
    }

    #[test]
    fn test_constant_indented_definition_and_case_insensitive_use() {
        let content = "\
technologies = {
    @radio = -3
    radio_tech = {
        position = { x = @RADIO }
    }
}
";
        let hints = constant_hints(content);
        assert_eq!(hint_labels(&hints), vec!["= -3"]);
        assert_eq!(hints[0].position.line, 3);
    }

    #[test]
    fn test_constant_skips_attached_suffix_loc_icon_comment_and_quotes() {
        let content = "\
@iron = 5
@icon = 1
a = resource@iron
b = @icon!
c = \"@iron\"
# @iron
d = @iron
";
        let hints = constant_hints(content);
        assert_eq!(hint_labels(&hints), vec!["= 5"]);
        assert_eq!(hints[0].position.line, 6);
        assert_eq!(
            hints[0].position,
            Position::new(6, end_col(content, 6, "@iron"))
        );
    }

    #[test]
    fn test_constant_block_value_is_not_a_definition() {
        let content = "@not_a_var = { x = 1 }\nbase = @not_a_var\n";
        assert!(constant_hints(content).is_empty());
    }

    #[test]
    fn test_constant_first_declaration_wins() {
        let content = "@a = 1\n@a = 2\nx = @a\n";
        let hints = constant_hints(content);
        assert_eq!(hint_labels(&hints), vec!["= 1"]);
    }

    #[test]
    fn test_constant_hints_respect_requested_range() {
        let content = "@c = 7\nx = @c\ny = @c\n";
        let (script, _) = parse_script(content);
        let visible = Range {
            start: Position::new(2, 0),
            end: Position::new(2, 10),
        };
        let hints = constant_value_hints(&script, &visible);
        assert_eq!(hints.len(), 1);
        assert_eq!(hints[0].position.line, 2);
    }

    #[test]
    fn test_constant_long_value_is_truncated() {
        let value = "x".repeat(80);
        let content = format!("@long = {value}\nbase = @long\n");
        let hints = constant_hints(&content);
        let label = hint_labels(&hints)[0];
        assert_eq!(label.chars().count(), 2 + CONSTANT_VALUE_MAX_CHARS + 1);
        assert!(label.ends_with('…'));
    }

    // ── Translation reference overlay ───────────────────────────────────────

    #[test]
    fn test_translation_overlay_in_non_english_loc_file() {
        let content = "\u{feff}l_russian:\n KEY:0 \"Русский текст\"\n";
        let map = map_with_english();
        let hints = translation_reference_hints(content, &map, None, &full_range());
        assert_eq!(hint_labels(&hints), vec!["⟵ English: English text"]);
        let line = content.lines().nth(1).unwrap();
        let expected_col = line.encode_utf16().count() as u32;
        assert_eq!(hints[0].position, Position::new(1, expected_col));
    }

    fn map_with_english() -> DashMap<InternedStr, LayeredValue<LocEntry>> {
        let map = DashMap::new();
        insert_loc(
            &map,
            "KEY",
            "English text",
            "/ws/localisation/english/test_l_english.yml",
            2,
        );
        map
    }

    #[test]
    fn test_translation_overlay_skips_english_files_missing_keys_and_no_header() {
        let map = map_with_english();
        let english = "l_english:\n KEY:0 \"Same text\"\n";
        assert!(translation_reference_hints(english, &map, None, &full_range()).is_empty());
        let missing = "l_russian:\n OTHER:0 \"Другое\"\n";
        assert!(translation_reference_hints(missing, &map, None, &full_range()).is_empty());
        let headerless = " KEY:0 \"Без заголовка\"\n";
        assert!(translation_reference_hints(headerless, &map, None, &full_range()).is_empty());
        let empty_index = DashMap::new();
        let russian = "l_russian:\n KEY:0 \"Русский\"\n";
        assert!(translation_reference_hints(russian, &empty_index, None, &full_range()).is_empty());
    }

    #[test]
    fn test_translation_overlay_respects_range_and_language_sections() {
        let content = "\
l_english:
 KEY:0 \"English own text\"
l_russian:
 KEY:0 \"Русский\"
 KEY2:0 \"Ещё\"
";
        let map = DashMap::new();
        insert_loc(&map, "KEY", "English text", "loc.yml", 1);
        insert_loc(&map, "KEY2", "Second key", "loc.yml", 2);
        let visible = Range {
            start: Position::new(4, 0),
            end: Position::new(4, 100),
        };
        let hints = translation_reference_hints(content, &map, None, &visible);
        assert_eq!(hint_labels(&hints), vec!["⟵ English: Second key"]);
        assert_eq!(hints[0].position.line, 4);
    }

    #[test]
    fn test_sort_hints_orders_by_position() {
        let map = loc_map("KEY", "Value");
        let mut hints = loc_hints("title = KEY\n", &map, true, false);
        assert_eq!(hints.len(), 1);
        hints.push(InlayHint {
            position: Position::new(0, 0),
            label: InlayHintLabel::String("earlier".to_string()),
            kind: None,
            text_edits: None,
            tooltip: None,
            padding_left: None,
            padding_right: None,
            data: None,
        });
        sort_hints(&mut hints);
        assert_eq!(hint_labels(&hints), vec!["earlier", "Value"]);
    }
}
