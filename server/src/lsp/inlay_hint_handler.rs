//! Inlay hints: virtual text the editor draws without touching the document.
//!
//! First use is the idea `picture` field. `picture = <name>` inside an idea
//! resolves to the sprite `GFX_idea_<name>`, so a bare name carries a prefix
//! that exists nowhere in the file. The hint renders that prefix in front of
//! the value, which makes the resolution visible while remaining a hint: it is
//! not an edit, not a suggestion, and it never changes the checksum.
//!
//! The shape recognized here mirrors the engine's idea nesting — an idea
//! definition is a block inside `ideas = { <category> = { … } }` or directly
//! inside `hidden_ideas = { … }` — which is the same structural rule the
//! validation walker uses to promote a block to `Scope::Idea`. All 8,504
//! `picture` assignments in the vanilla + Hearts of Minecraft idea corpora sit
//! at that depth, and none sits at any other.

use crate::parser::ast;
use crate::rules::sprites::IDEA_PICTURE_PREFIX;
use crate::rules::visitor::is_idea_structure_key;
use crate::utils::lsp_convert::RangeMapper;
use tower_lsp_server::ls_types::{InlayHint, InlayHintLabel, InlayHintTooltip, Range};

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

fn range_contains(range: &Range, pos: &tower_lsp_server::ls_types::Position) -> bool {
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
    use tower_lsp_server::ls_types::{InlayHintLabel, Position};

    fn hints_for(content: &str) -> Vec<InlayHint> {
        let (script, _) = parse_script(content);
        let full = Range {
            start: Position::new(0, 0),
            end: Position::new(u32::MAX, 0),
        };
        idea_picture_prefix_hints(&script, &full)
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
}
