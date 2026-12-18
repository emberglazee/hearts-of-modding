//! Signature help for documented HOI4 script blocks.
//!
//! HOI4 has no positional function calls. The construct that behaves like one
//! is a block whose key names a documented effect, trigger or definition:
//! `set_variable = { var = … value = … tooltip = … }`. While the cursor is
//! inside such a block the handler returns a single signature listing the
//! block's documented parameters from `hoi4_data.json` (mandatory first, then
//! optional, alphabetical inside each group), the schema description as
//! signature documentation, and the parameter on the cursor line as the active
//! parameter.
//!
//! Blocks with more than [`MAX_SIGNATURE_PARAMETERS`] documented parameters
//! (decision 46, equipment 87, ...) return no signature: a one-line popup at
//! that width is unreadable and the completion list is the right UI.
//!
//! The enclosing block chain and special-case resolution are shared with
//! completion through `hoi4_data::resolve_block_parameters`, so a block that
//! documents parameters for completion documents the same list here.
//!
//! Note: HOI4 scripted effects/triggers take no `$PARAM$` arguments (unlike
//! CK3/Vic3); the parameterised construct in HOI4 is `meta_effect`, whose
//! `[NAME]` placeholders are supplied inside each call block.

use crate::data::hoi4_data::{self, ParameterDef};
use crate::parser::ast;
use crate::utils::lsp_convert::to_byte_position;
use tower_lsp_server::ls_types::{
    Documentation, MarkupContent, MarkupKind, ParameterInformation, ParameterLabel, Position,
    SignatureHelp, SignatureInformation,
};

/// Blocks wider than this are skipped: the popup would wrap into a wall of
/// text. Effects/triggers top out at 15 parameters; only the giant definition
/// schemas (decision 46, equipment 87, equipment_bonus_group 42, leader_trait
/// 34) cross the line.
const MAX_SIGNATURE_PARAMETERS: usize = 24;

/// Signature help at `position` inside a script document.
pub(crate) fn signature_help(
    script: &ast::Script,
    position: Position,
    file_cats: &[&str],
) -> Option<SignatureHelp> {
    let text: &str = &script.source;
    let chain = crate::scope::scope_context::find_enclosing_block_key_chain(script, position);
    if chain.is_empty() {
        return None;
    }
    let query = hoi4_data::BlockSchemaQuery::new(&chain, file_cats);
    let resolved = query.resolve()?;
    if resolved.parameters.is_empty() || resolved.parameters.len() > MAX_SIGNATURE_PARAMETERS {
        return None;
    }

    // Mandatory parameters first, then optional; alphabetical within each
    // group. HashMap order is not stable, so the ordering must be explicit —
    // activeParameter indexes into this list.
    let mut names: Vec<&String> = resolved.parameters.keys().collect();
    names.sort_by(|a, b| {
        let a_def = &resolved.parameters[*a];
        let b_def = &resolved.parameters[*b];
        (a_def.optional, a.as_str()).cmp(&(b_def.optional, b.as_str()))
    });

    let mut label = format!("{} = {{", resolved.anchor);
    for name in &names {
        label.push(' ');
        label.push_str(name);
        label.push_str(" = …");
    }
    label.push_str(" }");

    let parameters: Vec<ParameterInformation> = names
        .iter()
        .map(|name| ParameterInformation {
            label: ParameterLabel::Simple(format!("{} = …", name)),
            documentation: parameter_documentation(&resolved.parameters[*name]),
        })
        .collect();

    let active_parameter = active_parameter_index(text, position, &names);

    Some(SignatureHelp {
        signatures: vec![SignatureInformation {
            label,
            documentation: signature_documentation(resolved.description),
            parameters: Some(parameters),
            active_parameter: None,
        }],
        active_signature: Some(0),
        active_parameter,
    })
}

fn signature_documentation(description: &str) -> Option<Documentation> {
    let trimmed = description.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(Documentation::MarkupContent(MarkupContent {
        kind: MarkupKind::Markdown,
        value: trimmed.to_string(),
    }))
}

fn parameter_documentation(pdef: &ParameterDef) -> Option<Documentation> {
    let mut parts: Vec<String> = Vec::new();
    let description = pdef.description.trim();
    if !description.is_empty() {
        parts.push(description.to_string());
    }
    let mut meta: Vec<String> = Vec::new();
    if !pdef.param_type.is_empty() {
        meta.push(format!("type: `{}`", pdef.param_type));
    }
    if !pdef.value_type.is_empty() && pdef.value_type != pdef.param_type {
        meta.push(format!("{} reference", pdef.value_type));
    }
    if pdef.optional {
        meta.push("optional".to_string());
    }
    if pdef.repeated {
        meta.push("repeatable".to_string());
    }
    if !meta.is_empty() {
        parts.push(format!("*{}*", meta.join(" · ")));
    }
    if parts.is_empty() {
        return None;
    }
    Some(Documentation::MarkupContent(MarkupContent {
        kind: MarkupKind::Markdown,
        value: parts.join("\n\n"),
    }))
}

/// Index of the parameter named by the assignment key on the cursor's line,
/// if that key matches a documented parameter. Uses the line prefix before
/// the cursor so both `days = 10` (cursor anywhere after `=`) and `days =`
/// resolve to `days`; a comment after the code is ignored.
fn active_parameter_index(text: &str, position: Position, names: &[&String]) -> Option<u32> {
    let byte_pos = to_byte_position(text, position);
    let line = text.lines().nth(byte_pos.line as usize)?;
    let byte_col = (byte_pos.character as usize).min(line.len());
    let prefix = line.get(..byte_col)?;
    let code = code_before_comment(prefix);
    let key = assignment_key_before_cursor(code)?;
    names
        .iter()
        .position(|name| name.eq_ignore_ascii_case(&key))
        .map(|index| index as u32)
}

/// Slice of `prefix` before a `#` comment opener outside a double-quoted
/// string.
fn code_before_comment(prefix: &str) -> &str {
    let mut in_quote = false;
    let mut escaped = false;
    for (i, &b) in prefix.as_bytes().iter().enumerate() {
        if in_quote {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_quote = false;
            }
        } else if b == b'"' {
            in_quote = true;
        } else if b == b'#' {
            return &prefix[..i];
        }
    }
    prefix
}

fn last_unquoted_equals(code: &str) -> Option<usize> {
    let mut in_quote = false;
    let mut escaped = false;
    let mut last = None;
    for (i, &b) in code.as_bytes().iter().enumerate() {
        if in_quote {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_quote = false;
            }
        } else if b == b'"' {
            in_quote = true;
        } else if b == b'=' {
            last = Some(i);
        }
    }
    last
}

/// Key of the assignment the cursor is on, using the line text before the
/// cursor. `days = 10|` and `days = |` answer `days`; `da|ys` answers `da`
/// while no `=` has been typed yet.
fn assignment_key_before_cursor(code: &str) -> Option<String> {
    let trimmed = code.trim_end();
    if let Some(eq) = last_unquoted_equals(trimmed) {
        let before = trimmed[..eq].trim_end();
        let before = before.trim_end_matches(['!', '<', '>', '=', '?']);
        if let Some(key) = trailing_word(before) {
            return Some(key);
        }
    }
    trailing_word(trimmed)
}

fn trailing_word(text: &str) -> Option<String> {
    let trimmed = text.trim_end();
    let mut start = trimmed.len();
    for (i, c) in trimmed.char_indices().rev() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '@' {
            start = i;
        } else {
            break;
        }
    }
    if start < trimmed.len() {
        Some(trimmed[start..].to_string())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parser::parse_script;

    fn pos(line: u32, character: u32) -> Position {
        Position { line, character }
    }

    fn sig(text: &str, position: Position, cats: &[&str]) -> Option<SignatureHelp> {
        let (script, _) = parse_script(text);
        signature_help(&script, position, cats)
    }

    fn param_labels(help: &SignatureHelp) -> Vec<String> {
        help.signatures[0]
            .parameters
            .as_ref()
            .unwrap()
            .iter()
            .map(|param| match &param.label {
                ParameterLabel::Simple(label) => label.clone(),
                ParameterLabel::LabelOffsets(_) => unreachable!("labels are strings"),
            })
            .collect()
    }

    #[test]
    fn effect_block_lists_documented_parameters() {
        let text =
            "add_to_variable = {\n    var = my_var\n    value = 10\n    tooltip = some_tt\n}\n";
        let help = sig(text, pos(2, 14), &[]).expect("signature help");
        assert_eq!(
            help.signatures[0].label,
            "add_to_variable = { value = … var = … tooltip = … }"
        );
        assert_eq!(
            param_labels(&help),
            vec!["value = …", "var = …", "tooltip = …"]
        );
        assert_eq!(help.active_signature, Some(0));
        assert_eq!(help.active_parameter, Some(0));
        let params = help.signatures[0].parameters.as_ref().unwrap();
        let tooltip_doc = match params[2].documentation.as_ref().unwrap() {
            Documentation::MarkupContent(content) => content.value.clone(),
            Documentation::String(value) => value.clone(),
        };
        assert!(tooltip_doc.contains("Localisation used by the operation"));
        assert!(tooltip_doc.contains("`localisation_key`"));
        assert!(tooltip_doc.contains("optional"));
        let sig_doc = match help.signatures[0].documentation.as_ref().unwrap() {
            Documentation::MarkupContent(content) => content.value.clone(),
            Documentation::String(value) => value.clone(),
        };
        assert!(sig_doc.contains("Increases a variable's value"));
    }

    #[test]
    fn active_parameter_follows_current_line_key() {
        let text =
            "add_to_variable = {\n    var = my_var\n    value = 10\n    tooltip = some_tt\n}\n";
        assert_eq!(
            sig(text, pos(1, 18), &[]).unwrap().active_parameter,
            Some(1)
        );
        assert_eq!(
            sig(text, pos(3, 23), &[]).unwrap().active_parameter,
            Some(2)
        );
        // Blank line inside the block: no key on the line -> no highlight.
        let text_blank = "add_to_variable = {\n\n}\n";
        assert_eq!(
            sig(text_blank, pos(1, 0), &[]).unwrap().active_parameter,
            None
        );
    }

    #[test]
    fn trigger_block_signature() {
        let text = "check_variable = {\n    var = x\n    value = \"caf\u{e9}\"\n}\n";
        let help = sig(text, pos(2, 18), &[]).expect("signature help");
        assert_eq!(
            help.signatures[0].label,
            "check_variable = { value = … var = … compare = … }"
        );
        assert_eq!(help.active_parameter, Some(0));
    }

    #[test]
    fn transparent_block_stops_outer_signature() {
        let text = "country_event = {\n    title = x\n    option = {\n        name = y\n    }\n}\n";
        assert!(sig(text, pos(3, 12), &["Events"]).is_none());
    }

    #[test]
    fn definition_dual_shape_uses_file_category() {
        let text = "country_event = {\n    title = x\n    option = { }\n}\n";
        let help = sig(text, pos(1, 10), &["Events"]).expect("definition signature");
        assert!(help.signatures[0].label.contains("option = …"));
        let labels = param_labels(&help);
        let title_index = labels
            .iter()
            .position(|label| label == "title = …")
            .expect("title parameter");
        assert_eq!(help.active_parameter, Some(title_index as u32));

        // Same block outside an events file resolves the invocation effect.
        let invocation = sig(text, pos(1, 10), &[]).expect("effect signature");
        assert!(invocation.signatures[0].label.contains("id = …"));
        assert!(!invocation.signatures[0].label.contains("title = …"));
    }

    #[test]
    fn oversized_definition_schemas_return_no_signature() {
        let text = "equipments = {\n    my_equipment = {\n        x = 1\n    }\n}\n";
        assert!(sig(text, pos(2, 8), &[]).is_none());
    }

    #[test]
    fn undocumented_block_returns_none() {
        let text = "not_a_documented_block = {\n    x = 1\n}\n";
        assert!(sig(text, pos(1, 4), &[]).is_none());
        let outside = "var = 1\n";
        assert!(sig(outside, pos(0, 2), &[]).is_none());
    }

    #[test]
    fn one_line_nested_block_resolves_innermost_effect() {
        let text = "country_event = {\n    immediate = {\n        set_variable = { var = x value = 1 tooltip = t }\n    }\n}\n";
        let help = sig(text, pos(2, 54), &["Events"]).expect("signature help");
        assert_eq!(
            help.signatures[0].label,
            "set_variable = { value = … var = … tooltip = … }"
        );
        assert_eq!(help.active_parameter, Some(2));
    }

    #[test]
    fn active_parameter_parsing_handles_quotes_and_comments() {
        assert_eq!(
            assignment_key_before_cursor(code_before_comment("    value = 10 # days = 2")),
            Some("value".to_string())
        );
        assert_eq!(
            assignment_key_before_cursor(code_before_comment("    value = \"a = b\"")),
            Some("value".to_string())
        );
        assert_eq!(
            assignment_key_before_cursor("    da"),
            Some("da".to_string())
        );
        assert_eq!(assignment_key_before_cursor("    "), None);
        assert_eq!(
            assignment_key_before_cursor("    value !="),
            Some("value".to_string())
        );
    }
}
