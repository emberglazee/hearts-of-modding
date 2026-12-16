use crate::data::interner::InternedStr;
use crate::parser::ast;
use crate::parser::parser;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// One phase definition from `common/operation_phases/*.txt`.
#[derive(Debug, Clone)]
pub struct OperationPhase {
    pub name: String,
    pub path: InternedStr,
    pub range: ast::Range,
}

pub fn scan_operation_phase_files<F>(
    files: &[PathBuf],
    filter: &F,
) -> HashMap<String, OperationPhase>
where
    F: Fn(&Path) -> bool,
{
    let mut map = HashMap::new();
    crate::utils::fs_util::parse_winning_files(files, filter, |path, content| {
        let (script, _) = parser::parse_script(&content);
        find_operation_phases_in_entries(
            &script.entries,
            &script.source,
            &path.to_string_lossy(),
            &mut map,
        );
    });
    map
}

/// Phase definitions are top-level `<phase id> = { ... }` assignments.
pub(crate) fn find_operation_phases_in_entries(
    entries: &[ast::Entry],
    source: &str,
    file_path: &str,
    map: &mut HashMap<String, OperationPhase>,
) {
    for entry in entries {
        let ast::Entry::Assignment(ass) = entry else {
            continue;
        };
        if !matches!(
            &ass.value.value,
            ast::Value::Block(_) | ast::Value::TaggedBlock(..)
        ) {
            continue;
        }
        let name = ass.key_text(source).to_string();
        map.insert(
            name.clone(),
            OperationPhase {
                name,
                path: std::sync::Arc::from(file_path),
                range: ass.key_range.clone(),
            },
        );
    }
}
