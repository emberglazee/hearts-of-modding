use crate::Backend;
use crate::parser::loc_parser;
use crate::utils::line_index::LineIndex;
use crate::utils::lsp_convert::RangeMapper;
use std::collections::HashMap;
use tower_lsp_server::jsonrpc::Result;
use tower_lsp_server::ls_types::*;

impl Backend {
    pub(crate) async fn handle_code_action(
        &self,
        params: CodeActionParams,
    ) -> Result<Option<CodeActionResponse>> {
        let mut actions = Vec::new();
        let mut has_casing_diagnostic = false;
        let mut has_trailing_whitespace_diagnostic = false;
        let mut has_mixed_indentation_diagnostic = false;
        let mut has_assignment_space_diagnostic = false;
        let mut has_brace_space_diagnostic = false;
        let mut has_unnecessary_version_diagnostic = false;
        let mut has_unescaped_quote_diagnostic = false;
        let mut has_incorrect_modifier_diagnostic = false;

        let mut has_eof_newline_diagnostic = false;
        let mut has_path_separator_diagnostic = false;
        let mut has_unit_type_casing_diagnostic = false;
        let mut explain_codes: std::collections::HashSet<String> = std::collections::HashSet::new();

        for diagnostic in &params.context.diagnostics {
            if let Some(NumberOrString::String(code)) = &diagnostic.code {
                if explain_codes.insert(code.clone()) {
                    actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                        title: format!("Explain {}", code),
                        command: Some(Command {
                            title: format!("Explain {}", code),
                            command: "hearts-of-modding.explainDiagnostic".to_string(),
                            arguments: Some(vec![serde_json::json!(code)]),
                        }),
                        diagnostics: Some(vec![diagnostic.clone()]),
                        ..Default::default()
                    }));
                }
            }
            if matches!(
                diagnostic.code.as_ref(),
                Some(NumberOrString::String(code))
                    if code == crate::validation::advanced_validation::MISSING_LOCALIZATION
            ) {
                if let Some(key) = diagnostic
                    .data
                    .as_ref()
                    .and_then(|d| d.get("key"))
                    .and_then(|v| v.as_str())
                {
                    if let Some(action) = self.missing_loc_quickfix(&params.text_document.uri, key)
                    {
                        actions.push(CodeActionOrCommand::CodeAction(action));
                    }
                }
            }
            if let Some(target_casing) = diagnostic.data.as_ref().and_then(|v| v.as_str()) {
                let is_casing_fix = match &diagnostic.code {
                    Some(NumberOrString::String(s)) => s == "casing",
                    _ => {
                        diagnostic.message.contains("Standard Paradox Script")
                            || diagnostic.message.contains("Standard casing")
                    }
                };

                if is_casing_fix {
                    has_casing_diagnostic = true;
                    let mut changes = HashMap::new();
                    changes.insert(
                        params.text_document.uri.clone(),
                        vec![TextEdit {
                            range: diagnostic.range,
                            new_text: target_casing.to_string(),
                        }],
                    );

                    actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                        title: format!("Change to standard casing: '{}'", target_casing),
                        kind: Some(CodeActionKind::QUICKFIX),
                        edit: Some(WorkspaceEdit {
                            changes: Some(changes),
                            ..Default::default()
                        }),
                        diagnostics: Some(vec![diagnostic.clone()]),
                        is_preferred: Some(true),
                        ..Default::default()
                    }));
                } else if let Some(NumberOrString::String(code)) = &diagnostic.code {
                    if code == crate::diagnostic_codes::styling::PATH_SEPARATOR {
                        has_path_separator_diagnostic = true;
                        let mut changes = HashMap::new();
                        changes.insert(
                            params.text_document.uri.clone(),
                            vec![TextEdit {
                                range: diagnostic.range,
                                new_text: format!("\"{}\"", target_casing),
                            }],
                        );

                        actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                            title: format!("Use single forward slashes: '{}'", target_casing),
                            kind: Some(CodeActionKind::QUICKFIX),
                            edit: Some(WorkspaceEdit {
                                changes: Some(changes),
                                ..Default::default()
                            }),
                            diagnostics: Some(vec![diagnostic.clone()]),
                            is_preferred: Some(true),
                            ..Default::default()
                        }));
                    } else if code == "HOM3007" {
                        has_unit_type_casing_diagnostic = true;
                        let mut changes = HashMap::new();
                        changes.insert(
                            params.text_document.uri.clone(),
                            vec![TextEdit {
                                range: diagnostic.range,
                                new_text: target_casing.to_string(),
                            }],
                        );

                        actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                            title: format!("Change to canonical casing: '{}'", target_casing),
                            kind: Some(CodeActionKind::QUICKFIX),
                            edit: Some(WorkspaceEdit {
                                changes: Some(changes),
                                ..Default::default()
                            }),
                            diagnostics: Some(vec![diagnostic.clone()]),
                            is_preferred: Some(true),
                            ..Default::default()
                        }));
                    } else if code == "HOM4004" {
                        // Idea reference differs in case from its definition —
                        // change it to the canonical casing stored in `data`.
                        let mut changes = HashMap::new();
                        changes.insert(
                            params.text_document.uri.clone(),
                            vec![TextEdit {
                                range: diagnostic.range,
                                new_text: target_casing.to_string(),
                            }],
                        );

                        actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                            title: format!("Change idea reference casing to: '{}'", target_casing),
                            kind: Some(CodeActionKind::QUICKFIX),
                            edit: Some(WorkspaceEdit {
                                changes: Some(changes),
                                ..Default::default()
                            }),
                            diagnostics: Some(vec![diagnostic.clone()]),
                            is_preferred: Some(true),
                            ..Default::default()
                        }));
                    } else if code
                        == crate::validation::advanced_validation::STATE_DEFINITION_CASE_MISMATCH
                    {
                        // State definition name (resource, state category,
                        // building) differs in case from its definition. The
                        // engine accepts both, so just normalize to the
                        // canonical casing stored in `data`.
                        let mut changes = HashMap::new();
                        changes.insert(
                            params.text_document.uri.clone(),
                            vec![TextEdit {
                                range: diagnostic.range,
                                new_text: target_casing.to_string(),
                            }],
                        );

                        actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                            title: format!("Change to canonical casing: '{}'", target_casing),
                            kind: Some(CodeActionKind::QUICKFIX),
                            edit: Some(WorkspaceEdit {
                                changes: Some(changes),
                                ..Default::default()
                            }),
                            diagnostics: Some(vec![diagnostic.clone()]),
                            is_preferred: Some(true),
                            ..Default::default()
                        }));
                    } else if code == "HOM3023" {
                        // Sub-ideology in an ideology-group-only slot —
                        // replace it with the parent group stored in `data`.
                        // (Unknown-token HOM3023s carry no `data` and offer no fix.)
                        let mut changes = HashMap::new();
                        changes.insert(
                            params.text_document.uri.clone(),
                            vec![TextEdit {
                                range: diagnostic.range,
                                new_text: target_casing.to_string(),
                            }],
                        );

                        actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                            title: format!("Change to ideology group: '{}'", target_casing),
                            kind: Some(CodeActionKind::QUICKFIX),
                            edit: Some(WorkspaceEdit {
                                changes: Some(changes),
                                ..Default::default()
                            }),
                            diagnostics: Some(vec![diagnostic.clone()]),
                            is_preferred: Some(true),
                            ..Default::default()
                        }));
                    }
                }
            } else {
                // Check other styling codes
                if let Some(NumberOrString::String(code)) = &diagnostic.code {
                    if code == crate::diagnostic_codes::styling::TRAILING {
                        has_trailing_whitespace_diagnostic = true;
                        let mut changes = HashMap::new();
                        changes.insert(
                            params.text_document.uri.clone(),
                            vec![TextEdit {
                                range: diagnostic.range,
                                new_text: "".to_string(),
                            }],
                        );

                        actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                            title: "Remove trailing whitespace".to_string(),
                            kind: Some(CodeActionKind::QUICKFIX),
                            edit: Some(WorkspaceEdit {
                                changes: Some(changes),
                                ..Default::default()
                            }),
                            diagnostics: Some(vec![diagnostic.clone()]),
                            is_preferred: Some(true),
                            ..Default::default()
                        }));
                    } else if code == crate::diagnostic_codes::styling::EOF_NEWLINE {
                        has_eof_newline_diagnostic = true;
                        let mut changes = HashMap::new();
                        changes.insert(
                            params.text_document.uri.clone(),
                            vec![TextEdit {
                                range: diagnostic.range,
                                new_text: "\n".to_string(),
                            }],
                        );

                        actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                            title: "Add empty newline at end of file".to_string(),
                            kind: Some(CodeActionKind::QUICKFIX),
                            edit: Some(WorkspaceEdit {
                                changes: Some(changes),
                                ..Default::default()
                            }),
                            diagnostics: Some(vec![diagnostic.clone()]),
                            is_preferred: Some(true),
                            ..Default::default()
                        }));
                    } else if code == crate::diagnostic_codes::styling::ASSIGNMENT_SPACE {
                        has_assignment_space_diagnostic = true;
                        if let Some(content) =
                            self.documents.get(&params.text_document.uri.to_string())
                        {
                            let line_idx = diagnostic.range.start.line as usize;
                            if let Some(line) = content.lines().nth(line_idx) {
                                // `diagnostic.range` comes from the CLIENT, so its
                                // columns are UTF-16 code units. Slicing `line` with
                                // them directly panics on any multi-byte character
                                // ("byte index N is not a char boundary"), and the
                                // `end <= line.len()` guard does not help: line.len()
                                // is a BYTE length, which is >= the UTF-16 length, so
                                // it lets bad indices through. Convert first —
                                // utf16_to_byte always lands on a char boundary.
                                let index = crate::utils::line_index::LineIndex::new(line);
                                let start =
                                    index.utf16_to_byte(diagnostic.range.start.character as usize);
                                let end =
                                    index.utf16_to_byte(diagnostic.range.end.character as usize);
                                if start <= end && end <= line.len() {
                                    let op_str = &line[start..end];
                                    let mut changes = HashMap::new();
                                    changes.insert(
                                        params.text_document.uri.clone(),
                                        vec![TextEdit {
                                            range: diagnostic.range,
                                            new_text: format!(" {} ", op_str.trim()),
                                        }],
                                    );

                                    actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                                        title: "Surround with spaces".to_string(),
                                        kind: Some(CodeActionKind::QUICKFIX),
                                        edit: Some(WorkspaceEdit {
                                            changes: Some(changes),
                                            ..Default::default()
                                        }),
                                        diagnostics: Some(vec![diagnostic.clone()]),
                                        is_preferred: Some(true),
                                        ..Default::default()
                                    }));
                                }
                            }
                        }
                    } else if code == crate::diagnostic_codes::styling::BRACE_SPACE {
                        has_brace_space_diagnostic = true;
                        if let Some(content) =
                            self.documents.get(&params.text_document.uri.to_string())
                        {
                            let line_idx = diagnostic.range.start.line as usize;
                            if let Some(line) = content.lines().nth(line_idx) {
                                // Client-supplied UTF-16 columns — convert before
                                // slicing (see the assignment-space branch above).
                                let index = crate::utils::line_index::LineIndex::new(line);
                                let start =
                                    index.utf16_to_byte(diagnostic.range.start.character as usize);
                                let end =
                                    index.utf16_to_byte(diagnostic.range.end.character as usize);
                                if start < end && end <= line.len() {
                                    let full_str = &line[start..end];
                                    if let Some(brace_start_rel) = full_str.find('{') {
                                        // `rfind('}').unwrap_or(len - 1)` produced
                                        // `brace_end_rel == brace_start_rel` when the
                                        // slice held no closing brace (e.g. the range
                                        // ends at the `{`), making the slice below
                                        // `[start+1 .. start]` — a "begin > end"
                                        // panic. There is nothing to fix without a
                                        // closing brace, so bail instead of guessing.
                                        let Some(brace_end_rel) = full_str.rfind('}') else {
                                            continue;
                                        };
                                        if brace_end_rel <= brace_start_rel {
                                            continue;
                                        }
                                        let inner = &full_str[brace_start_rel + 1..brace_end_rel];

                                        let before_brace = full_str[..brace_start_rel].trim();

                                        let new_text = if inner.trim().is_empty() {
                                            if !before_brace.is_empty() {
                                                format!("{} {{}}", before_brace)
                                            } else {
                                                "{}".to_string()
                                            }
                                        } else {
                                            if !before_brace.is_empty() {
                                                format!("{} {{ {} }}", before_brace, inner.trim())
                                            } else {
                                                format!("{{ {} }}", inner.trim())
                                            }
                                        };

                                        let mut changes = HashMap::new();
                                        changes.insert(
                                            params.text_document.uri.clone(),
                                            vec![TextEdit {
                                                range: diagnostic.range,
                                                new_text,
                                            }],
                                        );

                                        actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                                            title: "Fix curly brace spacing".to_string(),
                                            kind: Some(CodeActionKind::QUICKFIX),
                                            edit: Some(WorkspaceEdit {
                                                changes: Some(changes),
                                                ..Default::default()
                                            }),
                                            diagnostics: Some(vec![diagnostic.clone()]),
                                            is_preferred: Some(true),
                                            ..Default::default()
                                        }));
                                    }
                                }
                            }
                        }
                    } else if code == crate::diagnostic_codes::styling::BRACE_NEWLINE {
                        has_brace_space_diagnostic = true;
                        let mut changes = HashMap::new();
                        changes.insert(
                            params.text_document.uri.clone(),
                            vec![TextEdit {
                                range: diagnostic.range,
                                new_text: " ".to_string(),
                            }],
                        );

                        actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                            title: "Move curly brace to same line".to_string(),
                            kind: Some(CodeActionKind::QUICKFIX),
                            edit: Some(WorkspaceEdit {
                                changes: Some(changes),
                                ..Default::default()
                            }),
                            diagnostics: Some(vec![diagnostic.clone()]),
                            is_preferred: Some(true),
                            ..Default::default()
                        }));
                    } else if code == "duplicate_key" {
                        let mut changes = HashMap::new();
                        changes.insert(
                            params.text_document.uri.clone(),
                            vec![TextEdit {
                                range: diagnostic.range,
                                new_text: "".to_string(),
                            }],
                        );

                        actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                            title: "Remove this duplicate modifier".to_string(),
                            kind: Some(CodeActionKind::QUICKFIX),
                            edit: Some(WorkspaceEdit {
                                changes: Some(changes),
                                ..Default::default()
                            }),
                            diagnostics: Some(vec![diagnostic.clone()]),
                            is_preferred: Some(true),
                            ..Default::default()
                        }));
                    } else if code
                        == crate::validation::advanced_validation::INCORRECT_MODIFIER_USAGE
                    {
                        has_incorrect_modifier_diagnostic = true;
                        if let Some(content) =
                            self.documents.get(&params.text_document.uri.to_string())
                        {
                            if let Some(edit) =
                                Self::supply_factor_quickfix(&content, diagnostic.range)
                            {
                                let title = format!("Replace with '{}'", edit.new_text);
                                let mut changes = HashMap::new();
                                changes.insert(params.text_document.uri.clone(), vec![edit]);

                                actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                                    title,
                                    kind: Some(CodeActionKind::QUICKFIX),
                                    edit: Some(WorkspaceEdit {
                                        changes: Some(changes),
                                        ..Default::default()
                                    }),
                                    diagnostics: Some(vec![diagnostic.clone()]),
                                    is_preferred: Some(true),
                                    ..Default::default()
                                }));
                            }
                        }
                    } else if code == "unnecessary_version" {
                        has_unnecessary_version_diagnostic = true;
                        let mut changes = HashMap::new();
                        changes.insert(
                            params.text_document.uri.clone(),
                            vec![TextEdit {
                                range: diagnostic.range,
                                new_text: "".to_string(),
                            }],
                        );

                        actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                            title: "Remove unnecessary version number".to_string(),
                            kind: Some(CodeActionKind::QUICKFIX),
                            edit: Some(WorkspaceEdit {
                                changes: Some(changes),
                                ..Default::default()
                            }),
                            diagnostics: Some(vec![diagnostic.clone()]),
                            is_preferred: Some(true),
                            ..Default::default()
                        }));
                    } else if code == "unescaped_quote" {
                        has_unescaped_quote_diagnostic = true;
                        let mut changes = HashMap::new();
                        changes.insert(
                            params.text_document.uri.clone(),
                            vec![TextEdit {
                                range: diagnostic.range,
                                new_text: "\\\"".to_string(),
                            }],
                        );

                        actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                            title: "Escape double quote".to_string(),
                            kind: Some(CodeActionKind::QUICKFIX),
                            edit: Some(WorkspaceEdit {
                                changes: Some(changes),
                                ..Default::default()
                            }),
                            diagnostics: Some(vec![diagnostic.clone()]),
                            is_preferred: Some(true),
                            ..Default::default()
                        }));
                    } else if code == "language_case_mismatch" {
                        if let Some(content) =
                            self.documents.get(&params.text_document.uri.to_string())
                        {
                            let line_idx = diagnostic.range.start.line as usize;
                            if let Some(line) = content.lines().nth(line_idx) {
                                let index = crate::utils::line_index::LineIndex::new(line);
                                let start =
                                    index.utf16_to_byte(diagnostic.range.start.character as usize);
                                let end =
                                    index.utf16_to_byte(diagnostic.range.end.character as usize);
                                if start <= end && end <= line.len() {
                                    let original = &line[start..end];
                                    let fixed = original.to_ascii_lowercase();
                                    let mut changes = HashMap::new();
                                    changes.insert(
                                        params.text_document.uri.clone(),
                                        vec![TextEdit {
                                            range: diagnostic.range,
                                            new_text: fixed.clone(),
                                        }],
                                    );
                                    actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                                        title: format!(
                                            "Fix language header case: '{}' → '{}'",
                                            original, fixed
                                        ),
                                        kind: Some(CodeActionKind::QUICKFIX),
                                        edit: Some(WorkspaceEdit {
                                            changes: Some(changes),
                                            ..Default::default()
                                        }),
                                        diagnostics: Some(vec![diagnostic.clone()]),
                                        is_preferred: Some(true),
                                        ..Default::default()
                                    }));
                                }
                            }
                        }
                    } else if code == crate::diagnostic_codes::styling::INDENT {
                        has_mixed_indentation_diagnostic = true;
                        if let Some(content) =
                            self.documents.get(&params.text_document.uri.to_string())
                        {
                            let line_idx = diagnostic.range.start.line as usize;
                            if let Some(line) = content.lines().nth(line_idx) {
                                let leading = line
                                    .chars()
                                    .take_while(|c| c.is_whitespace())
                                    .collect::<String>();

                                let new_indent = if let Some(expected_tabs) = diagnostic
                                    .data
                                    .as_ref()
                                    .and_then(|v| v.get("expected_tabs"))
                                    .and_then(|v| v.as_u64())
                                {
                                    "\t".repeat(expected_tabs as usize)
                                } else {
                                    // For YAML files or other cases without expected_tabs
                                    if leading.is_empty() {
                                        String::new()
                                    } else if leading.starts_with('\t') {
                                        // Already has tabs, keep them
                                        leading.clone()
                                    } else {
                                        // Has spaces, convert to at least one tab
                                        // For YAML: any amount of leading spaces should become one tab
                                        "\t".to_string()
                                    }
                                };

                                let mut changes = HashMap::new();
                                changes.insert(
                                    params.text_document.uri.clone(),
                                    vec![TextEdit {
                                        range: diagnostic.range,
                                        new_text: new_indent,
                                    }],
                                );

                                actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                                    title: "Convert indentation to tabs".to_string(),
                                    kind: Some(CodeActionKind::QUICKFIX),
                                    edit: Some(WorkspaceEdit {
                                        changes: Some(changes),
                                        ..Default::default()
                                    }),
                                    diagnostics: Some(vec![diagnostic.clone()]),
                                    is_preferred: Some(true),
                                    ..Default::default()
                                }));
                            }
                        }
                    }
                }
            }
        }

        // Fetch a fresh AST for "Fix all" bulk operations below.
        // Uses get_or_parse_ast to ensure the AST matches current document content,
        // preventing stale-position edits when the user clicks the lightbulb
        // between a did_change update and the debounced AST re-parse.
        let fresh_uri = params.text_document.uri.as_str().to_owned();
        let fresh_ast = self.get_or_parse_ast(&fresh_uri).await;

        // Add "Replace all" for HOM3033 if any such diagnostic is present
        if has_incorrect_modifier_diagnostic {
            if let Some((ref script, _)) = fresh_ast {
                let mapper = RangeMapper::new(&script.source);
                let edits: Vec<TextEdit> =
                    crate::rules::modifier_usage::collect_supply_factor_ranges(
                        &fresh_uri,
                        &script.entries,
                        &script.source,
                    )
                    .into_iter()
                    .filter_map(|range| {
                        Self::supply_factor_quickfix(&script.source, mapper.range(&range))
                    })
                    .collect();

                // Skip the file-wide action when the only occurrence is the
                // one the single quick fix already covers.
                if edits.len() > 1 {
                    let mut changes = HashMap::new();
                    changes.insert(params.text_document.uri.clone(), edits);

                    actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                        title:
                            "Replace all supply_factor with supply_consumption_factor in this file"
                                .to_string(),
                        kind: Some(CodeActionKind::QUICKFIX),
                        edit: Some(WorkspaceEdit {
                            changes: Some(changes),
                            ..Default::default()
                        }),
                        is_preferred: Some(false),
                        ..Default::default()
                    }));
                }
            }
        }

        // Add "Fix all" if any casing diagnostic is present
        if has_casing_diagnostic {
            if let Some((ref script, _)) = fresh_ast {
                let mapper = RangeMapper::new(&script.source);
                let mut all_fixes = Vec::new();
                self.collect_casing_fixes(&script.entries, &mut all_fixes, &script.source);

                if !all_fixes.is_empty() {
                    let mut changes = HashMap::new();
                    let edits: Vec<TextEdit> = all_fixes
                        .into_iter()
                        .map(|(range, text)| TextEdit {
                            range: mapper.range(&range),
                            new_text: text,
                        })
                        .collect();

                    changes.insert(params.text_document.uri.clone(), edits);

                    actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                        title: "Fix all casing convention issues in this file".to_string(),
                        kind: Some(CodeActionKind::QUICKFIX),
                        edit: Some(WorkspaceEdit {
                            changes: Some(changes),
                            ..Default::default()
                        }),
                        is_preferred: Some(false),
                        ..Default::default()
                    }));
                }
            }
        }

        // Add "Fix all path separators" if any such diagnostic is present
        if has_path_separator_diagnostic {
            if let Some((ref script, _)) = fresh_ast {
                let mapper = RangeMapper::new(&script.source);
                let mut all_fixes = Vec::new();
                self.collect_path_separator_fixes(&script.entries, &mut all_fixes, &script.source);

                if !all_fixes.is_empty() {
                    let mut changes = HashMap::new();
                    let edits: Vec<TextEdit> = all_fixes
                        .into_iter()
                        .map(|(range, text)| TextEdit {
                            range: mapper.range(&range),
                            new_text: text,
                        })
                        .collect();

                    changes.insert(params.text_document.uri.clone(), edits);

                    actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                        title: "Fix all path separators in this file".to_string(),
                        kind: Some(CodeActionKind::QUICKFIX),
                        edit: Some(WorkspaceEdit {
                            changes: Some(changes),
                            ..Default::default()
                        }),
                        is_preferred: Some(false),
                        ..Default::default()
                    }));
                }
            }
        }

        // Add "Remove all trailing whitespace" if any such diagnostic is present
        if has_trailing_whitespace_diagnostic {
            if let Some(content) = self.documents.get(&params.text_document.uri.to_string()) {
                let mut all_fixes = Vec::new();
                self.collect_styling_fixes(&content, &mut all_fixes);

                if !all_fixes.is_empty() {
                    let mut changes = HashMap::new();
                    let edits: Vec<TextEdit> = all_fixes
                        .into_iter()
                        .map(|(range, text)| TextEdit {
                            range,
                            new_text: text,
                        })
                        .collect();

                    changes.insert(params.text_document.uri.clone(), edits);

                    actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                        title: "Remove all trailing whitespaces in this file".to_string(),
                        kind: Some(CodeActionKind::QUICKFIX),
                        edit: Some(WorkspaceEdit {
                            changes: Some(changes),
                            ..Default::default()
                        }),
                        is_preferred: Some(false),
                        ..Default::default()
                    }));
                }
            }
        }

        // Add "Convert all mixed indentation to tabs" if any such diagnostic is present
        if has_mixed_indentation_diagnostic {
            if let Some(content) = self.documents.get(&params.text_document.uri.to_string()) {
                let is_yaml = params.text_document.uri.as_str().ends_with(".yml");
                let script_opt = if is_yaml {
                    None
                } else {
                    fresh_ast.as_ref().map(|(s, _)| s.clone())
                };

                let mut all_fixes = Vec::new();
                Self::collect_indentation_fixes(&content, script_opt.as_deref(), &mut all_fixes);

                if !all_fixes.is_empty() {
                    let mut changes = HashMap::new();
                    let edits: Vec<TextEdit> = all_fixes
                        .into_iter()
                        .map(|(range, text)| TextEdit {
                            range,
                            new_text: text,
                        })
                        .collect();

                    changes.insert(params.text_document.uri.clone(), edits);

                    actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                        title: "Convert all mixed indentation to tabs in this file".to_string(),
                        kind: Some(CodeActionKind::QUICKFIX),
                        edit: Some(WorkspaceEdit {
                            changes: Some(changes),
                            ..Default::default()
                        }),
                        is_preferred: Some(false),
                        ..Default::default()
                    }));
                }
            }
        }

        // Add "Surround all assignment operators with spaces" if any such diagnostic is present
        if has_assignment_space_diagnostic {
            if let Some(content) = self.documents.get(&params.text_document.uri.to_string()) {
                if let Some((ref script, _)) = fresh_ast {
                    let mapper = RangeMapper::new(&content);
                    let mut all_fixes = Vec::new();
                    Self::collect_assignment_space_fixes(&script.entries, &mut all_fixes, &content);

                    if !all_fixes.is_empty() {
                        let mut changes = HashMap::new();
                        let edits: Vec<TextEdit> = all_fixes
                            .into_iter()
                            .map(|(range, text)| TextEdit {
                                range: mapper.range(&range),
                                new_text: text,
                            })
                            .collect();

                        changes.insert(params.text_document.uri.clone(), edits);

                        actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                            title: "Surround all assignment operators with spaces in this file"
                                .to_string(),
                            kind: Some(CodeActionKind::QUICKFIX),
                            edit: Some(WorkspaceEdit {
                                changes: Some(changes),
                                ..Default::default()
                            }),
                            is_preferred: Some(false),
                            ..Default::default()
                        }));
                    }
                }
            }
        }

        // Add "Fix curly brace spacing" if any such diagnostic is present
        if has_brace_space_diagnostic {
            if let Some(content) = self.documents.get(&params.text_document.uri.to_string()) {
                if let Some((ref script, _)) = fresh_ast {
                    let mapper = RangeMapper::new(&content);
                    let mut all_fixes = Vec::new();
                    self.collect_brace_space_fixes(&script.entries, &mut all_fixes, &content);
                    self.collect_brace_newline_fixes(&script.entries, &mut all_fixes);

                    if !all_fixes.is_empty() {
                        let mut changes = HashMap::new();
                        let edits: Vec<TextEdit> = all_fixes
                            .into_iter()
                            .map(|(range, text)| TextEdit {
                                range: mapper.range(&range),
                                new_text: text,
                            })
                            .collect();
                        // Nested single-line blocks emit nested (overlapping) ranges
                        // (the outer block value contains the inner one) — fold them
                        // so VS Code doesn't reject the whole edit.
                        let edits = Self::merge_style_edits(edits);

                        changes.insert(params.text_document.uri.clone(), edits);

                        actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                            title: "Fix all curly brace issues in this file".to_string(),
                            kind: Some(CodeActionKind::QUICKFIX),
                            edit: Some(WorkspaceEdit {
                                changes: Some(changes),
                                ..Default::default()
                            }),
                            is_preferred: Some(false),
                            ..Default::default()
                        }));
                    }
                }
            }
        }

        // Add "Remove all unnecessary version numbers" if any such diagnostic is present
        if has_unnecessary_version_diagnostic {
            if let Some(content) = self.documents.get(&params.text_document.uri.to_string()) {
                let mapper = RangeMapper::new(&content);
                let path_str = params
                    .text_document
                    .uri
                    .to_file_path()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string();
                let (parsed, _, _) = loc_parser::parse_loc_file(&content, &path_str);
                let mut all_fixes = Vec::new();

                for entry in parsed.values() {
                    if let Some(d) = loc_parser::check_unnecessary_version(entry) {
                        all_fixes.push((d.range, "".to_string()));
                    }
                }

                if !all_fixes.is_empty() {
                    let mut changes = HashMap::new();
                    let edits: Vec<TextEdit> = all_fixes
                        .into_iter()
                        .map(|(range, text)| TextEdit {
                            range: mapper.range(&range),
                            new_text: text,
                        })
                        .collect();

                    changes.insert(params.text_document.uri.clone(), edits);

                    actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                        title: "Remove all unnecessary version numbers in this file".to_string(),
                        kind: Some(CodeActionKind::QUICKFIX),
                        edit: Some(WorkspaceEdit {
                            changes: Some(changes),
                            ..Default::default()
                        }),
                        is_preferred: Some(false),
                        ..Default::default()
                    }));
                }
            }
        }

        // Add "Escape all unescaped double quotes" if any such diagnostic is present
        if has_unescaped_quote_diagnostic {
            if let Some(content) = self.documents.get(&params.text_document.uri.to_string()) {
                let mapper = RangeMapper::new(&content);
                let diagnostics = loc_parser::validate_unescaped_quotes_in_file(&content);

                if !diagnostics.is_empty() {
                    let mut changes = HashMap::new();
                    let edits: Vec<TextEdit> = diagnostics
                        .into_iter()
                        .map(|d| TextEdit {
                            range: mapper.range(&d.range),
                            new_text: "\\\"".to_string(),
                        })
                        .collect();

                    changes.insert(params.text_document.uri.clone(), edits);

                    actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                        title: "Escape all unescaped double quotes in this file".to_string(),
                        kind: Some(CodeActionKind::QUICKFIX),
                        edit: Some(WorkspaceEdit {
                            changes: Some(changes),
                            ..Default::default()
                        }),
                        is_preferred: Some(false),
                        ..Default::default()
                    }));
                }
            }
        }

        let has_any_styling_diagnostic = has_casing_diagnostic
            || has_trailing_whitespace_diagnostic
            || has_mixed_indentation_diagnostic
            || has_assignment_space_diagnostic
            || has_brace_space_diagnostic
            || has_unnecessary_version_diagnostic
            || has_unescaped_quote_diagnostic
            || has_eof_newline_diagnostic
            || has_path_separator_diagnostic;

        if has_any_styling_diagnostic {
            if let Some(content) = self.documents.get(&params.text_document.uri.to_string()) {
                if let Some((ref script, _)) = fresh_ast {
                    let mapper = RangeMapper::new(&content);
                    let mut all_changes = Vec::new();
                    let is_yaml = fresh_uri.ends_with(".yml");
                    let lines: Vec<&str> = content.lines().collect();

                    // Add EOF newline fix if needed — check the file content
                    // directly, NOT the `has_eof_newline_diagnostic` flag (which
                    // only reflects diagnostics near the cursor). Consistent with
                    // every other fix type collected in this bulk action.
                    if !content.is_empty()
                        && !content.ends_with('\n')
                        && !content.ends_with("\r\n")
                        && !fresh_uri.ends_with("map/buildings.txt")
                    {
                        let line_count = lines.len();
                        let last_line = lines.last().copied().unwrap_or("");
                        let line_idx = if line_count > 0 {
                            line_count as u32 - 1
                        } else {
                            0
                        };
                        all_changes.push(TextEdit {
                            range: Range {
                                start: Position {
                                    line: line_idx,
                                    character: last_line.len() as u32,
                                },
                                end: Position {
                                    line: line_idx,
                                    character: last_line.len() as u32,
                                },
                            },
                            new_text: "\n".to_string(),
                        });
                    }

                    // ── Always collect ALL fix types across the whole file ──
                    // Unlike individual "Fix all X" actions (which scan the whole file
                    // for their type), this combined action does them all in one go.
                    // The individual has_*_diagnostic flags are NOT used here because
                    // they only reflect diagnostics near the cursor — we want to fix
                    // all styling issues in the entire file regardless.
                    let mut casing_fixes = Vec::new();
                    self.collect_casing_fixes(&script.entries, &mut casing_fixes, &script.source);
                    for (range, text) in casing_fixes {
                        all_changes.push(TextEdit {
                            range: mapper.range(&range),
                            new_text: text,
                        });
                    }

                    let mut tw_fixes = Vec::new();
                    self.collect_styling_fixes(&content, &mut tw_fixes);
                    for (range, text) in tw_fixes {
                        all_changes.push(TextEdit {
                            range,
                            new_text: text,
                        });
                    }

                    let mut indent_fixes = Vec::new();
                    let script_opt = if is_yaml { None } else { Some(&**script) };
                    Self::collect_indentation_fixes(&content, script_opt, &mut indent_fixes);
                    for (range, text) in indent_fixes {
                        all_changes.push(TextEdit {
                            range,
                            new_text: text,
                        });
                    }

                    let mut assign_fixes = Vec::new();
                    Self::collect_assignment_space_fixes(
                        &script.entries,
                        &mut assign_fixes,
                        &content,
                    );
                    for (range, text) in assign_fixes {
                        all_changes.push(TextEdit {
                            range: mapper.range(&range),
                            new_text: text,
                        });
                    }

                    let mut brace_fixes = Vec::new();
                    self.collect_brace_space_fixes(&script.entries, &mut brace_fixes, &content);
                    self.collect_brace_newline_fixes(&script.entries, &mut brace_fixes);
                    for (range, text) in brace_fixes {
                        all_changes.push(TextEdit {
                            range: mapper.range(&range),
                            new_text: text,
                        });
                    }

                    let path_str = params
                        .text_document
                        .uri
                        .to_file_path()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string();
                    let (parsed, _, _) = loc_parser::parse_loc_file(&content, &path_str);
                    for entry in parsed.values() {
                        if let Some(d) = loc_parser::check_unnecessary_version(entry) {
                            all_changes.push(TextEdit {
                                range: mapper.range(&d.range),
                                new_text: "".to_string(),
                            });
                        }
                    }

                    let mut path_sep_fixes = Vec::new();
                    self.collect_path_separator_fixes(
                        &script.entries,
                        &mut path_sep_fixes,
                        &script.source,
                    );
                    for (range, text) in path_sep_fixes {
                        all_changes.push(TextEdit {
                            range: mapper.range(&range),
                            new_text: text,
                        });
                    }

                    let quote_diagnostics = loc_parser::validate_unescaped_quotes_in_file(&content);
                    for d in quote_diagnostics {
                        all_changes.push(TextEdit {
                            range: mapper.range(&d.range),
                            new_text: "\"".to_string(),
                        });
                    }

                    if !all_changes.is_empty() {
                        let merged = Self::merge_style_edits(all_changes);
                        let mut changes = HashMap::new();
                        changes.insert(params.text_document.uri.clone(), merged);
                        actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                            title: "Fix all styling issues in this file".to_string(),
                            kind: Some(CodeActionKind::QUICKFIX),
                            edit: Some(WorkspaceEdit {
                                changes: Some(changes),
                                ..Default::default()
                            }),
                            is_preferred: Some(true),
                            ..Default::default()
                        }));
                    }
                }
            }
        }

        // Add "Fix all unit type casing" actions if any HOM3007 diagnostic is present.
        // Generates two kinds of bulk fixes:
        //   1. Per canonical type: "Fix all 'infantry' → 'infantry' in this file"
        //   2. All types: "Fix all unit type casing in this file"
        if has_unit_type_casing_diagnostic {
            // Collect unique canonical types from diagnostics
            let mut seen_types: std::collections::HashSet<String> =
                std::collections::HashSet::new();
            for diagnostic in &params.context.diagnostics {
                if let Some(NumberOrString::String(code)) = &diagnostic.code {
                    if code == "HOM3007" {
                        if let Some(canonical) = diagnostic.data.as_ref().and_then(|v| v.as_str()) {
                            seen_types.insert(canonical.to_string());
                        }
                    }
                }
            }

            if let Some((ref script, _)) = fresh_ast {
                let mapper = RangeMapper::new(&script.source);
                // ── Per-type bulk actions ─────────────────────────────
                for canonical in &seen_types {
                    let mut fixes = Vec::new();
                    self.collect_unit_type_casing_fixes(
                        &script.entries,
                        &mut fixes,
                        &script.source,
                        Some(canonical.as_str()),
                    );

                    if !fixes.is_empty() {
                        let mut changes = std::collections::HashMap::new();
                        let edits: Vec<TextEdit> = fixes
                            .into_iter()
                            .map(|(range, text)| TextEdit {
                                range: mapper.range(&range),
                                new_text: text,
                            })
                            .collect();

                        changes.insert(params.text_document.uri.clone(), edits);

                        actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                            title: format!("Fix all '{}' in this file", canonical),
                            kind: Some(CodeActionKind::QUICKFIX),
                            edit: Some(WorkspaceEdit {
                                changes: Some(changes),
                                ..Default::default()
                            }),
                            is_preferred: Some(false),
                            ..Default::default()
                        }));
                    }
                }

                // ── All-types bulk action ────────────────────────────
                let mut all_fixes = Vec::new();
                self.collect_unit_type_casing_fixes(
                    &script.entries,
                    &mut all_fixes,
                    &script.source,
                    None,
                );

                if !all_fixes.is_empty() {
                    let mut changes = std::collections::HashMap::new();
                    let edits: Vec<TextEdit> = all_fixes
                        .into_iter()
                        .map(|(range, text)| TextEdit {
                            range: mapper.range(&range),
                            new_text: text,
                        })
                        .collect();

                    changes.insert(params.text_document.uri.clone(), edits);

                    actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                        title: "Fix all unit type casing in this file".to_string(),
                        kind: Some(CodeActionKind::QUICKFIX),
                        edit: Some(WorkspaceEdit {
                            changes: Some(changes),
                            ..Default::default()
                        }),
                        is_preferred: Some(false),
                        ..Default::default()
                    }));
                }
            }
        }

        if actions.is_empty() {
            Ok(None)
        } else {
            Ok(Some(actions))
        }
    }

    /// Build the HOM3033 quick fix for the `supply_factor` key at `range`:
    /// rename the key to `supply_consumption_factor` and negate the numeric
    /// value, preserving the original whitespace and anything after the value.
    ///
    /// Returns `None` when the line no longer holds a simple
    /// `supply_factor = <number>` assignment (e.g. the document changed
    /// between the diagnostic publish and the code-action request, or the
    /// value is not a bare number).
    pub(crate) fn supply_factor_quickfix(content: &str, range: Range) -> Option<TextEdit> {
        let line = content.lines().nth(range.start.line as usize)?;
        let index = LineIndex::new(line);
        let key_start = index.utf16_to_byte(range.start.character as usize);
        let key_end = index.utf16_to_byte(range.end.character as usize);
        if key_start >= key_end || key_end > line.len() {
            return None;
        }
        if !line[key_start..key_end].eq_ignore_ascii_case("supply_factor") {
            return None;
        }

        let rest = &line[key_end..];
        let bytes = rest.as_bytes();
        let mut i = 0;
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            return None;
        }
        i += 1;
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
            i += 1;
        }
        let num_start = i;
        let mut j = i;
        if j < bytes.len() && matches!(bytes[j], b'-' | b'+') {
            j += 1;
        }
        let digits_start = j;
        while j < bytes.len() && bytes[j].is_ascii_digit() {
            j += 1;
        }
        if j < bytes.len() && bytes[j] == b'.' {
            j += 1;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
        }
        if j == digits_start {
            return None;
        }
        let value = &rest[num_start..j];
        let negated = Self::negate_numeric_text(value)?;

        let middle = &line[key_end..key_end + num_start];
        let value_end_byte = key_end + j;
        Some(TextEdit {
            range: Range {
                start: range.start,
                end: Position {
                    line: range.start.line,
                    character: index.byte_to_utf16(value_end_byte),
                },
            },
            new_text: format!("supply_consumption_factor{middle}{negated}"),
        })
    }

    /// Flip the sign of a bare decimal number; a zero value keeps no sign.
    fn negate_numeric_text(value: &str) -> Option<String> {
        let (negative, digits) = match value.as_bytes().first() {
            Some(b'-') => (true, &value[1..]),
            Some(b'+') => (false, &value[1..]),
            _ => (false, value),
        };
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
            return None;
        }
        let is_zero = digits.bytes().all(|b| b == b'0' || b == b'.');
        if is_zero || negative {
            Some(digits.to_string())
        } else {
            Some(format!("-{digits}"))
        }
    }

    /// Quick fix for a missing localisation key (HOM005): add the key to
    /// `localisation/english/zz_hom_generated_l_english.yml`, creating the file
    /// (BOM + `l_english:` header) when it does not exist yet. Appends when the
    /// stub already exists, and declines when the key is already defined there.
    fn missing_loc_quickfix(&self, uri: &Uri, key: &str) -> Option<CodeAction> {
        let roots = self.client_workspace_roots.load();
        Self::missing_loc_quickfix_for_roots(&roots, uri, key)
    }

    fn missing_loc_quickfix_for_roots(
        roots: &[std::path::PathBuf],
        uri: &Uri,
        key: &str,
    ) -> Option<CodeAction> {
        let root = crate::utils::map_config::matching_root(roots, uri.as_str())
            .cloned()
            .or_else(|| roots.first().cloned())?;
        let path = root
            .join("localisation")
            .join("english")
            .join("zz_hom_generated_l_english.yml");
        let target_uri = Uri::from_file_path(&path)?;
        let entry = format!(" {}:0 \"TODO\"", key);
        let (document_changes, title) = if let Ok(content) = std::fs::read_to_string(&path) {
            let needle = format!("{}:", key);
            if content.lines().any(|l| l.trim_start().starts_with(&needle)) {
                return None;
            }
            let end_line = content.lines().count() as u32;
            let new_text = if content.ends_with('\n') {
                format!("{}\n", entry)
            } else {
                format!("\n{}\n", entry)
            };
            let edit = TextEdit {
                range: Range {
                    start: Position {
                        line: end_line,
                        character: 0,
                    },
                    end: Position {
                        line: end_line,
                        character: 0,
                    },
                },
                new_text,
            };
            (
                DocumentChanges::Edits(vec![TextDocumentEdit {
                    text_document: OptionalVersionedTextDocumentIdentifier {
                        uri: target_uri,
                        version: None,
                    },
                    edits: vec![OneOf::Left(edit)],
                }]),
                format!("Add '{}' to zz_hom_generated_l_english.yml", key),
            )
        } else {
            let content = format!("\u{feff}l_english:\n{}\n", entry);
            let create = DocumentChangeOperation::Op(ResourceOp::Create(CreateFile {
                uri: target_uri.clone(),
                options: Some(CreateFileOptions {
                    overwrite: Some(false),
                    ignore_if_exists: Some(false),
                }),
                annotation_id: None,
            }));
            let edit = DocumentChangeOperation::Edit(TextDocumentEdit {
                text_document: OptionalVersionedTextDocumentIdentifier {
                    uri: target_uri,
                    version: None,
                },
                edits: vec![OneOf::Left(TextEdit {
                    range: Range {
                        start: Position {
                            line: 0,
                            character: 0,
                        },
                        end: Position {
                            line: 0,
                            character: 0,
                        },
                    },
                    new_text: content,
                })],
            });
            (
                DocumentChanges::Operations(vec![create, edit]),
                format!("Create localization file for '{}'", key),
            )
        };
        Some(CodeAction {
            title,
            kind: Some(CodeActionKind::QUICKFIX),
            edit: Some(WorkspaceEdit {
                changes: None,
                document_changes: Some(document_changes),
                ..Default::default()
            }),
            ..Default::default()
        })
    }

    /// Fold styling `TextEdit`s into a set VS Code will actually apply.
    ///
    /// `WorkspaceEdit.changes` must not contain overlapping ranges — VS Code
    /// rejects the whole edit otherwise, which made "Fix all styling issues"
    /// silently do nothing. Sorts into document order, drops exact
    /// duplicates, and on a genuine partial overlap keeps the earlier fix and
    /// drops the later one: splicing text from two different fixes would
    /// corrupt the line, and the dropped issue resurfaces on the next run
    /// once the winner is applied. Touching ranges (`start == end`) are legal
    /// LSP and are all kept.
    pub(crate) fn merge_style_edits(mut edits: Vec<TextEdit>) -> Vec<TextEdit> {
        edits.sort_by_key(|e| (e.range.start, e.range.end));
        let mut merged: Vec<TextEdit> = Vec::with_capacity(edits.len());
        for edit in edits {
            let dominated = match merged.last() {
                Some(last) => edit.range.start < last.range.end,
                None => false,
            };
            if !dominated {
                merged.push(edit);
            }
        }
        merged
    }
}

// ---------------------------------------------------------------------------
// SECTION - Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use crate::Backend;
    use crate::utils::line_index::LineIndex;
    use tower_lsp_server::ls_types::{Position, Range, TextEdit};

    fn style_edit(sl: u32, sc: u32, el: u32, ec: u32, text: &str) -> TextEdit {
        TextEdit {
            range: Range {
                start: Position {
                    line: sl,
                    character: sc,
                },
                end: Position {
                    line: el,
                    character: ec,
                },
            },
            new_text: text.to_string(),
        }
    }

    /// Adjacent-pair check suffices: output is sorted ascending by (start, end),
    /// so if no neighbour pair overlaps, no pair does.
    fn assert_no_overlaps(edits: &[TextEdit]) {
        for w in edits.windows(2) {
            assert!(
                w[0].range.end <= w[1].range.start,
                "overlapping edits: {:?} and {:?}",
                w[0].range,
                w[1].range
            );
        }
    }

    /// REGRESSION: the "Fix all styling issues" merge sorted edits in REVERSE
    /// document order but kept an ascending-order overlap check
    /// (`edit.start >= last.end`), so every earlier edit fell into the
    /// "overlapping" branch and got stacked onto the last edit's range with a
    /// foreign replacement text. VS Code rejects overlapping TextEdits, so the
    /// action silently applied nothing. Disjoint edits must all survive with
    /// their own ranges intact.
    #[test]
    fn test_merge_keeps_disjoint_edits_with_own_ranges() {
        let edits = vec![
            style_edit(10, 0, 10, 3, "\t"),
            style_edit(1, 14, 1, 16, " = "),
            style_edit(5, 0, 5, 5, ""),
        ];
        let merged = Backend::merge_style_edits(edits);
        assert_eq!(
            merged.len(),
            3,
            "disjoint edits must all survive, got {merged:?}"
        );
        assert_eq!(merged[0].range.start.line, 1);
        assert_eq!(merged[1].range.start.line, 5);
        assert_eq!(merged[2].range.start.line, 10);
        assert_eq!(merged[0].new_text, " = ");
        assert_eq!(merged[1].new_text, "");
        assert_eq!(merged[2].new_text, "\t");
        assert_no_overlaps(&merged);
    }

    #[test]
    fn test_merge_drops_exact_duplicates() {
        let edits = vec![
            style_edit(2, 0, 2, 4, "    "),
            style_edit(2, 0, 2, 4, "    "),
        ];
        let merged = Backend::merge_style_edits(edits);
        assert_eq!(
            merged.len(),
            1,
            "exact duplicates must collapse, got {merged:?}"
        );
    }

    /// Nested single-line blocks (`a = { b = { c=1 } }`) make
    /// `collect_brace_space_fixes` emit an outer fix whose range contains the
    /// inner fix's range. The earlier (outer) fix wins; splicing the two
    /// texts together would corrupt the line.
    #[test]
    fn test_merge_keeps_earlier_on_nested_overlap() {
        let edits = vec![
            style_edit(0, 9, 0, 18, "{ c = 1 }"),
            style_edit(0, 4, 0, 20, "{ b = { c = 1 } }"),
        ];
        let merged = Backend::merge_style_edits(edits);
        assert_eq!(
            merged.len(),
            1,
            "nested overlap must fold to one edit, got {merged:?}"
        );
        assert_eq!(merged[0].new_text, "{ b = { c = 1 } }");
        assert_no_overlaps(&merged);
    }

    #[test]
    fn test_merge_keeps_touching_edits() {
        // Touching ranges (end == start) are legal LSP — e.g. trailing-ws
        // removal ending where the EOF-newline insert begins.
        let edits = vec![style_edit(7, 20, 7, 25, ""), style_edit(7, 25, 7, 25, "\n")];
        let merged = Backend::merge_style_edits(edits);
        assert_eq!(merged.len(), 2, "touching edits are legal, got {merged:?}");
        assert_no_overlaps(&merged);
    }

    /// REGRESSION: the styling code actions sliced the document line with the
    /// UTF-16 columns that arrived in `diagnostic.range` from the client.
    ///
    /// The old guard was `end <= line.len()`, comparing a UTF-16 column against
    /// a BYTE length. For a line containing multi-byte characters the byte
    /// length is LARGER than the UTF-16 length, so the guard happily admitted
    /// an index that then sliced through the middle of a character and
    /// panicked, killing the codeAction request.
    ///
    /// This reproduces the shape of that bug and proves the conversion used by
    /// both call sites always yields a char boundary.
    #[test]
    fn test_utf16_columns_must_be_converted_before_slicing() {
        // 'é' is 2 bytes / 1 UTF-16 unit, so byte len > utf16 len from here on.
        let line = "\tdesc = \"café\" trigger = { tag = GER }";
        let index = LineIndex::new(line);

        // The old code did `&line[start..end]` with raw UTF-16 columns.
        // Walk every column and show the naive index is unsafe while the
        // converted one is always valid.
        let mut naive_would_panic = 0;
        for utf16_col in 0..=index.utf16_len() as usize {
            // Naive path (what the bug did).
            if utf16_col <= line.len() && !line.is_char_boundary(utf16_col) {
                naive_would_panic += 1;
            }
            // Fixed path.
            let byte = index.utf16_to_byte(utf16_col);
            assert!(
                line.is_char_boundary(byte),
                "utf16_to_byte({utf16_col}) = {byte} is not a char boundary"
            );
            let _ = &line[..byte]; // must not panic
        }
        assert!(
            naive_would_panic > 0,
            "this line should expose the raw-column bug; test is not proving anything"
        );
    }

    /// The brace-spacing action used `rfind('}').unwrap_or(len - 1)`. When the
    /// slice contained no closing brace that yielded
    /// `brace_end_rel == brace_start_rel`, and the following
    /// `full_str[brace_start_rel + 1..brace_end_rel]` was a "begin > end"
    /// panic. The fix bails out instead.
    #[test]
    fn test_brace_slice_without_closing_brace_is_skipped() {
        for full_str in ["tag {", "{", "foo = {"] {
            let brace_start_rel = full_str.find('{').expect("test inputs contain '{'");

            // Old behaviour: reproduce the computation and assert it was broken.
            let old_end = full_str.rfind('}').unwrap_or(full_str.len() - 1);
            assert!(
                brace_start_rel + 1 > old_end,
                "{full_str:?} should have produced an inverted range under the old code"
            );

            // New behaviour: no closing brace -> skip, never slice.
            assert!(
                full_str.rfind('}').is_none(),
                "{full_str:?} has no closing brace, so the action must bail"
            );
        }

        // Sanity: a well-formed single-line block still yields a valid inner slice.
        let ok = "tag { a = 1 }";
        let bs = ok.find('{').unwrap();
        let be = ok.rfind('}').unwrap();
        assert!(be > bs);
        assert_eq!(&ok[bs + 1..be], " a = 1 ");
    }

    fn lsp_range_of(line: &str, needle: &str) -> Range {
        let start = line.find(needle).expect("needle in line");
        let idx = LineIndex::new(line);
        Range {
            start: Position {
                line: 0,
                character: idx.byte_to_utf16(start),
            },
            end: Position {
                line: 0,
                character: idx.byte_to_utf16(start + needle.len()),
            },
        }
    }

    fn apply_single_line(line: &str, edit: &TextEdit) -> String {
        let idx = LineIndex::new(line);
        let start = idx.utf16_to_byte(edit.range.start.character as usize);
        let end = idx.utf16_to_byte(edit.range.end.character as usize);
        format!("{}{}{}", &line[..start], edit.new_text, &line[end..])
    }

    #[test]
    fn test_supply_factor_quickfix_negates_and_renames() {
        let line = "\t\t\tsupply_factor = -0.3";
        let edit = Backend::supply_factor_quickfix(line, lsp_range_of(line, "supply_factor"))
            .expect("quick fix");
        assert_eq!(edit.new_text, "supply_consumption_factor = 0.3");
        assert_eq!(
            apply_single_line(line, &edit),
            "\t\t\tsupply_consumption_factor = 0.3"
        );
    }

    #[test]
    fn test_supply_factor_quickfix_negative_from_positive() {
        let line = "\tsupply_factor = 0.4";
        let edit = Backend::supply_factor_quickfix(line, lsp_range_of(line, "supply_factor"))
            .expect("quick fix");
        assert_eq!(edit.new_text, "supply_consumption_factor = -0.4");
        assert_eq!(
            apply_single_line(line, &edit),
            "\tsupply_consumption_factor = -0.4"
        );
    }

    #[test]
    fn test_supply_factor_quickfix_preserves_inline_tail() {
        let line = "\tmodifier = { supply_factor = -0.15 } # keep me";
        let edit = Backend::supply_factor_quickfix(line, lsp_range_of(line, "supply_factor"))
            .expect("quick fix");
        assert_eq!(
            apply_single_line(line, &edit),
            "\tmodifier = { supply_consumption_factor = 0.15 } # keep me"
        );
    }

    #[test]
    fn test_supply_factor_quickfix_without_spaces_and_uppercase_key() {
        let line = "\tSUPPLY_FACTOR=-0.25";
        let edit = Backend::supply_factor_quickfix(line, lsp_range_of(line, "SUPPLY_FACTOR"))
            .expect("quick fix");
        assert_eq!(
            apply_single_line(line, &edit),
            "\tsupply_consumption_factor=0.25"
        );
    }

    #[test]
    fn test_supply_factor_quickfix_zero_keeps_no_sign() {
        for (line, expected) in [
            ("supply_factor = -0", "supply_consumption_factor = 0"),
            ("supply_factor = 0.0", "supply_consumption_factor = 0.0"),
            ("supply_factor = +0.05", "supply_consumption_factor = -0.05"),
        ] {
            let edit = Backend::supply_factor_quickfix(line, lsp_range_of(line, "supply_factor"))
                .expect("quick fix");
            assert_eq!(apply_single_line(line, &edit), expected);
        }
    }

    #[test]
    fn missing_loc_quickfix_creates_then_appends() {
        let root = std::env::temp_dir().join(format!("hom-locfix-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("localisation").join("english")).unwrap();
        let script_uri =
            tower_lsp_server::ls_types::Uri::from_file_path(root.join("events/foo.txt")).unwrap();
        let action = super::Backend::missing_loc_quickfix_for_roots(
            std::slice::from_ref(&root),
            &script_uri,
            "testkey",
        )
        .expect("create action");
        let edit = action.edit.expect("edit");
        match edit.document_changes.expect("document changes") {
            tower_lsp_server::ls_types::DocumentChanges::Operations(ops) => {
                assert_eq!(ops.len(), 2);
                match &ops[1] {
                    tower_lsp_server::ls_types::DocumentChangeOperation::Edit(tde) => {
                        match &tde.edits[0] {
                            tower_lsp_server::ls_types::OneOf::Left(te) => {
                                assert!(te.new_text.starts_with('\u{feff}'));
                                assert!(te.new_text.contains("l_english:"));
                                assert!(te.new_text.contains(" testkey:0"));
                            }
                            _ => panic!("expected TextEdit"),
                        }
                    }
                    _ => panic!("expected edit op"),
                }
            }
            _ => panic!("expected Operations"),
        }
        // Write the stub and check the follow-up action appends instead.
        let stub = root
            .join("localisation")
            .join("english")
            .join("zz_hom_generated_l_english.yml");
        std::fs::write(&stub, "\u{feff}l_english:\n testkey:0 \"TODO\"\n").unwrap();
        assert!(
            super::Backend::missing_loc_quickfix_for_roots(
                std::slice::from_ref(&root),
                &script_uri,
                "testkey"
            )
            .is_none()
        );
        let action2 = super::Backend::missing_loc_quickfix_for_roots(
            std::slice::from_ref(&root),
            &script_uri,
            "otherkey",
        )
        .expect("append action");
        let edit2 = action2.edit.expect("edit");
        match edit2.document_changes.expect("changes") {
            tower_lsp_server::ls_types::DocumentChanges::Edits(eds) => {
                let te = match &eds[0].edits[0] {
                    tower_lsp_server::ls_types::OneOf::Left(te) => te,
                    _ => panic!("expected TextEdit"),
                };
                assert!(te.new_text.contains("otherkey:0"));
            }
            _ => panic!("expected Edits"),
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn test_supply_factor_quickfix_rejects_non_numeric_or_stale_range() {
        for line in [
            "supply_factor = some_var",
            "supply_factor = { foo = 1 }",
            "supply_factor = ",
        ] {
            assert!(
                Backend::supply_factor_quickfix(line, lsp_range_of(line, "supply_factor"))
                    .is_none(),
                "expected no fix for {line:?}"
            );
        }

        let line = "supply_factor = -0.3";
        let other = lsp_range_of(line, "supply");
        assert!(Backend::supply_factor_quickfix(line, other).is_none());
    }
}

// ---------------------------------------------------------------------------
// !SECTION
// ---------------------------------------------------------------------------
