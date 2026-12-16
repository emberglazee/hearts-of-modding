use crate::data::interner::InternedStr;
use crate::parser::ast;
use crate::parser::parser;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// A phase id referenced by an operation's `phases = { ... }` block.
#[derive(Debug, Clone)]
pub struct OperationPhaseRef {
    pub name: String,
}

/// An operation-token name listed by `awarded_tokens` / `required_tokens`.
#[derive(Debug, Clone)]
pub struct OperationTokenRef {
    pub name: String,
}

/// A direct key of an operation body, with scalar text when the value is not
/// a block (hover/display use; validation reads the AST directly).
#[derive(Debug, Clone)]
pub struct OperationField {
    pub name: String,
    pub value: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Operation {
    pub name: String,
    pub fields: Vec<OperationField>,
    pub phases: Vec<OperationPhaseRef>,
    pub awarded_tokens: Vec<OperationTokenRef>,
    pub required_tokens: Vec<OperationTokenRef>,
    pub path: InternedStr,
    pub range: ast::Range,
}

pub fn scan_operation_files<F>(files: &[PathBuf], filter: &F) -> HashMap<String, Operation>
where
    F: Fn(&Path) -> bool,
{
    let mut map = HashMap::new();
    crate::utils::fs_util::parse_winning_files(files, filter, |path, content| {
        let (script, _) = parser::parse_script(&content);
        find_operations_in_entries(
            &script.entries,
            &script.source,
            &path.to_string_lossy(),
            &mut map,
        );
    });
    map
}

/// Extract operation definitions from `common/operations/*.txt` entries.
///
/// Operation definitions are top-level `<operation id> = { ... }` assignments
/// (there is no enclosing container block, unlike ideologies or ideas).
pub(crate) fn find_operations_in_entries(
    entries: &[ast::Entry],
    source: &str,
    file_path: &str,
    map: &mut HashMap<String, Operation>,
) {
    for entry in entries {
        let ast::Entry::Assignment(ass) = entry else {
            continue;
        };
        let Some(inner) = block_entries(&ass.value.value) else {
            continue;
        };

        let mut fields = Vec::new();
        let mut phases = Vec::new();
        let mut awarded_tokens = Vec::new();
        let mut required_tokens = Vec::new();

        for child in inner {
            let ast::Entry::Assignment(child_ass) = child else {
                continue;
            };
            let key = child_ass.key_text(source);
            fields.push(OperationField {
                name: key.to_string(),
                value: scalar_value_text(&child_ass.value.value, source),
            });
            if key.eq_ignore_ascii_case("phases") {
                collect_phase_refs(&child_ass.value.value, source, &mut phases);
            } else if key.eq_ignore_ascii_case("awarded_tokens") {
                collect_token_refs(&child_ass.value.value, source, &mut awarded_tokens);
            } else if key.eq_ignore_ascii_case("required_tokens") {
                collect_token_refs(&child_ass.value.value, source, &mut required_tokens);
            }
        }

        let operation = Operation {
            name: ass.key_text(source).to_string(),
            fields,
            phases,
            awarded_tokens,
            required_tokens,
            path: std::sync::Arc::from(file_path),
            range: ass.key_range.clone(),
        };
        map.insert(operation.name.clone(), operation);
    }
}

fn block_entries(value: &ast::Value) -> Option<&[ast::Entry]> {
    match value {
        ast::Value::Block(entries) | ast::Value::TaggedBlock(_, entries, _) => Some(entries),
        _ => None,
    }
}

fn collect_phase_refs(value: &ast::Value, source: &str, out: &mut Vec<OperationPhaseRef>) {
    let Some(entries) = block_entries(value) else {
        return;
    };
    for entry in entries {
        let ast::Entry::Assignment(ass) = entry else {
            continue;
        };
        if block_entries(&ass.value.value).is_some() {
            out.push(OperationPhaseRef {
                name: ass.key_text(source).to_string(),
            });
        }
    }
}

fn collect_token_refs(value: &ast::Value, source: &str, out: &mut Vec<OperationTokenRef>) {
    let Some(entries) = block_entries(value) else {
        return;
    };
    for entry in entries {
        match entry {
            ast::Entry::Value(node) => {
                if let Some(name) = node.value.as_str(source) {
                    out.push(OperationTokenRef {
                        name: name.to_string(),
                    });
                }
            }
            ast::Entry::Assignment(ass) => {
                // Tolerate `token_army = yes` as well as the bare-list form.
                out.push(OperationTokenRef {
                    name: ass.key_text(source).to_string(),
                });
            }
            ast::Entry::Comment(..) => {}
        }
    }
}

fn scalar_value_text(value: &ast::Value, source: &str) -> Option<String> {
    match value {
        ast::Value::Boolean(b) => Some(if *b { "yes" } else { "no" }.to_string()),
        ast::Value::Number(n) => Some(format_number(*n)),
        ast::Value::String(span) => Some(span.resolve(source).to_string()),
        ast::Value::QuotedString(s) => Some(s.clone()),
        ast::Value::Block(_) | ast::Value::TaggedBlock(..) => None,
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
