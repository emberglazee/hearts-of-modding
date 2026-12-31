use std::sync::Arc;
use std::sync::atomic::Ordering;

use tower_lsp_server::LanguageServer;
use tower_lsp_server::jsonrpc::Result;
use tower_lsp_server::ls_types::*;

use crate::backend::Backend;
use crate::data::entity_lookup;
use crate::document::DocKind;
use crate::lsp::call_hierarchy;
use crate::lsp::document_highlight_handler;
use crate::lsp::document_link_handler;
use crate::lsp::document_symbols;
use crate::lsp::folding_range_handler;
use crate::lsp::rename;
use crate::lsp::selection_range_handler;
use crate::lsp::semantic_tokens;
use crate::lsp::signature_help_handler;
use crate::lsp::workspace_symbols;
use crate::parser::ast;
use crate::parser::csv_parser;
use crate::parser::loc_parser;
use crate::parser::parser;
use crate::scope::scope;
use crate::utils::color_utils::find_colors;
use crate::utils::enhanced_color;
use crate::utils::loc_preview::find_identifier_in_loc;
use crate::utils::lsp_convert::RangeMapper;
use crate::utils::lsp_convert::ast_range_to_lsp_location;
use crate::utils::symbol_search::find_identifier_at;

/// Server → client push of the scanned §-color-code map, sent after the
/// initial workspace scan completes. The client's old startup one-shot
/// `hoi4/getColorCodes` request raced this ~12s scan and almost always got an
/// empty map, leaving the loc decorator on wiki defaults forever.
pub(crate) struct ColorCodesNotification;

impl tower_lsp_server::ls_types::notification::Notification for ColorCodesNotification {
    type Params = std::collections::HashMap<String, String>;
    const METHOD: &'static str = "hoi4/colorCodes";
}

/// Server -> client push of the error.log tally for the status bar.
pub(crate) struct ErrorLogStatusNotification;

impl tower_lsp_server::ls_types::notification::Notification for ErrorLogStatusNotification {
    type Params = serde_json::Value;
    const METHOD: &'static str = "hoi4/errorLogStatus";
}

impl LanguageServer for Backend {
    async fn initialize(&self, params: InitializeParams) -> Result<InitializeResult> {
        crate::lsp::bootstrap::initialize(self, params).await
    }

    async fn initialized(&self, params: InitializedParams) {
        crate::lsp::bootstrap::initialized(self, params).await;
    }

    async fn did_change_configuration(&self, params: DidChangeConfigurationParams) {
        crate::lsp::config_sync::did_change_configuration(self, params).await;
    }

    async fn did_open(&self, params: DidOpenTextDocumentParams) {
        crate::lsp::document_sync::did_open(self, params).await;
    }

    async fn did_change(&self, params: DidChangeTextDocumentParams) {
        crate::lsp::document_sync::did_change(self, params).await;
    }

    async fn did_save(&self, params: DidSaveTextDocumentParams) {
        crate::lsp::document_sync::did_save(self, params).await;
    }

    async fn did_close(&self, params: DidCloseTextDocumentParams) {
        crate::lsp::document_sync::did_close(self, params).await;
    }

    async fn did_change_watched_files(&self, params: DidChangeWatchedFilesParams) {
        crate::lsp::document_sync::did_change_watched_files(self, params).await;
    }

    async fn semantic_tokens_full(
        &self,
        params: SemanticTokensParams,
    ) -> Result<Option<SemanticTokensResult>> {
        let _guard = self.processing_guard();
        let uri = params.text_document.uri.to_string();

        // YAML localization files get their own line-based semantic tokens
        if uri.ends_with(".yml") {
            return if let Some(view) = self.doc_view(&uri) {
                Ok(Some(semantic_tokens::loc_semantic_tokens(view.text())))
            } else {
                Ok(None)
            };
        }

        // CSV map files (definition.csv, adjacencies.csv) get positional tokens
        if uri.ends_with(".csv") {
            return if let Some(view) = self.doc_view(&uri) {
                Ok(semantic_tokens::csv_semantic_tokens(view.text()))
            } else {
                Ok(None)
            };
        }

        // Script files — use a fresh AST that matches the current document
        // content, not a cached one that might be stale during the did_change
        // debounce window.
        match self.get_or_parse_ast(&uri).await {
            Some((script, _)) => {
                let ctx = self
                    .build_semantic_token_context()
                    .with_file_categories(self.file_category_names(&uri));
                Ok(Some(semantic_tokens::get_semantic_tokens(&script, &ctx)))
            }
            _ => Ok(None),
        }
    }

    async fn semantic_tokens_range(
        &self,
        params: SemanticTokensRangeParams,
    ) -> Result<Option<SemanticTokensRangeResult>> {
        let _guard = self.processing_guard();
        let uri = params.text_document.uri.to_string();
        let range = params.range;

        // YAML localization files
        if uri.ends_with(".yml") {
            return if let Some(view) = self.doc_view(&uri) {
                let result = semantic_tokens::loc_semantic_tokens_range(view.text(), &range);
                Ok(Some(filter_semantic_tokens_by_range(result, &range)))
            } else {
                Ok(None)
            };
        }

        // CSV map files
        if uri.ends_with(".csv") {
            return if let Some(view) = self.doc_view(&uri) {
                match semantic_tokens::csv_semantic_tokens_range(view.text(), &range) {
                    Some(result) => Ok(Some(filter_semantic_tokens_by_range(result, &range))),
                    None => Ok(None),
                }
            } else {
                Ok(None)
            };
        }

        // Script files — use range-aware AST walking with a fresh AST
        match self.get_or_parse_ast(&uri).await {
            Some((script, _)) => {
                let ctx = self
                    .build_semantic_token_context()
                    .with_file_categories(self.file_category_names(&uri));
                let result = semantic_tokens::get_semantic_tokens_range(&script, &ctx, &range);
                match result {
                    SemanticTokensResult::Tokens(t) => {
                        Ok(Some(SemanticTokensRangeResult::Tokens(t)))
                    }
                    _ => Ok(None),
                }
            }
            _ => Ok(None),
        }
    }

    /// Inlay hints: the implicit `GFX_idea_` prefix on idea pictures, the
    /// resolved localization text (or `missing loc`) after loc-key values,
    /// file-local `@name` constant values, and the English reference text in
    /// non-English localization files. Each provider has its own setting.
    async fn inlay_hint(&self, params: InlayHintParams) -> Result<Option<Vec<InlayHint>>> {
        let _guard = self.processing_guard();
        let uri = params.text_document.uri.to_string();
        if uri.ends_with(".yml") {
            if !self.config.inlay_hint_translation_reference() {
                return Ok(None);
            }
            let Some(view) = self.doc_view(&uri) else {
                return Ok(None);
            };
            let color_map = crate::utils::loc_preview::build_color_map(&self.scanner_data);
            let hints = crate::lsp::inlay_hint_handler::translation_reference_hints(
                view.text(),
                &self.scanner_data.localization,
                Some(&color_map),
                &params.range,
            );
            return Ok((!hints.is_empty()).then_some(hints));
        }
        let Some(view) = self.doc_view(&uri) else {
            return Ok(None);
        };
        if view.kind() == DocKind::LineData {
            return Ok(None);
        }
        let Some((script, _)) = self.get_or_parse_ast(&uri).await else {
            return Ok(None);
        };
        let uri_lower = uri.to_ascii_lowercase();
        // Artifact files use `name`/`text` for sprites and widgets rather than
        // loc keys; scripted_localisation uses `name`/`text` for defined_text
        // identifiers. Both match the HOM005 gates.
        let is_artifact_file = uri_lower.ends_with(".gfx")
            || uri_lower.ends_with(".gui")
            || uri_lower.ends_with(".asset");
        let is_scripted_localisation = uri_lower.contains("/common/scripted_localisation/");
        let mut hints = Vec::new();
        if self.config.inlay_hint_idea_picture_prefix()
            && self
                .file_category_names(&uri)
                .iter()
                .any(|c| c.eq_ignore_ascii_case("Ideas"))
        {
            hints.extend(crate::lsp::inlay_hint_handler::idea_picture_prefix_hints(
                &script,
                &params.range,
            ));
        }
        let previews = self.config.inlay_hint_localization_previews();
        let missing = self.config.inlay_hint_missing_localization();
        if !is_artifact_file && (previews || missing) {
            // The rendered tooltip needs the colour map the hover uses; build
            // it only when previews (not just missing-loc labels) are enabled.
            let color_map =
                previews.then(|| crate::utils::loc_preview::build_color_map(&self.scanner_data));
            hints.extend(crate::lsp::inlay_hint_handler::localization_hints(
                &script,
                &self.scanner_data.localization,
                color_map.as_ref(),
                &params.range,
                previews,
                missing,
                is_scripted_localisation,
            ));
        }
        if self.config.inlay_hint_constant_values() {
            hints.extend(crate::lsp::inlay_hint_handler::constant_value_hints(
                &script,
                &params.range,
            ));
        }
        crate::lsp::inlay_hint_handler::sort_hints(&mut hints);
        Ok((!hints.is_empty()).then_some(hints))
    }

    /// Folding ranges from the live buffer text: brace blocks, comment runs,
    /// `###` sections and localization language bodies. No AST: the parser
    /// drops comments inside blocks and the AST cache can lag behind the
    /// did_change debounce.
    async fn folding_range(&self, params: FoldingRangeParams) -> Result<Option<Vec<FoldingRange>>> {
        let _guard = self.processing_guard();
        let uri = params.text_document.uri.to_string();
        let Some(view) = self.doc_view(&uri) else {
            return Ok(None);
        };
        let text = view.text();
        let ranges = match view.kind() {
            DocKind::Loc => folding_range_handler::loc_folding_ranges(text),
            DocKind::LineData => folding_range_handler::line_folding_ranges(text),
            DocKind::Script => folding_range_handler::script_folding_ranges(text),
        };
        Ok(Some(ranges))
    }

    /// Selection-range ladder for Expand Selection.
    ///
    /// Script files combine the fresh AST (statements, block interiors, quoted
    /// strings) with a lexical pass for comments and brace interiors;
    /// localization and line-data files use their line grammars. Every chain
    /// starts at the cursor and ends at the whole document.
    async fn selection_range(
        &self,
        params: SelectionRangeParams,
    ) -> Result<Option<Vec<SelectionRange>>> {
        let _guard = self.processing_guard();
        let uri = params.text_document.uri.to_string();
        let positions = params.positions;
        let Some(view) = self.doc_view(&uri) else {
            return Ok(None);
        };
        match view.kind() {
            DocKind::Loc => Ok(Some(selection_range_handler::loc_selection_ranges(
                view.text(),
                &positions,
            ))),
            DocKind::LineData => Ok(Some(selection_range_handler::line_selection_ranges(
                view.text(),
                &positions,
            ))),
            DocKind::Script => match self.get_or_parse_ast(&uri).await {
                Some((script, _)) => Ok(Some(selection_range_handler::script_selection_ranges(
                    &script, &positions,
                ))),
                None => Ok(None),
            },
        }
    }

    async fn document_color(&self, params: DocumentColorParams) -> Result<Vec<ColorInformation>> {
        let _guard = self.processing_guard();
        let uri = params.text_document.uri.to_string();
        if let Some((script, _)) = self.ensure_ast_cached(&uri) {
            return Ok(find_colors(&script));
        }
        Ok(vec![])
    }

    async fn color_presentation(
        &self,
        params: ColorPresentationParams,
    ) -> Result<Vec<ColorPresentation>> {
        let _guard = self.processing_guard();
        // Determine if this is a color_ui field by checking the document context
        let uri = params.text_document.uri.to_string();
        let is_ui = match self.documents.get(&uri) {
            Some(content) => {
                // Simple heuristic: check if "color_ui" appears near the color range
                // This is a basic implementation - could be improved with AST analysis
                content.contains("color_ui")
            }
            _ => false,
        };

        // Get color modifiers from defines
        let defines = self.scanner_data.defines();
        let modifiers = enhanced_color::ColorModifiers::from_defines(&defines);

        // Generate presentations for both RGB and HSV formats
        Ok(enhanced_color::generate_color_presentations(
            &params.color,
            params.range,
            is_ui,
            &modifiers,
        ))
    }

    async fn formatting(&self, params: DocumentFormattingParams) -> Result<Option<Vec<TextEdit>>> {
        let _guard = self.processing_guard();
        let uri = params.text_document.uri.to_string();
        if let Some(content) = self.documents.get(&uri) {
            if uri.ends_with(".yml") {
                let cosmetic_indent = self.config.cosmetic_loc_indent();
                let formatted = loc_parser::format_loc_file(&content, cosmetic_indent);
                let full_range = Range {
                    start: Position {
                        line: 0,
                        character: 0,
                    },
                    end: Position {
                        line: content.lines().count() as u32,
                        character: content.lines().last().unwrap_or("").len() as u32,
                    },
                };
                return Ok(Some(vec![TextEdit {
                    range: full_range,
                    new_text: formatted,
                }]));
            } else if uri.ends_with(".csv") {
                let formatted = csv_parser::format_csv(&content, ';');
                let full_range = Range {
                    start: Position {
                        line: 0,
                        character: 0,
                    },
                    end: Position {
                        line: content.lines().count() as u32,
                        character: content.lines().last().unwrap_or("").len() as u32,
                    },
                };
                return Ok(Some(vec![TextEdit {
                    range: full_range,
                    new_text: formatted,
                }]));
            } else if uri.ends_with(".txt")
                && self.config.script_formatting_enabled()
                && !crate::document::is_line_data_uri(&uri, &self.map_config_for_uri(&uri))
            {
                if let Some(formatted) = crate::parser::script_formatter::format_script(&content) {
                    if formatted != **content {
                        let full_range = Range {
                            start: Position {
                                line: 0,
                                character: 0,
                            },
                            end: Position {
                                line: content.lines().count() as u32,
                                character: content.lines().last().unwrap_or("").len() as u32,
                            },
                        };
                        return Ok(Some(vec![TextEdit {
                            range: full_range,
                            new_text: formatted,
                        }]));
                    }
                }
                return Ok(None);
            }
        }
        Ok(None)
    }

    async fn hover(&self, params: HoverParams) -> Result<Option<Hover>> {
        let _guard = self.processing_guard();
        self.handle_hover(params).await
    }

    async fn completion(&self, params: CompletionParams) -> Result<Option<CompletionResponse>> {
        let _guard = self.processing_guard();
        self.handle_completion(params).await
    }

    async fn goto_definition(
        &self,
        params: GotoDefinitionParams,
    ) -> Result<Option<GotoDefinitionResponse>> {
        let _guard = self.processing_guard();
        let uri = params
            .text_document_position_params
            .text_document
            .uri
            .to_string();
        let position = params.text_document_position_params.position;

        if let Some(content) = self.documents.get(&uri) {
            let mapper = RangeMapper::new(&content);

            // Find the identifier under the cursor. For script files, keep the
            // full tuple: for `state = 422` the identifier reported by
            // `find_identifier_at` is the *key text* ("state") and the actual
            // number lives in `assigned_value` — the string-keyed
            // `find_definition` can never resolve u32-keyed entities from it.
            let (identifier, assigned_value, context_key) = if uri.ends_with(".yml") {
                (find_identifier_in_loc(&content, position), None, None)
            } else {
                let (script, _) = self.ensure_ast_cached(&uri).unwrap_or_else(|| {
                    let (s, e) = parser::parse_script(&content);
                    (Arc::new(s), e)
                });
                let mut scope_stack = scope::ScopeStack::new(scope::initial_scope_for_uri(&uri));
                let sctx = scope::ScopeCtx::new(
                    &uri,
                    Some(&self.scanner_data.event_targets),
                    Some(&self.scanner_data.characters),
                    Some(&self.scanner_data.achievements),
                    Some(&self.scanner_data.variables),
                )
                .with_unit_types(Some(&self.scanner_data.unit_types))
                .with_arrays(Some(&self.scanner_data.arrays));
                match find_identifier_at(&script, position, &mut scope_stack, &sctx) {
                    Some((id, _, assigned_value, context_key)) => {
                        (Some(id), assigned_value, context_key)
                    }
                    None => (None, None, None),
                }
            };

            if let Some(identifier) = identifier {
                let lookup = entity_lookup::EntityLookup::new(&self.scanner_data);
                let mut locations = lookup.find_definition(&identifier);
                // Numeric references (`state = 422`, `strategic_region = 12`)
                // are keyed by u32, so the string lookup above can never match
                // them. Resolve via the number at the cursor, guarded by the
                // same key/context checks the hover uses (a bare number in an
                // unrelated key must not jump to a state of the same id).
                if locations.is_empty()
                    && let Some(ast::Value::Number(n)) = &assigned_value
                {
                    locations.extend(lookup.find_numeric_definition(
                        *n as u32,
                        &identifier,
                        context_key.as_deref(),
                    ));
                }
                if !locations.is_empty() {
                    let lsp_locations: Vec<Location> = locations
                        .iter()
                        .map(|loc| {
                            // The definition lives in ANOTHER file (states,
                            // regions, events, ...) whose byte range must be
                            // mapped with THAT file's content so UTF-16 columns
                            // are correct there (`loc.path` is a raw path, not a
                            // URI, so the `documents` map won't match it). Go
                            // to disk — go-to-definition is user-triggered and
                            // single-shot, so the read is cheap.
                            let target_text = std::fs::read_to_string(loc.path.as_ref()).ok();
                            let target_mapper = target_text
                                .map(|t| RangeMapper::new(&t))
                                .unwrap_or_else(|| mapper.clone());
                            ast_range_to_lsp_location(&loc.range, &loc.path, &target_mapper)
                        })
                        .collect();
                    return Ok(Some(GotoDefinitionResponse::Array(lsp_locations)));
                }
            }
        }
        Ok(None)
    }

    async fn references(&self, params: ReferenceParams) -> Result<Option<Vec<Location>>> {
        let _guard = self.processing_guard();
        let uri = params.text_document_position.text_document.uri.to_string();
        let position = params.text_document_position.position;

        if let Some((script, _)) = self.ensure_ast_cached(&uri) {
            let mut scope_stack = scope::ScopeStack::new(scope::initial_scope_for_uri(&uri));
            let sctx = scope::ScopeCtx::new(
                &uri,
                Some(&self.scanner_data.event_targets),
                Some(&self.scanner_data.characters),
                Some(&self.scanner_data.achievements),
                Some(&self.scanner_data.variables),
            )
            .with_unit_types(Some(&self.scanner_data.unit_types))
            .with_arrays(Some(&self.scanner_data.arrays));
            if let Some((identifier, _, _, _)) =
                find_identifier_at(&script, position, &mut scope_stack, &sctx)
            {
                let mut locations = Vec::new();

                // Search in the workspace folder(s) and the game path — never the
                // CWD (see `client_workspace_roots` docs in backend.rs).
                let mut roots: Vec<std::path::PathBuf> =
                    self.client_workspace_roots.load().as_ref().clone();
                let gp = self.config.game_path();
                if let Some(ref path) = gp {
                    roots.push(std::path::PathBuf::from(path));
                }

                for root in roots {
                    self.find_references_in_root(&root, &identifier, &mut locations)
                        .await;
                }

                if !locations.is_empty() {
                    return Ok(Some(locations));
                }
            }
        }
        Ok(None)
    }

    /// Document highlights for the symbol under the cursor. Script files use
    /// the fresh AST (keys and tags as WRITE, comparison keys and values as
    /// READ, literals as TEXT) with a lexical fallback for comments and
    /// unparsed regions; localization files match keys and `$refs$`; line data
    /// matches identical tokens.
    async fn document_highlight(
        &self,
        params: DocumentHighlightParams,
    ) -> Result<Option<Vec<DocumentHighlight>>> {
        let _guard = self.processing_guard();
        let position_params = params.text_document_position_params;
        let uri = position_params.text_document.uri.to_string();
        let position = position_params.position;
        let Some(view) = self.doc_view(&uri) else {
            return Ok(None);
        };
        match view.kind() {
            DocKind::Loc => Ok(document_highlight_handler::loc_highlights(
                view.text(),
                position,
            )),
            DocKind::LineData => Ok(document_highlight_handler::line_highlights(
                view.text(),
                position,
            )),
            DocKind::Script => match self.get_or_parse_ast(&uri).await {
                Some((script, _)) => Ok(document_highlight_handler::script_highlights(
                    &script, position,
                )),
                None => Ok(None),
            },
        }
    }

    /// Document links: localization keys in script values and `$KEY$`
    /// placeholders, sprite references, and texture paths that resolve to
    /// files on disk. `resolve_provider` is false, so every link carries its
    /// final target.
    async fn document_link(&self, params: DocumentLinkParams) -> Result<Option<Vec<DocumentLink>>> {
        let _guard = self.processing_guard();
        let uri = params.text_document.uri.to_string();
        let Some(view) = self.doc_view(&uri) else {
            return Ok(None);
        };
        if view.kind() == DocKind::LineData {
            return Ok(None);
        }
        let roots: Vec<std::path::PathBuf> = self.workspace_roots.load().as_ref().clone();
        let current_path: Option<std::path::PathBuf> = uri
            .parse::<Uri>()
            .ok()
            .and_then(|parsed| parsed.to_file_path().map(|p| p.into_owned()))
            .map(|p| p.canonicalize().unwrap_or(p));
        if view.kind() == DocKind::Loc {
            let index = document_link_handler::LinkIndex {
                localization: &self.scanner_data.localization,
                sprites: &self.scanner_data.sprites,
                roots: &roots,
                current_path: current_path.as_deref(),
            };
            let links = document_link_handler::loc_links(view.text(), &index);
            return Ok(links);
        }
        match self.get_or_parse_ast(&uri).await {
            Some((script, _)) => {
                let index = document_link_handler::LinkIndex {
                    localization: &self.scanner_data.localization,
                    sprites: &self.scanner_data.sprites,
                    roots: &roots,
                    current_path: current_path.as_deref(),
                };
                Ok(document_link_handler::script_links(&script, &index))
            }
            None => Ok(None),
        }
    }

    /// Signature help for documented script blocks: inside a block whose key
    /// names a documented effect, trigger or definition, list its documented
    /// parameters and highlight the one on the cursor line.
    async fn signature_help(&self, params: SignatureHelpParams) -> Result<Option<SignatureHelp>> {
        let _guard = self.processing_guard();
        let position_params = params.text_document_position_params;
        let uri = position_params.text_document.uri.to_string();
        let position = position_params.position;
        let Some(view) = self.doc_view(&uri) else {
            return Ok(None);
        };
        if view.kind() != DocKind::Script {
            return Ok(None);
        }
        let Some((script, _)) = self.get_or_parse_ast(&uri).await else {
            return Ok(None);
        };
        let file_cats = self.file_category_names(&uri);
        Ok(signature_help_handler::signature_help(
            &script, position, &file_cats,
        ))
    }

    async fn code_action(&self, params: CodeActionParams) -> Result<Option<CodeActionResponse>> {
        let _guard = self.processing_guard();
        self.handle_code_action(params).await
    }

    async fn execute_command(&self, params: ExecuteCommandParams) -> Result<Option<LSPAny>> {
        if params.command == "hoi4/getEventGraph" {
            let events_map: std::collections::HashMap<
                String,
                crate::scanner::event_scanner::Event,
            > = self
                .scanner_data
                .events
                .iter()
                .map(|e| (e.key().to_string(), e.value().resolve().clone()))
                .collect();
            let json = serde_json::to_value(&events_map).unwrap();
            return Ok(Some(json));
        } else if params.command == "hoi4/getMemoryUsage" {
            let Ok(pid) = sysinfo::get_current_pid() else {
                return Ok(None);
            };
            let mut guard = self.system_info.lock().unwrap();
            // `None` only where the platform refused to initialise sysinfo.
            let Some(sys) = guard.as_mut() else {
                return Ok(None);
            };
            sys.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
            if let Some(process) = sys.process(pid) {
                let memory = process.memory();
                let pending = self.pending_tasks.load(Ordering::Relaxed);
                let json = serde_json::json!({
                    "memoryUsedBytes": memory,
                    "pendingTasks": pending
                });
                return Ok(Some(json));
            }
            return Ok(None);
        } else if params.command == "hoi4/getColorCodes" {
            let color_codes = self.color_codes_map();
            let json = serde_json::to_value(&color_codes).unwrap();
            return Ok(Some(json));
        } else if params.command == "hoi4/refreshErrorLog" {
            self.refresh_error_log().await;
            return Ok(Some(serde_json::json!({ "ok": true })));
        } else if params.command == "hoi4/explainDiagnostic" {
            let code = params
                .arguments
                .first()
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let Some(entry) = crate::data::diagnostic_explanations::explain(code) else {
                return Ok(Some(serde_json::json!({
                    "code": code,
                    "description": "No description is available for this code.",
                })));
            };
            return Ok(Some(serde_json::json!({
                "code": entry.code,
                "constant": entry.constant,
                "severity": entry.severity,
                "description": entry.description,
            })));
        }
        Ok(None)
    }

    async fn document_symbol(
        &self,
        params: DocumentSymbolParams,
    ) -> Result<Option<DocumentSymbolResponse>> {
        let _guard = self.processing_guard();
        let uri = params.text_document.uri.as_str();

        if let Some((script, _)) = self.ensure_ast_cached(uri) {
            let symbols =
                document_symbols::generate_document_symbols(&script.entries, &script.source);
            return Ok(Some(DocumentSymbolResponse::Nested(symbols)));
        }
        Ok(None)
    }

    async fn symbol(
        &self,
        params: WorkspaceSymbolParams,
    ) -> Result<Option<WorkspaceSymbolResponse>> {
        let _guard = self.processing_guard();
        let symbols =
            workspace_symbols::generate_workspace_symbols(&params.query, &self.scanner_data).await;

        Ok(Some(WorkspaceSymbolResponse::Flat(symbols)))
    }

    async fn prepare_call_hierarchy(
        &self,
        params: CallHierarchyPrepareParams,
    ) -> Result<Option<Vec<CallHierarchyItem>>> {
        let _guard = self.processing_guard();
        let uri = params
            .text_document_position_params
            .text_document
            .uri
            .as_str();
        let position = params.text_document_position_params.position;

        // Pass the open document's content so the UTF-16 → byte position
        // conversion matches what the client is showing (disk fallback inside
        // for unopened files).
        let content = self.documents.get(uri).map(|c| c.value().clone());
        let item = call_hierarchy::prepare_call_hierarchy(
            uri,
            position,
            &self.scanner_data,
            content.as_ref().map(|c| c.as_str()),
        )
        .await;

        Ok(item.map(|i| vec![i]))
    }

    async fn incoming_calls(
        &self,
        params: CallHierarchyIncomingCallsParams,
    ) -> Result<Option<Vec<CallHierarchyIncomingCall>>> {
        let _guard = self.processing_guard();
        let calls = call_hierarchy::get_incoming_calls(
            &params.item,
            &self.scanner_data,
            &self.document_asts,
        )
        .await;

        Ok(Some(calls))
    }

    async fn outgoing_calls(
        &self,
        params: CallHierarchyOutgoingCallsParams,
    ) -> Result<Option<Vec<CallHierarchyOutgoingCall>>> {
        let _guard = self.processing_guard();
        let calls = call_hierarchy::get_outgoing_calls(
            &params.item,
            &self.scanner_data,
            &self.document_asts,
        )
        .await;

        Ok(Some(calls))
    }

    async fn prepare_rename(
        &self,
        params: TextDocumentPositionParams,
    ) -> Result<Option<PrepareRenameResponse>> {
        let _guard = self.processing_guard();
        let uri = params.text_document.uri.as_str();
        let position = params.position;

        let result = rename::prepare_rename(uri, position, &self.scanner_data).await;

        Ok(result)
    }

    async fn rename(&self, params: RenameParams) -> Result<Option<WorkspaceEdit>> {
        let _guard = self.processing_guard();
        let uri = params.text_document_position.text_document.uri.as_str();
        let position = params.text_document_position.position;
        let new_name = &params.new_name;

        let files = &self.scanner_data.workspace_files;
        let result = rename::rename_symbol(
            uri,
            position,
            new_name,
            &self.scanner_data,
            &self.documents,
            &self.document_asts,
            files,
        )
        .await;

        Ok(result)
    }

    async fn shutdown(&self) -> Result<()> {
        Ok(())
    }
}

/// Post-filter a delta-encoded SemanticTokensResult by LSP line range.
/// Decodes the delta-encoded tokens, filters to only those within `range`,
/// and re-encodes with fresh delta positions.
fn filter_semantic_tokens_by_range(
    result: SemanticTokensResult,
    range: &Range,
) -> SemanticTokensRangeResult {
    match result {
        SemanticTokensResult::Tokens(tokens) => {
            // Decode delta-encoded tokens to absolute positions
            let mut absolute: Vec<(u32, u32, u32, u32)> = Vec::new();
            let mut last_line = 0u32;
            let mut last_start = 0u32;
            for st in &tokens.data {
                let line = last_line + st.delta_line;
                let col = if st.delta_line == 0 {
                    last_start + st.delta_start
                } else {
                    st.delta_start
                };
                absolute.push((line, col, st.length, st.token_type));
                last_line = line;
                last_start = col;
            }

            // Filter by line range
            absolute.retain(|(line, _, _, _)| *line >= range.start.line && *line <= range.end.line);

            // Re-delta-encode the filtered tokens
            let mut data = Vec::with_capacity(absolute.len());
            last_line = 0;
            last_start = 0;
            for (line, col, len, ttype) in absolute {
                let delta_line = line - last_line;
                let delta_col = if delta_line == 0 {
                    col - last_start
                } else {
                    col
                };
                data.push(SemanticToken {
                    delta_line,
                    delta_start: delta_col,
                    length: len,
                    token_type: ttype,
                    token_modifiers_bitset: 0,
                });
                last_line = line;
                last_start = col;
            }

            SemanticTokensRangeResult::Tokens(SemanticTokens {
                result_id: None,
                data,
            })
        }
        SemanticTokensResult::Partial(_) => SemanticTokensRangeResult::Tokens(SemanticTokens {
            result_id: None,
            data: vec![],
        }),
    }
}

/// Compile an ignore-pattern array from either `initialize` options or a live
/// `didChangeConfiguration` payload.
///
/// Both entry points go through the same compilation: the patterns are
/// filenames at least as often as they are regexes (`event (copy)` is a real
/// file name), so `escape_filename_chars` applies on every load. Keeping two
/// paths meant a pattern that worked at startup stopped working after a live
/// settings change.
pub(crate) fn compile_ignore_regexes(ignore_list: &[serde_json::Value]) -> Vec<regex::Regex> {
    ignore_list
        .iter()
        .filter_map(|val| val.as_str())
        .filter_map(|s| regex::Regex::new(&crate::utils::fs_util::escape_filename_chars(s)).ok())
        .collect()
}

#[cfg(test)]
mod ignore_regex_tests {
    use super::compile_ignore_regexes;

    #[test]
    fn filename_parens_match_literally_and_bad_patterns_are_skipped() {
        let patterns = compile_ignore_regexes(&[
            serde_json::json!("event (copy)"),
            serde_json::json!("*"),
            serde_json::json!(42),
        ]);
        assert_eq!(
            patterns.len(),
            1,
            "a dangling `*` and a non-string entry are skipped; `(copy)` stays valid"
        );
        assert!(patterns[0].is_match("/mod/events/event (copy).txt"));
        assert!(!patterns[0].is_match("/mod/events/event copy.txt"));
    }
}
