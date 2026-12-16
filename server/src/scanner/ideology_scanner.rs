use crate::data::interner::InternedStr;
use crate::parser::ast;
use crate::parser::parser;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Sub-ideology fields captured from `types = { <name> = { ... } }`.
#[derive(Debug, Clone, Default)]
pub struct SubIdeologyDetails {
    /// `color = { r g b }` override, when present and parseable.
    pub color: Option<[u8; 3]>,
    /// `can_be_randomly_selected` — `None` when absent or not yes/no.
    pub can_be_randomly_selected: Option<bool>,
}

/// One entry of an ideology's `rules = { ... }` block.
#[derive(Debug, Clone)]
pub struct IdeologyRuleEntry {
    pub name: String,
    /// Scalar value as written (`yes` / `no`); `None` for a block value.
    pub value: Option<String>,
}

/// One entry of an ideology's `modifiers` / `faction_modifiers` block.
#[derive(Debug, Clone)]
pub struct IdeologyModifierEntry {
    pub name: String,
    pub value: Option<String>,
    /// Children of a nested modifier container (`hidden_modifier = { ... }`).
    pub children: Vec<IdeologyModifierEntry>,
}

/// One key directly inside an ideology group body that is not one of the
/// structured blocks (`types`, `rules`, `modifiers`, `faction_modifiers`).
#[derive(Debug, Clone)]
pub struct IdeologyField {
    pub name: String,
    /// Scalar text (`yes`, `no`, `0.25`, ...); `None` for block-valued fields.
    pub value: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Ideology {
    pub name: String,
    pub sub_ideologies: Vec<String>,
    pub sub_ideology_ranges: HashMap<String, ast::Range>,
    pub sub_ideology_details: HashMap<String, SubIdeologyDetails>,
    pub rules: Vec<IdeologyRuleEntry>,
    pub modifiers: Vec<IdeologyModifierEntry>,
    pub faction_modifiers: Vec<IdeologyModifierEntry>,
    pub fields: Vec<IdeologyField>,
    pub path: InternedStr,
    pub range: ast::Range,
}

pub fn scan_ideology_files<F>(files: &[PathBuf], filter: &F) -> HashMap<String, Ideology>
where
    F: Fn(&Path) -> bool,
{
    let mut map = HashMap::new();
    crate::utils::fs_util::parse_winning_files(files, filter, |path, content| {
        let (script, _) = parser::parse_script(&content);
        find_ideologies_in_entries(
            &script.entries,
            &script.source,
            &path.to_string_lossy(),
            &mut map,
        );
    });
    map
}

pub(crate) fn find_ideologies_in_entries(
    entries: &[ast::Entry],
    source: &str,
    file_path: &str,
    map: &mut HashMap<String, Ideology>,
) {
    for entry in entries {
        match entry {
            ast::Entry::Assignment(ass) => {
                let key_lower = ass.key_text(source).to_ascii_lowercase();
                if key_lower == "ideologies" {
                    if let Some(ideology_entries) = block_entries(&ass.value.value) {
                        for ideology_entry in ideology_entries {
                            if let ast::Entry::Assignment(ideology_ass) = ideology_entry {
                                let ideology = extract_ideology(ideology_ass, source, file_path);
                                map.insert(ideology.name.clone(), ideology);
                            }
                        }
                    }
                } else if let Some(inner_entries) = block_entries(&ass.value.value) {
                    find_ideologies_in_entries(inner_entries, source, file_path, map);
                }
            }
            ast::Entry::Value(val) => match &val.value {
                ast::Value::Block(inner_entries) | ast::Value::TaggedBlock(_, inner_entries, _) => {
                    find_ideologies_in_entries(inner_entries, source, file_path, map);
                }
                _ => {}
            },
            _ => {}
        }
    }
}

fn block_entries(value: &ast::Value) -> Option<&[ast::Entry]> {
    match value {
        ast::Value::Block(entries) | ast::Value::TaggedBlock(_, entries, _) => Some(entries),
        _ => None,
    }
}

fn extract_ideology(ideology_ass: &ast::Assignment, source: &str, file_path: &str) -> Ideology {
    let mut sub_ideologies = Vec::new();
    let mut sub_ideology_ranges = HashMap::new();
    let mut sub_ideology_details = HashMap::new();
    let mut rules = Vec::new();
    let mut modifiers = Vec::new();
    let mut faction_modifiers = Vec::new();
    let mut fields = Vec::new();

    if let Some(ideology_details) = block_entries(&ideology_ass.value.value) {
        for detail in ideology_details {
            let ast::Entry::Assignment(detail_ass) = detail else {
                continue;
            };
            let detail_key = detail_ass.key_text(source);
            if detail_key.eq_ignore_ascii_case("types") {
                if let Some(type_entries) = block_entries(&detail_ass.value.value) {
                    for type_entry in type_entries {
                        if let ast::Entry::Assignment(type_ass) = type_entry {
                            let sub_name = type_ass.key_text(source).to_string();
                            let sub_details = match &type_ass.value.value {
                                ast::Value::Block(inner) | ast::Value::TaggedBlock(_, inner, _) => {
                                    extract_sub_ideology_details(inner, source)
                                }
                                _ => SubIdeologyDetails::default(),
                            };
                            sub_ideologies.push(sub_name.clone());
                            sub_ideology_ranges
                                .insert(sub_name.clone(), type_ass.key_range.clone());
                            sub_ideology_details.insert(sub_name, sub_details);
                        }
                    }
                }
            } else if detail_key.eq_ignore_ascii_case("rules") {
                if let Some(rule_entries) = block_entries(&detail_ass.value.value) {
                    rules = extract_rule_entries(rule_entries, source);
                }
            } else if detail_key.eq_ignore_ascii_case("modifiers") {
                if let Some(mod_entries) = block_entries(&detail_ass.value.value) {
                    modifiers = extract_modifier_entries(mod_entries, source);
                }
            } else if detail_key.eq_ignore_ascii_case("faction_modifiers") {
                if let Some(mod_entries) = block_entries(&detail_ass.value.value) {
                    faction_modifiers = extract_modifier_entries(mod_entries, source);
                }
            } else {
                fields.push(IdeologyField {
                    name: detail_key.to_string(),
                    value: scalar_value_text(&detail_ass.value.value, source),
                });
            }
        }
    }

    Ideology {
        name: ideology_ass.key_text(source).to_string(),
        sub_ideologies,
        sub_ideology_ranges,
        sub_ideology_details,
        rules,
        modifiers,
        faction_modifiers,
        fields,
        path: std::sync::Arc::from(file_path),
        range: ideology_ass.key_range.clone(),
    }
}

fn extract_sub_ideology_details(entries: &[ast::Entry], source: &str) -> SubIdeologyDetails {
    let mut details = SubIdeologyDetails::default();
    for entry in entries {
        let ast::Entry::Assignment(ass) = entry else {
            continue;
        };
        let key = ass.key_text(source);
        if key.eq_ignore_ascii_case("color") {
            details.color = extract_rgb(&ass.value.value, source);
        } else if key.eq_ignore_ascii_case("can_be_randomly_selected") {
            details.can_be_randomly_selected = bool_value(&ass.value.value, source);
        }
    }
    details
}

fn extract_rule_entries(entries: &[ast::Entry], source: &str) -> Vec<IdeologyRuleEntry> {
    entries
        .iter()
        .filter_map(|entry| {
            let ast::Entry::Assignment(ass) = entry else {
                return None;
            };
            Some(IdeologyRuleEntry {
                name: ass.key_text(source).to_string(),
                value: scalar_value_text(&ass.value.value, source),
            })
        })
        .collect()
}

fn extract_modifier_entries(entries: &[ast::Entry], source: &str) -> Vec<IdeologyModifierEntry> {
    entries
        .iter()
        .filter_map(|entry| {
            let ast::Entry::Assignment(ass) = entry else {
                return None;
            };
            let name = ass.key_text(source).to_string();
            let (value, children) = match &ass.value.value {
                ast::Value::Block(inner) | ast::Value::TaggedBlock(_, inner, _) => {
                    (None, extract_modifier_entries(inner, source))
                }
                other => (scalar_value_text(other, source), Vec::new()),
            };
            Some(IdeologyModifierEntry {
                name,
                value,
                children,
            })
        })
        .collect()
}

fn scalar_value_text(value: &ast::Value, source: &str) -> Option<String> {
    match value {
        ast::Value::Boolean(b) => Some(if *b { "yes" } else { "no" }.to_string()),
        ast::Value::Number(n) => Some(format_number(*n)),
        ast::Value::String(span) => Some(span.resolve(source).to_string()),
        ast::Value::QuotedString(s) => Some(s.clone()),
        ast::Value::Block(_) | ast::Value::TaggedBlock(_, _, _) => None,
    }
}

/// Shortest display form for a parsed number, integers without a trailing `.0`.
fn format_number(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

fn bool_value(value: &ast::Value, source: &str) -> Option<bool> {
    match value {
        ast::Value::Boolean(b) => Some(*b),
        ast::Value::String(span) => {
            let text = span.resolve(source);
            if text.eq_ignore_ascii_case("yes") {
                Some(true)
            } else if text.eq_ignore_ascii_case("no") {
                Some(false)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn extract_rgb(value: &ast::Value, source: &str) -> Option<[u8; 3]> {
    let ast::Value::Block(entries) = value else {
        return None;
    };
    let mut channels = [0u8; 3];
    let mut count = 0;
    for entry in entries {
        let number = match entry {
            ast::Entry::Value(nv) => match &nv.value {
                ast::Value::Number(n) => Some(*n),
                ast::Value::String(span) => span.resolve(source).parse::<f64>().ok(),
                _ => None,
            },
            _ => None,
        };
        if let Some(n) = number
            && count < 3
        {
            channels[count] = n.clamp(0.0, 255.0).round() as u8;
            count += 1;
        }
    }
    (count == 3).then_some(channels)
}
