use std::sync::Arc;
use std::sync::atomic::Ordering;

use tokio_util::sync::CancellationToken;
use tower_lsp_server::LanguageServer;
use tower_lsp_server::jsonrpc::Result;
use tower_lsp_server::ls_types::*;

use crate::backend::Backend;
use crate::data::entity_lookup;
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

/// Outcome of the debounced document parse in `did_change`/`did_save` — either
/// a script AST (`.txt` etc.) or a localization parse (`.yml`, cached in
/// `document_locs` so hover and validation share one parse per file).
enum DocParse {
    Script(Arc<ast::Script>, Vec<(String, ast::Range)>),
    Loc(crate::parser::loc_parser::LocParseOutcome),
}

/// Server → client push of the scanned §-color-code map, sent after the
/// initial workspace scan completes. The client's old startup one-shot
/// `hoi4/getColorCodes` request raced this ~12s scan and almost always got an
/// empty map, leaving the loc decorator on wiki defaults forever.
struct ColorCodesNotification;

impl tower_lsp_server::ls_types::notification::Notification for ColorCodesNotification {
    type Params = std::collections::HashMap<String, String>;
    const METHOD: &'static str = "hoi4/colorCodes";
}

impl LanguageServer for Backend {
    async fn initialize(&self, params: InitializeParams) -> Result<InitializeResult> {
        // The workspace folders the client opened. Read here (and only here):
        // `initialized` needs them, and by then `params` is gone. The server must
        // NOT fall back to `.` — it is spawned with the extension host's CWD,
        // which is the user's home directory, not the folder they opened.
        let mut client_roots: Vec<std::path::PathBuf> = Vec::new();
        if let Some(folders) = params.workspace_folders.as_ref() {
            for folder in folders {
                if let Some(path) = folder.uri.to_file_path() {
                    client_roots.push(path.into_owned());
                }
            }
        }
        if client_roots.is_empty() {
            #[allow(deprecated)] // fallback for clients that predate workspaceFolders
            if let Some(uri) = params.root_uri.as_ref() {
                if let Some(path) = uri.to_file_path() {
                    client_roots.push(path.into_owned());
                }
            }
        }
        self.client_workspace_roots
            .store(std::sync::Arc::new(client_roots));

        if let Some(options) = params.initialization_options {
            if let Some(path) = options.get("gamePath").and_then(|v| v.as_str()) {
                if !path.is_empty() {
                    self.config.set_game_path(Some(path.to_string()));
                    let _gp = self.config.game_path();
                }
            }
            if let Some(ignore_list) = options.get("ignoreLocalization").and_then(|v| v.as_array())
            {
                let mut patterns = Vec::new();
                for val in ignore_list {
                    if let Some(s) = val.as_str() {
                        if let Ok(re) =
                            regex::Regex::new(&crate::utils::fs_util::escape_filename_chars(s))
                        {
                            patterns.push(re);
                        }
                    }
                }
                self.config.set_ignored_loc_regex(patterns);
                let _ig = self.config.ignored_loc_regex();
            }
            if let Some(ignore_list) = options.get("ignoreFiles").and_then(|v| v.as_array()) {
                let mut patterns = Vec::new();
                for val in ignore_list {
                    if let Some(s) = val.as_str() {
                        if let Ok(re) =
                            regex::Regex::new(&crate::utils::fs_util::escape_filename_chars(s))
                        {
                            patterns.push(re);
                        }
                    }
                }
                self.config.set_ignored_files_regex(patterns);
                let _ig = self.config.ignored_files_regex();
            }
            if let Some(enabled) = options
                .get("workspaceScanEnabled")
                .and_then(|v| v.as_bool())
            {
                self.config.set_workspace_scan_enabled(enabled);
                let _ws = self.config.workspace_scan_enabled();
            }
            if let Some(enabled) = options.get("stylingEnabled").and_then(|v| v.as_bool()) {
                self.config.set_styling_enabled(enabled);
                let _st = self.config.styling_enabled();
            }
            if let Some(enabled) = options.get("cosmeticLocIndent").and_then(|v| v.as_bool()) {
                self.config.set_cosmetic_loc_indent(enabled);
                let _ci = self.config.cosmetic_loc_indent();
            }
            if let Some(enabled) = options
                .get("scopeValidationEnabled")
                .and_then(|v| v.as_bool())
            {
                self.config.set_scope_validation_enabled(enabled);
            }
            if let Some(level_str) = options.get("logLevel").and_then(|v| v.as_str()) {
                // Read at startup, not just on change: without this the server
                // ran at the default INFO until the user re-picked the setting
                // live, so a configured `debug`/`trace` never applied to the
                // workspace scan — the noisiest, most useful part to trace.
                self.config
                    .set_log_level(crate::log_level::LogLevel::from_setting(level_str));
            }
            if let Some(enabled) = options
                .get("inlayHintsIdeaPicturePrefix")
                .and_then(|v| v.as_bool())
            {
                self.config.set_inlay_hint_idea_picture_prefix(enabled);
            }
            if let Some(enabled) = options
                .get("inlayHintsLocalizationPreviews")
                .and_then(|v| v.as_bool())
            {
                self.config.set_inlay_hint_localization_previews(enabled);
            }
            if let Some(enabled) = options
                .get("inlayHintsMissingLocalization")
                .and_then(|v| v.as_bool())
            {
                self.config.set_inlay_hint_missing_localization(enabled);
            }
            if let Some(enabled) = options
                .get("inlayHintsConstantValues")
                .and_then(|v| v.as_bool())
            {
                self.config.set_inlay_hint_constant_values(enabled);
            }
            if let Some(enabled) = options
                .get("inlayHintsTranslationReference")
                .and_then(|v| v.as_bool())
            {
                self.config.set_inlay_hint_translation_reference(enabled);
            }
            if let Some(dep_paths) = options.get("dependencyModPaths").and_then(|v| v.as_array()) {
                let mut paths = Vec::new();
                for val in dep_paths {
                    if let Some(s) = val.as_str() {
                        if !s.is_empty() {
                            paths.push(s.to_string());
                        }
                    }
                }
                self.config.set_dependency_mod_paths(paths);
                let _dp = self.config.dependency_mod_paths();
            }
            if let Some(path) = options.get("modRegistryPath").and_then(|v| v.as_str()) {
                if !path.is_empty() {
                    self.config.set_mod_registry_path(Some(path.to_string()));
                    let _mrp = self.config.mod_registry_path();
                }
            }
        }
        Ok(InitializeResult {
            capabilities: ServerCapabilities {
                text_document_sync: Some(TextDocumentSyncCapability::Kind(
                    TextDocumentSyncKind::FULL,
                )),
                hover_provider: Some(HoverProviderCapability::Simple(true)),
                definition_provider: Some(OneOf::Left(true)),
                references_provider: Some(OneOf::Left(true)),
                code_action_provider: Some(CodeActionProviderCapability::Simple(true)),
                semantic_tokens_provider: Some(
                    SemanticTokensServerCapabilities::SemanticTokensOptions(
                        SemanticTokensOptions {
                            range: Some(true),
                            full: Some(SemanticTokensFullOptions::Bool(true)),
                            legend: SemanticTokensLegend {
                                token_types: vec![
                                    SemanticTokenType::KEYWORD,
                                    SemanticTokenType::VARIABLE,
                                    SemanticTokenType::STRING,
                                    SemanticTokenType::NUMBER,
                                    SemanticTokenType::OPERATOR,
                                    SemanticTokenType::COMMENT,
                                    SemanticTokenType::TYPE,
                                    SemanticTokenType::EVENT,
                                    SemanticTokenType::FUNCTION,
                                    SemanticTokenType::ENUM,
                                    SemanticTokenType::ENUM_MEMBER,
                                    SemanticTokenType::STRUCT,
                                    SemanticTokenType::CLASS,
                                    SemanticTokenType::PROPERTY,
                                    SemanticTokenType::from("escapeCharacter"),
                                    SemanticTokenType::from("parameter"),
                                    SemanticTokenType::from("boolean"),
                                    SemanticTokenType::from("metaScope"),
                                ],
                                token_modifiers: vec![],
                            },
                            ..Default::default()
                        },
                    ),
                ),
                color_provider: Some(ColorProviderCapability::Simple(true)),
                completion_provider: Some(CompletionOptions {
                    resolve_provider: None,
                    trigger_characters: Some(vec![
                        "=".to_string(),
                        "{".to_string(),
                        "[".to_string(),
                        ".".to_string(),
                    ]),
                    ..Default::default()
                }),
                document_formatting_provider: Some(OneOf::Left(true)),
                execute_command_provider: Some(ExecuteCommandOptions {
                    commands: vec![
                        "hoi4/getEventGraph".to_string(),
                        "hoi4/getMemoryUsage".to_string(),
                        "hoi4/getColorCodes".to_string(),
                    ],
                    ..Default::default()
                }),
                document_symbol_provider: Some(OneOf::Left(true)),
                document_highlight_provider: Some(OneOf::Left(true)),
                document_link_provider: Some(DocumentLinkOptions {
                    resolve_provider: Some(false),
                    work_done_progress_options: WorkDoneProgressOptions::default(),
                }),
                signature_help_provider: Some(SignatureHelpOptions {
                    trigger_characters: Some(vec!["{".to_string()]),
                    retrigger_characters: Some(vec!["=".to_string()]),
                    work_done_progress_options: WorkDoneProgressOptions::default(),
                }),
                workspace_symbol_provider: Some(OneOf::Left(true)),
                call_hierarchy_provider: Some(CallHierarchyServerCapability::Simple(true)),
                inlay_hint_provider: Some(OneOf::Left(true)),
                folding_range_provider: Some(FoldingRangeProviderCapability::Simple(true)),
                selection_range_provider: Some(SelectionRangeProviderCapability::Simple(true)),
                rename_provider: Some(OneOf::Right(RenameOptions {
                    prepare_provider: Some(true),
                    work_done_progress_options: WorkDoneProgressOptions::default(),
                })),
                ..Default::default()
            },
            // Reported back to the client so a bug report identifies which
            // server build is actually running. `env!` is resolved at compile
            // time from server/Cargo.toml, so this cannot drift from the
            // binary it is baked into — unlike a filename or a cache directory
            // name, both of which have lied about provenance before.
            server_info: Some(ServerInfo {
                name: "hom-lsp".to_string(),
                version: Some(env!("CARGO_PKG_VERSION").to_string()),
            }),
            ..Default::default()
        })
    }

    async fn initialized(&self, _: InitializedParams) {
        let _guard = self.processing_guard();
        self.client
            .log_message(MessageType::INFO, "server initialized!")
            .await;

        // Log current configuration
        self.client
            .log_message(
                MessageType::INFO,
                format!(
                    "Config: styling={}, workspace_scan={}, log_level={}, cosmetic_loc_indent={}, loc_ignore={:?}, files_ignore={:?}",
                    if self.config.styling_enabled() { "on" } else { "off" },
                    if self.config.workspace_scan_enabled() { "on" } else { "off" },
                    self.config.log_level().prefix(),
                    if self.config.cosmetic_loc_indent() { "on" } else { "off" },
                    self.config.ignored_loc_regex().iter().map(|r| r.as_str()).collect::<Vec<_>>(),
                    self.config.ignored_files_regex().iter().map(|r| r.as_str()).collect::<Vec<_>>(),
                ),
            )
            .await;

        // Workspace folders the user opened, captured in `initialize` from the
        // client's `workspaceFolders`. Every "workspace root" use below reads
        // this instead of the process CWD (see the field docs in backend.rs).
        let client_roots: Vec<std::path::PathBuf> =
            self.client_workspace_roots.load().as_ref().clone();

        // Build the VFS root stack: game path (lowest priority) → dependency
        // mods → workspace (highest priority). The scan_dashmap_layered! macro
        // iterates roots in order, pushing each root's entries into LayeredValue
        // so that later roots override earlier ones.
        let mut roots: Vec<std::path::PathBuf> = Vec::new();

        // 1. Game path (vanilla files, lowest priority)
        let gp = self.config.game_path();
        let game_path_configured = gp.is_some();
        if let Some(ref path) = gp {
            roots.push(std::path::PathBuf::from(path));
            self.client
                .log_message(MessageType::INFO, format!("Using HOI4 game path: {}", path))
                .await;
        }

        // 2. Auto-discover dependency mods via the Paradox mod registry.
        //
        //    Only engages when the user has configured `hoi4.gamePath` — no
        //    game path means no vanilla HOI4 reference, so dependency mods
        //    wouldn't be meaningful either.
        //
        //    Registry path resolution order:
        //      a) User-configured `hoi4.modRegistryPath` setting
        //      b) OS default (`~/.local/share/...`, `~/Documents/...`)
        //      c) None → no auto-discovery
        //
        //    If the registry exists we parse `descriptor.mod` from the workspace
        //    for `dependencies = { ... }`, then resolve each dependency name
        //    to a mod directory via `.mod` files in the registry.
        //
        // 3. Explicit `hoi4.modPaths` paths — these are inserted AFTER the
        //    auto-discovered ones, so they take higher priority (but the
        //    workspace root always wins).
        // -----------------------------------------------------------------

        if !game_path_configured {
            self.client
                .log_message(
                    MessageType::LOG,
                    "Game path not configured — skipping auto-discovery of dependency mods",
                )
                .await;
        }

        // Parse replace_path directives from the workspace descriptor.mod.
        // Total-conversion mods declare replace_path to wipe entire subdirectories
        // from lower-priority layers (vanilla game path and dependency mods).
        let mut replace_paths: Vec<String> = Vec::new();

        if game_path_configured {
            let registry_path = self.config.mod_registry_path().or_else(|| {
                crate::utils::mod_registry::default_mod_registry_path()
                    .map(|p| p.to_string_lossy().to_string())
            });

            match registry_path {
                Some(ref reg) => {
                    let reg_path = std::path::Path::new(reg);
                    self.client
                        .log_message(
                            MessageType::INFO,
                            format!("Using Paradox mod registry: {}", reg),
                        )
                        .await;

                    // Read the workspace descriptor.mod to find declared dependencies
                    // and replace_path directives. It lives in the workspace folder
                    // the user opened — resolved against that root, never against
                    // the server CWD (which is the extension host's, i.e. $HOME).
                    let descriptor_path = client_roots
                        .iter()
                        .map(|root| root.join("descriptor.mod"))
                        .find(|path| path.exists());
                    if let Some(descriptor_path) = descriptor_path.as_ref() {
                        match std::fs::read_to_string(descriptor_path) {
                            Ok(content) => {
                                // Parse replace_path declarations first — these must be
                                // available when the overlay is built, regardless of
                                // whether any dependencies were found.
                                replace_paths =
                                    crate::utils::mod_registry::parse_replace_paths(&content);
                                if !replace_paths.is_empty() {
                                    self.client
                                        .log_message(
                                            MessageType::INFO,
                                            format!(
                                                "Workspace mod declares replace_path: {:?}",
                                                replace_paths
                                            ),
                                        )
                                        .await;
                                }

                                let dep_names =
                                    crate::utils::mod_registry::parse_dependencies(&content);
                                if !dep_names.is_empty() {
                                    let resolved =
                                        crate::utils::mod_registry::resolve_dependency_paths(
                                            reg_path, &dep_names,
                                        );
                                    for resolved_path in &resolved {
                                        roots.push(resolved_path.clone());
                                        self.client
                                            .log_message(
                                                MessageType::INFO,
                                                format!(
                                                    "Resolved dependency mod: {}",
                                                    resolved_path.display()
                                                ),
                                            )
                                            .await;
                                    }
                                    self.client
                                        .log_message(
                                            MessageType::INFO,
                                            format!(
                                                "Resolved {}/{} dependency mods from workspace descriptor.mod",
                                                resolved.len(),
                                                dep_names.len(),
                                            ),
                                        )
                                        .await;
                                } else {
                                    self.client
                                        .log_message(
                                            MessageType::INFO,
                                            "No dependencies found in workspace descriptor.mod",
                                        )
                                        .await;
                                }
                            }
                            Err(e) => {
                                self.client
                                    .log_message(
                                        MessageType::WARNING,
                                        format!("Failed to read descriptor.mod: {}", e),
                                    )
                                    .await;
                            }
                        }
                    } else {
                        self.client
                            .log_message(
                                MessageType::LOG,
                                "No descriptor.mod found in workspace — skipping dependency resolution",
                            )
                            .await;
                    }
                }
                None => {
                    // Game path is configured but we couldn't find a mod registry
                    self.client
                        .show_message(
                            MessageType::WARNING,
                            "Hearts of Modding: could not find the Paradox Interactive mod registry folder. \
                             Dependency mods from descriptor.mod won't be resolved. \
                             Set hoi4.modRegistryPath in settings to point to the correct location, \
                             or add paths manually via hoi4.modPaths."
                        )
                        .await;
                    self.client
                        .log_message(
                            MessageType::WARNING,
                            "Mod registry not found. Set hoi4.modRegistryPath or add paths via hoi4.modPaths.",
                        )
                        .await;
                }
            }
        }

        // 4. Explicit dependency mod paths (higher priority than auto-discovered)
        let dep_paths = self.config.dependency_mod_paths();
        for dep_path in dep_paths {
            let path_buf = std::path::PathBuf::from(&dep_path);
            if path_buf.exists() {
                roots.push(path_buf);
                self.client
                    .log_message(
                        MessageType::INFO,
                        format!("Using explicit dependency mod path: {}", dep_path),
                    )
                    .await;
            } else {
                self.client
                    .log_message(
                        MessageType::WARNING,
                        format!("Explicit dependency mod path does not exist: {}", dep_path),
                    )
                    .await;
            }
        }

        // 5. Workspace folder(s) the user opened (active mod, highest priority)
        //
        // These come from the client's `workspaceFolders` (captured in
        // `initialize`) — NOT from `.`. The server's CWD is the extension host's
        // CWD, which is `$HOME` for a normally-launched VS Code; walking `.`
        // therefore walked the entire home directory (and, through a Wine
        // bottle's `dosdevices/z: -> /` symlink, the whole filesystem) before
        // ever returning.
        //
        // If a workspace folder IS the HOI4 game installation directory we skip
        // it: the game path root (step 1) already covers those files, and
        // pushing it again would walk them twice through the overlay, giving
        // every entity an identical duplicate layer and false-positive
        // "everything is a duplicate of everything else" diagnostics.
        if client_roots.is_empty() {
            self.client
                .log_message(
                    MessageType::WARNING,
                    "No workspace folder was reported by the client — the workspace \
                     root is not scanned. Open the mod folder in the editor so the \
                     server can index it.",
                )
                .await;
        }
        for ws_root in &client_roots {
            let same_as_game = gp.as_ref().is_some_and(|gp_path| {
                let ws = ws_root.canonicalize().unwrap_or_else(|_| ws_root.clone());
                let gp_real = std::path::Path::new(gp_path)
                    .canonicalize()
                    .unwrap_or_else(|_| std::path::PathBuf::from(gp_path));
                ws == gp_real
            });

            if same_as_game {
                self.client
                    .log_message(
                        MessageType::INFO,
                        "Workspace root is the configured HOI4 game installation path — \
                         skipping duplicate workspace root to avoid double-scanning.",
                    )
                    .await;
            } else {
                roots.push(ws_root.clone());
            }
        }

        // Store roots for texture file path resolution and other validation.
        // Canonicalize so every root is a real absolute path — per-URI lookups
        // (map config resolution, etc.) match document URIs against these roots.
        let stored_roots: Vec<std::path::PathBuf> = roots
            .iter()
            .map(|r| r.canonicalize().unwrap_or_else(|_| r.clone()))
            .collect();
        self.workspace_roots.store(Arc::new(stored_roots.clone()));
        // Priority order for retain_path! layer re-insertion (lowest first).
        crate::scanner::incremental_scanner::set_scan_roots(stored_roots);

        // Build file-level overlay for path-priority-based scanning.
        // Script files (events, ideas, focuses, etc.) use file-path-level override:
        // a mod file at the same relative path completely replaces the vanilla file.
        // Localization and defines still use key-level merge (LayeredValue).
        let overlay = crate::scanner::file_overlay::FileOverlay::build_script_only(
            &roots,
            &["txt", "yml", "asset", "gfx", "gui", "csv", "lua"],
            self.get_sync_filter(),
            &replace_paths,
        );

        let scan_start = std::time::Instant::now();
        tokio::join!(
            self.scan_localization(&roots), // merges by key — keeps root-based scanning
            self.load_assets(),             // no roots needed
            self.scan_scripted(&overlay),
            self.scan_ideologies(&overlay),
            self.scan_traits(&overlay),
            self.scan_sprites(&overlay),
            self.scan_ideas(&overlay),
            self.scan_characters(&overlay),
            self.scan_variables(&overlay),
            self.scan_provinces(&overlay),
            self.scan_states(&overlay),
            self.scan_logistics(&overlay),
            self.scan_map_objects(&overlay),
            self.scan_adjacencies(&overlay),
            self.scan_strategic_regions(&overlay),
            self.scan_terrains(&overlay),
            self.scan_modifiers(&overlay),
            self.scan_buildings(&overlay),
            self.scan_decisions(&overlay),
            self.scan_equipments(&overlay),
            self.scan_resources(&overlay),
            self.scan_state_categories(&overlay),
            self.scan_achievements(&overlay),
            self.scan_balance_of_powers(&overlay),
            self.scan_defines(&roots),
            self.scan_events(&overlay),
            self.scan_focuses(&overlay),
            self.scan_music(&overlay),
            self.scan_sounds(&overlay),
            self.scan_abilities(&overlay),
            self.scan_operations(&overlay),
            self.scan_operation_phases(&overlay),
            self.scan_operation_tokens(&overlay),
            self.scan_aces(&overlay),
            self.scan_ai_strategy_plans(&overlay),
            self.scan_ai_areas(&overlay),
            self.scan_continents(&overlay),
            self.scan_portraits(&overlay),
            self.scan_countries(&overlay),
            self.scan_tag_aliases(&overlay),
            self.scan_technologies(&overlay),
            self.scan_technology_tags(&overlay),
            self.scan_gfx(&overlay),
            self.scan_oobs(&overlay),
            self.scan_units(&overlay),
        );
        let scan_elapsed = scan_start.elapsed();
        self.client
            .log_message(
                MessageType::INFO,
                format!("All scanners completed in {:.1?}", scan_elapsed),
            )
            .await;

        // Rebuild reverse file-path indices so incremental updates are O(K) not O(N)
        self.scanner_data.rebuild_all_file_indices();
        // Update entity token context so semantic tokens reflect the freshly scanned entities
        self.update_entity_token_context();

        // Push scanned color codes to the client — the startup one-shot query
        // raced this scan and got an empty map, so without this push the loc
        // decorator kept wiki defaults. Sent after update_entity_token_context
        // so every color code the scan found is included.
        let color_codes = self.color_codes_map();
        self.client
            .send_notification::<ColorCodesNotification>(color_codes)
            .await;

        // Collect workspace file paths for rename operations
        // Use the workspace folder(s) — never the CWD, and never the game path
        if !client_roots.is_empty() {
            self.collect_workspace_files(&client_roots).await;
        }

        // Re-validate all open documents now that we have all data
        for entry in self.documents.iter() {
            if let Ok(uri) = entry.key().parse::<Uri>() {
                self.validate_document(uri).await;
            }
        }

        // Workspace-wide scan (per opened folder — never the CWD)
        if self.config.workspace_scan_enabled() {
            for root in &client_roots {
                self.validate_workspace(root).await;
            }
        }

        // Register file watchers so did_change_watched_files fires for
        // external file operations (Git branch switch, rename/delete via
        // VS Code file explorer, etc.)
        let watchers = vec![FileSystemWatcher {
            glob_pattern: GlobPattern::String("**/*.{txt,yml,asset,gfx,gui,csv,lua,mod}".into()),
            kind: Some(WatchKind::Create | WatchKind::Change | WatchKind::Delete),
        }];
        let registration = Registration {
            id: "hoi4-watched-files".to_string(),
            method: "workspace/didChangeWatchedFiles".to_string(),
            register_options: Some(
                serde_json::to_value(DidChangeWatchedFilesRegistrationOptions { watchers })
                    .unwrap_or_default(),
            ),
        };
        if let Err(e) = self.client.register_capability(vec![registration]).await {
            self.client
                .log_message(
                    MessageType::WARNING,
                    format!("Failed to register file watchers: {}", e),
                )
                .await;
        }
    }

    async fn did_change_configuration(&self, params: DidChangeConfigurationParams) {
        let _guard = self.processing_guard();
        let mut inlay_hints_changed = false;
        if let Some(settings) = params.settings.as_object() {
            if let Some(hoi4) = settings.get("hoi4").and_then(|v| v.as_object()) {
                if let Some(validator) = hoi4.get("validator").and_then(|v| v.as_object()) {
                    if let Some(ignore_list) = validator
                        .get("ignoreLocalization")
                        .and_then(|v| v.as_array())
                    {
                        let mut patterns = Vec::new();
                        for val in ignore_list {
                            if let Some(s) = val.as_str() {
                                if let Ok(re) = regex::Regex::new(s) {
                                    patterns.push(re);
                                }
                            }
                        }
                        self.config.set_ignored_loc_regex(patterns);
                        let _ig = self.config.ignored_loc_regex();
                    }
                    if let Some(ignore_list) =
                        validator.get("ignoreFiles").and_then(|v| v.as_array())
                    {
                        let mut patterns = Vec::new();
                        for val in ignore_list {
                            if let Some(s) = val.as_str() {
                                if let Ok(re) = regex::Regex::new(s) {
                                    patterns.push(re);
                                }
                            }
                        }
                        self.config.set_ignored_files_regex(patterns);
                        let _ig = self.config.ignored_files_regex();
                    }
                    if let Some(enabled) = validator
                        .get("scopeValidationEnabled")
                        .and_then(|v| v.as_bool())
                    {
                        // Live-toggle HOM004 scope validation. The client sends
                        // this in workspace/didChangeConfiguration on setting
                        // change; without this arm the toggle only applied on
                        // server restart.
                        self.config.set_scope_validation_enabled(enabled);
                        let _sv = self.config.scope_validation_enabled();
                    }
                    if let Some(enabled) = validator
                        .get("workspaceScan")
                        .and_then(|v| v.as_object())
                        .and_then(|v| v.get("enabled"))
                        .and_then(|v| v.as_bool())
                    {
                        self.config.set_workspace_scan_enabled(enabled);
                        let _ws = self.config.workspace_scan_enabled();
                        // If the user just enabled the workspace scan, trigger it now
                        // (per opened folder — never the CWD).
                        if enabled {
                            let roots: Vec<std::path::PathBuf> =
                                self.client_workspace_roots.load().as_ref().clone();
                            for root in &roots {
                                self.validate_workspace(root).await;
                            }
                        } else {
                            // Toggling off orphans every Problems entry the
                            // last scan published — no re-scan will ever clear
                            // them, so broadcast `[]` now.
                            self.clear_workspace_problem_diagnostics().await;
                        }
                    }
                }
                if let Some(styling) = hoi4.get("styling").and_then(|v| v.as_object()) {
                    if let Some(enabled) = styling.get("enabled").and_then(|v| v.as_bool()) {
                        self.config.set_styling_enabled(enabled);
                        let _st = self.config.styling_enabled();
                    }
                    if let Some(enabled) = styling
                        .get("cosmeticLocalizationIndentation")
                        .and_then(|v| v.as_bool())
                    {
                        self.config.set_cosmetic_loc_indent(enabled);
                        let _ci = self.config.cosmetic_loc_indent();
                    }
                }
                if let Some(level_str) = hoi4.get("logLevel").and_then(|v| v.as_str()) {
                    self.config
                        .set_log_level(crate::log_level::LogLevel::from_setting(level_str));
                }
                if let Some(inlay) = hoi4.get("inlayHints").and_then(|v| v.as_object()) {
                    // Per-provider inlay hint toggles. The payload nests under
                    // `hoi4.inlayHints`, matching the client arm; follow it
                    // with a refresh request so open editors repaint at once.
                    if let Some(enabled) = inlay.get("ideaPicturePrefix").and_then(|v| v.as_bool())
                    {
                        self.config.set_inlay_hint_idea_picture_prefix(enabled);
                        inlay_hints_changed = true;
                    }
                    if let Some(enabled) =
                        inlay.get("localizationPreviews").and_then(|v| v.as_bool())
                    {
                        self.config.set_inlay_hint_localization_previews(enabled);
                        inlay_hints_changed = true;
                    }
                    if let Some(enabled) =
                        inlay.get("missingLocalization").and_then(|v| v.as_bool())
                    {
                        self.config.set_inlay_hint_missing_localization(enabled);
                        inlay_hints_changed = true;
                    }
                    if let Some(enabled) = inlay.get("constantValues").and_then(|v| v.as_bool()) {
                        self.config.set_inlay_hint_constant_values(enabled);
                        inlay_hints_changed = true;
                    }
                    if let Some(enabled) =
                        inlay.get("translationReference").and_then(|v| v.as_bool())
                    {
                        self.config.set_inlay_hint_translation_reference(enabled);
                        inlay_hints_changed = true;
                    }
                }
                // Re-validate all documents
                for entry in self.documents.iter() {
                    if let Ok(uri) = entry.key().parse::<Uri>() {
                        self.validate_document(uri).await;
                    }
                }
            }
        }
        if inlay_hints_changed {
            // VS Code re-requests inlay hints only when told to; without this
            // a toggled provider kept its old hints until the next edit.
            if let Err(e) = self.client.inlay_hint_refresh().await {
                self.client
                    .log_message(
                        MessageType::WARNING,
                        format!("Failed to refresh inlay hints: {e}"),
                    )
                    .await;
            }
        }
    }

    async fn did_open(&self, params: DidOpenTextDocumentParams) {
        let _guard = self.processing_guard();
        let uri = params.text_document.uri.as_str().to_string();
        let text = params.text_document.text;
        self.documents.insert(uri.clone(), text.clone());

        if uri.ends_with(".yml") {
            // Localization files populate the loc parse cache, not the script
            // AST — the script parser would wastefully re-parse the .yml as
            // HOI4 script. Loc scanner data refreshes on save / watched-file
            // changes (update_localization), not here.
            let path = params
                .text_document
                .uri
                .to_file_path()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            let text_for_parse = text.clone();
            // BOM probe on did_open (raw disk bytes): without this, a file
            // opened before the workspace scan finishes would get its first
            // server publication from an unseeded bom_issue_loc_files set —
            // the client-side checker defers to us after ANY publication, so
            // this probe must run BEFORE that first publish to keep the
            // "server speaks → server owns" agreement sound.
            let path_clone = path.clone();
            let has_bom_issue = tokio::task::spawn_blocking(move || {
                std::fs::read(&path_clone)
                    .map(|bytes| !crate::data::hoi4_data::has_exactly_one_bom(&bytes))
                    .unwrap_or(false)
            })
            .await
            .unwrap_or(false);
            if has_bom_issue {
                self.scanner_data
                    .bom_issue_loc_files
                    .insert(crate::scanner::incremental_scanner::index_key(&path));
            }
            let result = tokio::task::spawn_blocking(move || {
                crate::parser::loc_parser::parse_loc_file(&text_for_parse, &path)
            })
            .await
            .unwrap_or_else(|e| {
                eprintln!("[hoi4] Loc parse task panicked: {e}");
                (std::collections::HashMap::new(), Vec::new(), None)
            });
            self.cache_loc_parse(&uri, result);
        } else if self.is_line_data_uri(&uri, &self.map_config_for_uri(&uri)) {
            // Line-data files (map/unitstacks.txt, *.csv, supply_nodes, …)
            // are NOT HOI4 scripts: the engine reads them line-by-line and
            // validation is line-based. Running them through the script
            // parser is catastrophic — a 10 MB unitstacks.txt takes minutes
            // (every `;` line fails, brace-resync scans the whole remaining
            // file: O(n²) over 264k lines). Keep the document text in
            // `documents` (validation reads it) but store NO script AST;
            // skip the parse entirely.
        } else {
            // Parse on a blocking thread to avoid blocking the LSP event loop.
            let result = tokio::task::spawn_blocking(move || {
                let (script, errors) = parser::parse_script(&text);
                (Arc::new(script), errors)
            })
            .await
            .unwrap_or_else(|e| {
                eprintln!("[hoi4] Parse task panicked: {e}");
                (
                    Arc::new(ast::Script {
                        source: Arc::from(""),
                        entries: vec![],
                        closed_by_eof: false,
                    }),
                    vec![],
                )
            });

            self.document_asts.insert(uri.clone(), result.clone());
        }

        self.validate_document(params.text_document.uri).await;
    }

    async fn did_change(&self, params: DidChangeTextDocumentParams) {
        let _guard = self.processing_guard();
        let uri = params.text_document.uri.as_str().to_string();
        let text = params.content_changes[0].text.clone();
        self.documents.insert(uri.clone(), text.clone());

        // Cancel any previous in-flight parse for this document.
        // Rapid keystrokes cancel each other, preventing CPU spiking.
        if let Some(token) = self.document_cancellation_tokens.get(&uri) {
            token.cancel();
        }

        // Create a fresh cancellation token for this parse attempt.
        let cancellation_token = CancellationToken::new();
        self.document_cancellation_tokens
            .insert(uri.clone(), cancellation_token.clone());

        // Debounce: sleep for 80ms, but wake immediately if cancelled.
        // Unlike the old version-query approach, select! ensures we don't
        // accumulate sleeping futures — cancelled ones return instantly.
        tokio::select! {
            _ = tokio::time::sleep(std::time::Duration::from_millis(80)) => {},
            _ = cancellation_token.cancelled() => {
                return;
            }
        }

        // Gate 1: if cancelled during the sleep window, bail.
        if cancellation_token.is_cancelled() {
            return;
        }

        // Re-read the latest text (may have been updated multiple times during sleep)
        let text = match self.documents.get(&uri) {
            Some(t) => t.clone(),
            None => return,
        };

        // Parse on a blocking thread (CPU-bound work, off the event loop).
        // .yml files get the loc parse cache; line-data files (map/unitstacks,
        // *.csv, …) get NO parse at all — script-parsing them is O(n²) and
        // pointless (validation is line-based); everything else the script AST.
        let is_yml = uri.ends_with(".yml");
        let is_line_data = self.is_line_data_uri(&uri, &self.map_config_for_uri(&uri));
        if !is_line_data {
            let path_str_owned = params
                .text_document
                .uri
                .to_file_path()
                .map(|p| p.to_string_lossy().to_string());
            let result = tokio::task::spawn_blocking(move || {
                if is_yml {
                    DocParse::Loc(crate::parser::loc_parser::parse_loc_file(
                        &text,
                        &path_str_owned.unwrap_or_default(),
                    ))
                } else {
                    let (script, errors) = parser::parse_script(&text);
                    DocParse::Script(Arc::new(script), errors)
                }
            })
            .await
            .unwrap_or_else(|e| {
                eprintln!("[hoi4] Parse task panicked: {e}");
                if is_yml {
                    DocParse::Loc((std::collections::HashMap::new(), Vec::new(), None))
                } else {
                    DocParse::Script(
                        Arc::new(ast::Script {
                            source: Arc::from(""),
                            entries: vec![],
                            closed_by_eof: false,
                        }),
                        vec![],
                    )
                }
            });

            // Gate 2: if cancelled during spawn_blocking, discard.
            if cancellation_token.is_cancelled() {
                return;
            }

            match result {
                DocParse::Script(script, errors) => {
                    let script_for_scanner = script.clone();
                    self.document_asts.insert(uri.clone(), (script, errors));

                    // Live-update scanner data from cached AST (no re-parse needed)
                    if let Some(file_path) = params.text_document.uri.to_file_path() {
                        let path_str = file_path.to_string_lossy().to_string();
                        let scanner_updated =
                            crate::scanner::incremental_scanner::update_scanner_data_from_ast(
                                &self.scanner_data,
                                &path_str,
                                &script_for_scanner,
                                &self.map_config_for_uri(&uri).definitions,
                            );
                        // Semantic tokens resolve entity names from a cache of the
                        // scanner data; an edit that defines/removes/renames an
                        // entity must refresh it here or the unsaved name stays
                        // uncoloured until a scan-triggered refresh.
                        if scanner_updated {
                            self.update_entity_token_context();
                        }
                    }
                }
                DocParse::Loc(outcome) => {
                    self.cache_loc_parse(&uri, outcome);
                }
            }
        } else {
            // Line-data: no script parse — EXCEPT the definitions csv, whose
            // province rows refresh incrementally from content (cheap line
            // split, never parse_script). This keeps province hovers and
            // state/region diags live while the csv is being edited.
            let definitions = self.map_config_for_uri(&uri).definitions;
            let is_definitions = uri
                .replace('\\', "/")
                .to_ascii_lowercase()
                .ends_with(&definitions.to_ascii_lowercase());
            if is_definitions {
                if let Some(file_path) = params.text_document.uri.to_file_path() {
                    let path_str = file_path.to_string_lossy().to_string();
                    crate::scanner::incremental_scanner::update_scanner_data_for_file(
                        &self.scanner_data,
                        &path_str,
                        &text,
                        &definitions,
                    );
                    // Province entities feed semantic tokens the same way; keep
                    // the derived context in step with this incremental update.
                    self.update_entity_token_context();
                }
            }
        } // line-data fallthrough: still validate below

        self.validate_document(params.text_document.uri).await;
    }

    async fn did_save(&self, params: DidSaveTextDocumentParams) {
        let _guard = self.processing_guard();
        let uri = params.text_document.uri;
        let uri_str = uri.as_str().to_string();

        // Use the text from the save notification if available, otherwise from documents cache
        let content = if let Some(ref text) = params.text {
            text.clone()
        } else if let Some(cached) = self.documents.get(&uri_str) {
            cached.clone()
        } else {
            return;
        };

        // Update scanner data for changed file (fast DashMap ops, safe on event loop)
        if let Some(file_path) = uri.to_file_path() {
            let path_str = file_path.to_string_lossy().to_string();
            crate::scanner::incremental_scanner::update_scanner_data_for_file(
                &self.scanner_data,
                &path_str,
                &content,
                &self.map_config_for_uri(&uri_str).definitions,
            );
            // Every scanner mutation must refresh the derived caches, not only
            // the watched-file rescan path — otherwise an entity added or renamed
            // on save keeps rendering with its pre-save colour/name.
            self.update_entity_token_context();
        }

        // Parse on a blocking thread to avoid blocking the LSP event loop.
        // .yml files populate the loc parse cache; line-data files get NO
        // parse (script-parsing unitstacks.csv-like data is O(n²)); everything
        // else the AST.
        let is_yml = uri_str.ends_with(".yml");
        let is_line_data = self.is_line_data_uri(&uri_str, &self.map_config_for_uri(&uri_str));
        if !is_line_data {
            let path_str_owned = uri.to_file_path().map(|p| p.to_string_lossy().to_string());
            let result = tokio::task::spawn_blocking(move || {
                if is_yml {
                    DocParse::Loc(crate::parser::loc_parser::parse_loc_file(
                        &content,
                        &path_str_owned.unwrap_or_default(),
                    ))
                } else {
                    let (script, errors) = parser::parse_script(&content);
                    DocParse::Script(Arc::new(script), errors)
                }
            })
            .await
            .unwrap_or_else(|e| {
                eprintln!("[hoi4] Parse task panicked: {e}");
                if is_yml {
                    DocParse::Loc((std::collections::HashMap::new(), Vec::new(), None))
                } else {
                    DocParse::Script(
                        Arc::new(ast::Script {
                            source: Arc::from(""),
                            entries: vec![],
                            closed_by_eof: false,
                        }),
                        vec![],
                    )
                }
            });

            match result {
                DocParse::Script(script, errors) => {
                    self.document_asts.insert(uri_str, (script, errors));
                }
                DocParse::Loc(outcome) => {
                    self.cache_loc_parse(&uri_str, outcome);
                }
            }
        }
        self.validate_document(uri).await;
    }

    async fn did_close(&self, params: DidCloseTextDocumentParams) {
        let uri = params.text_document.uri.as_str().to_string();
        // Cancel any in-flight parse for this document
        if let Some(token) = self.document_cancellation_tokens.get(&uri) {
            token.cancel();
        }
        self.document_cancellation_tokens.remove(&uri);
        // VS Code keeps the LAST publishDiagnostics payload for a closed file in
        // the Problems panel until something publishes again — in push mode the
        // client's close-time cleanup only handles pull-mode bookkeeping. If the
        // backing file is gone (a branch checkout deleted it while the tab was
        // open, and the tab is only now closing), nothing can EVER publish for
        // this URI again: `validate_document` early-returns for closed URIs and
        // the workspace scan no longer sees the path, so the last non-empty
        // publish ghosts until the extension host restarts. Clear it here.
        // Files that still exist keep their panel entries: real problems in a
        // closed file stay visible, and the workspace scan owns those URIs.
        if Backend::diagnostics_orphaned(&params.text_document.uri) {
            self.clear_uri_diagnostics(&params.text_document.uri).await;
        }
        self.documents.remove(&uri);
        self.document_asts.remove(&uri);
        self.document_locs.remove(&uri);
        // Run interner GC: the dropped AST may free interned strings
        // that were only referenced by this document's parse tree.
        self.scanner_data.interner.gc();
    }

    async fn did_change_watched_files(&self, params: DidChangeWatchedFilesParams) {
        let _guard = self.processing_guard();
        use std::sync::Arc;

        // Collect affected re-validation prefixes across ALL change events
        // so we only re-validate documents that could actually be affected.
        let mut all_affected: Vec<&'static str> = Vec::new();
        let mut has_wildcard = false;
        // Closed files created/changed by an external operation (a branch
        // checkout, a script) whose on-disk content is validated as a batch
        // once every event is read. Without this, a new file's diagnostics
        // wait for a tab or an extension host restart — the mirror of the
        // deleted-file ghost.
        let mut closed_batch: Vec<(Uri, String)> = Vec::new();

        for event in params.changes {
            let uri = &event.uri;
            let path_str = match uri.to_file_path() {
                Some(p) => p.to_string_lossy().to_string(),
                None => continue,
            };

            // Accumulate dependency prefixes (skip if already wildcard)
            if !has_wildcard {
                let definitions = self.map_config_for_uri(&path_str).definitions;
                let prefixes = crate::scanner::incremental_scanner::dependency_affected_prefixes(
                    &path_str,
                    &definitions,
                );
                if prefixes.contains(&"/") {
                    has_wildcard = true;
                    all_affected.clear();
                } else {
                    all_affected.extend(prefixes);
                }
            }

            match event.typ {
                FileChangeType::CREATED | FileChangeType::CHANGED => {
                    // Try to read the file from disk and route through
                    // the incremental scanner to add/refresh entities.
                    match tokio::fs::read_to_string(&path_str).await {
                        Ok(content) => {
                            crate::scanner::incremental_scanner::update_scanner_data_for_file(
                                &self.scanner_data,
                                &path_str,
                                &content,
                                &self.map_config_for_uri(&path_str).definitions,
                            );
                            // Track in workspace_files for rename operations
                            self.scanner_data
                                .workspace_files
                                .insert(Arc::from(path_str.as_str()));
                            // Open documents are validated from their buffers
                            // by the re-validation pass below. Everything else
                            // is validated here, on disk contents — but only
                            // for the file types the workspace scan covers
                            // (txt/yml minus the ignore filter), so the watcher
                            // cannot start publishing for asset types the scan
                            // deliberately leaves alone.
                            if !self.documents.contains_key(uri.as_str()) {
                                let path = std::path::Path::new(&path_str);
                                let scan_target = matches!(
                                    path.extension().and_then(|ext| ext.to_str()),
                                    Some("txt") | Some("yml")
                                );
                                if scan_target
                                    && !crate::utils::fs_util::is_path_ignored(
                                        path,
                                        &self.config.ignored_files_regex(),
                                    )
                                {
                                    closed_batch.push((uri.clone(), content));
                                }
                            }
                        }
                        Err(_) => {
                            // File disappeared between the event and our
                            // attempt to read it — treat as deletion.
                            crate::scanner::incremental_scanner::remove_path_from_scanner_data(
                                &self.scanner_data,
                                &path_str,
                                &self.map_config_for_uri(&path_str).definitions,
                            );
                            self.scanner_data.workspace_files.remove(path_str.as_str());
                            if !self.documents.contains_key(uri.as_str())
                                && Backend::diagnostics_orphaned(uri)
                            {
                                self.clear_uri_diagnostics(uri).await;
                            }
                        }
                    }
                }
                FileChangeType::DELETED => {
                    crate::scanner::incremental_scanner::remove_path_from_scanner_data(
                        &self.scanner_data,
                        &path_str,
                        &self.map_config_for_uri(&path_str).definitions,
                    );
                    self.scanner_data.workspace_files.remove(path_str.as_str());
                    // A deleted file whose tab is ALREADY closed has no
                    // publisher left — validate_document only serves open URIs
                    // and the workspace scan no longer sees the path — so its
                    // last publish would ghost in the Problems panel until the
                    // extension host restarts. Release that entry now. While
                    // the tab is still open its buffer diagnostics stay (the
                    // user sees that content; didClose clears it later).
                    if !self.documents.contains_key(uri.as_str())
                        && Backend::diagnostics_orphaned(uri)
                    {
                        self.clear_uri_diagnostics(uri).await;
                    }
                }
                _ => {}
            }
        }

        // Publish diagnostics for files that appeared or changed on disk while
        // no tab was open on them (the incremental scan covers detectors, this
        // covers the Problems panel). Open buffers are re-validated from their
        // live content just below.
        if !closed_batch.is_empty() {
            self.validate_and_publish_closed(closed_batch).await;
        }

        // Re-validate only the open documents whose paths intersect
        // with the accumulated affected prefixes.
        for entry in self.documents.iter() {
            let doc_uri_str = entry.key();
            if has_wildcard || all_affected.iter().any(|p| doc_uri_str.contains(p)) {
                if let Ok(uri) = doc_uri_str.parse::<Uri>() {
                    self.validate_document(uri).await;
                }
            }
        }
        // Update entity token context since scanner data may have changed,
        // so semantic tokens reflect the updated entity names on the next request.
        self.update_entity_token_context();
    }

    async fn semantic_tokens_full(
        &self,
        params: SemanticTokensParams,
    ) -> Result<Option<SemanticTokensResult>> {
        let _guard = self.processing_guard();
        let uri = params.text_document.uri.to_string();

        // YAML localization files get their own line-based semantic tokens
        if uri.ends_with(".yml") {
            return if let Some(content) = self.documents.get(&uri) {
                Ok(Some(semantic_tokens::loc_semantic_tokens(&content)))
            } else {
                Ok(None)
            };
        }

        // CSV map files (definition.csv, adjacencies.csv) get positional tokens
        if uri.ends_with(".csv") {
            return if let Some(content) = self.documents.get(&uri) {
                Ok(semantic_tokens::csv_semantic_tokens(&content))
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
            return if let Some(content) = self.documents.get(&uri) {
                let result = semantic_tokens::loc_semantic_tokens_range(&content, &range);
                Ok(Some(filter_semantic_tokens_by_range(result, &range)))
            } else {
                Ok(None)
            };
        }

        // CSV map files
        if uri.ends_with(".csv") {
            return if let Some(content) = self.documents.get(&uri) {
                match semantic_tokens::csv_semantic_tokens_range(&content, &range) {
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
            let Some(content) = self.documents.get(&uri) else {
                return Ok(None);
            };
            let color_map = crate::utils::loc_preview::build_color_map(&self.scanner_data);
            let hints = crate::lsp::inlay_hint_handler::translation_reference_hints(
                content.as_str(),
                &self.scanner_data.localization,
                Some(&color_map),
                &params.range,
            );
            return Ok((!hints.is_empty()).then_some(hints));
        }
        if self.is_line_data_uri(&uri, &self.map_config_for_uri(&uri)) {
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
        let Some(content) = self.documents.get(&uri) else {
            return Ok(None);
        };
        let text = content.as_str();
        let ranges = if uri.ends_with(".yml") {
            folding_range_handler::loc_folding_ranges(text)
        } else if self.is_line_data_uri(&uri, &self.map_config_for_uri(&uri)) {
            folding_range_handler::line_folding_ranges(text)
        } else {
            folding_range_handler::script_folding_ranges(text)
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
        if uri.ends_with(".yml") {
            let Some(content) = self.documents.get(&uri) else {
                return Ok(None);
            };
            let ranges =
                selection_range_handler::loc_selection_ranges(content.as_str(), &positions);
            return Ok(Some(ranges));
        }
        if self.is_line_data_uri(&uri, &self.map_config_for_uri(&uri)) {
            let Some(content) = self.documents.get(&uri) else {
                return Ok(None);
            };
            let ranges =
                selection_range_handler::line_selection_ranges(content.as_str(), &positions);
            return Ok(Some(ranges));
        }
        match self.get_or_parse_ast(&uri).await {
            Some((script, _)) => Ok(Some(selection_range_handler::script_selection_ranges(
                &script, &positions,
            ))),
            None => Ok(None),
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
        if uri.ends_with(".yml") {
            let Some(content) = self.documents.get(&uri) else {
                return Ok(None);
            };
            let highlights = document_highlight_handler::loc_highlights(content.as_str(), position);
            return Ok(highlights);
        }
        if self.is_line_data_uri(&uri, &self.map_config_for_uri(&uri)) {
            let Some(content) = self.documents.get(&uri) else {
                return Ok(None);
            };
            let highlights =
                document_highlight_handler::line_highlights(content.as_str(), position);
            return Ok(highlights);
        }
        match self.get_or_parse_ast(&uri).await {
            Some((script, _)) => Ok(document_highlight_handler::script_highlights(
                &script, position,
            )),
            None => Ok(None),
        }
    }

    /// Document links: localization keys in script values and `$KEY$`
    /// placeholders, sprite references, and texture paths that resolve to
    /// files on disk. `resolve_provider` is false, so every link carries its
    /// final target.
    async fn document_link(&self, params: DocumentLinkParams) -> Result<Option<Vec<DocumentLink>>> {
        let _guard = self.processing_guard();
        let uri = params.text_document.uri.to_string();
        if self.is_line_data_uri(&uri, &self.map_config_for_uri(&uri)) {
            return Ok(None);
        }
        let roots: Vec<std::path::PathBuf> = self.workspace_roots.load().as_ref().clone();
        let current_path: Option<std::path::PathBuf> = uri
            .parse::<Uri>()
            .ok()
            .and_then(|parsed| parsed.to_file_path().map(|p| p.into_owned()))
            .map(|p| p.canonicalize().unwrap_or(p));
        if uri.ends_with(".yml") {
            let Some(content) = self.documents.get(&uri) else {
                return Ok(None);
            };
            let index = document_link_handler::LinkIndex {
                localization: &self.scanner_data.localization,
                sprites: &self.scanner_data.sprites,
                roots: &roots,
                current_path: current_path.as_deref(),
            };
            let links = document_link_handler::loc_links(content.as_str(), &index);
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
        if uri.ends_with(".yml") || self.is_line_data_uri(&uri, &self.map_config_for_uri(&uri)) {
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
        let content = self.documents.get(uri).map(|c| c.clone());
        let item = call_hierarchy::prepare_call_hierarchy(
            uri,
            position,
            &self.scanner_data,
            content.as_deref(),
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
