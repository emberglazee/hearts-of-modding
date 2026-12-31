//! Validation engine: the `ValidationCtx` pipeline that classifies a document,
//! parses or reads it, runs the semantic/styling rule set and emits diagnostics
//! (ARCH-5 / ARCH-12 `ValidationEngine` file cut).
//!
//! Moved out of `backend.rs` with no logic change; `ValidationCtx` itself still
//! lives in `backend.rs` (cheap-clone handle: scanner data, `Arc<DocumentStore>`
//! via `Deref`, config, workspace roots).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use arc_swap::ArcSwap;
use tower_lsp_server::ls_types::*;

use crate::backend::{
    Backend, ValidationCtx, check_province_terrain_csv, non_ascii_checksum_filename_diagnostic,
    relative_to_root, run_in_compute_pool,
};
use crate::parser::ast;
use crate::parser::loc_parser;
use crate::parser::parser;
use crate::rules;
use crate::rules::ValidationContext;
use crate::scope::scope;
use crate::utf16_len;
use crate::utils::lsp_convert::{RangeMapper, ast_related_info_to_lsp, ast_tag_to_lsp};
use crate::validation::advanced_validation;

/// Per-kind line-data validator signature: `(ctx, content, diagnostics)`.
type LineValidator = fn(&ValidationCtx, &str, &mut Vec<Diagnostic>);

/// Line-data validators selected by URI suffix. Rows are matched in order
/// (first match wins), mirroring the historical if/else chain; Windows
/// backslash spellings are listed where the original checked them.
const MAP_TEXT_VALIDATORS: &[(&[&str], LineValidator)] = &[
    (
        &["/map/supply_nodes.txt", "\\map\\supply_nodes.txt"],
        ValidationCtx::validate_supply_nodes_content,
    ),
    (
        &["/map/railways.txt", "\\map\\railways.txt"],
        ValidationCtx::validate_railways_content,
    ),
    (
        &["/map/buildings.txt", "\\map\\buildings.txt"],
        ValidationCtx::validate_map_buildings_content,
    ),
    (
        &["/map/unitstacks.txt", "\\map\\unitstacks.txt"],
        ValidationCtx::validate_unitstacks_content,
    ),
    (
        &["/map/weatherpositions.txt", "\\map\\weatherpositions.txt"],
        ValidationCtx::validate_weather_positions_content,
    ),
    (
        &["adjacency_rules.txt"],
        ValidationCtx::validate_adjacency_rules_content,
    ),
];

fn map_text_validator(uri_str: &str) -> Option<LineValidator> {
    MAP_TEXT_VALIDATORS
        .iter()
        .find(|(patterns, _)| patterns.iter().any(|p| uri_str.ends_with(p)))
        .map(|(_, validator)| *validator)
}

impl ValidationCtx {
    /// Create a cheap-clone handle from `&Backend`.
    pub(crate) fn from_backend(backend: &Backend) -> Self {
        Self {
            scanner_data: Arc::clone(&backend.scanner_data),
            doc_store: Arc::clone(&backend.doc_store),
            config: Arc::clone(&backend.config),
            workspace_roots: ArcSwap::new(backend.workspace_roots.load_full()),
        }
    }

    /// Resolve the `map/default.map` config for the workspace root that
    /// contains `uri`. Multi-root-safe: the longest matching root wins (most
    /// specific), falling back to the first root, then to the legacy server
    /// CWD (`.`) for documents outside every root (e.g. opened from elsewhere).
    pub(crate) fn map_config_for_uri(&self, uri: &str) -> crate::utils::map_config::MapConfig {
        let roots = self.workspace_roots.load();
        match crate::utils::map_config::matching_root(&roots, uri) {
            Some(root) => crate::utils::map_config::get_map_config(root),
            None => match roots.first() {
                Some(root) => crate::utils::map_config::get_map_config(root),
                None => crate::utils::map_config::get_map_config(std::path::Path::new(".")),
            },
        }
    }

    /// Workspace-root-relative path for `uri` in forward-slash form (URI
    /// percent-encoding resolved via `to_file_path`), or `None` when the
    /// document is outside every workspace root. Root resolution matches
    /// `map_config_for_uri` (longest containing root wins).
    pub(crate) fn workspace_relative_path(&self, uri: &Uri) -> Option<String> {
        let roots = self.workspace_roots.load();
        let root = crate::utils::map_config::matching_root(&roots, uri.as_str())?;
        let path = uri.to_file_path()?;
        relative_to_root(&path.to_string_lossy(), &root.to_string_lossy())
    }

    /// Parse a document for validation.
    ///
    /// Only documents open in the editor use the shared AST cache; a
    /// workspace-scanned file parses without caching because VS Code never
    /// sends `did_close` for it, so cached ASTs would accumulate for the life
    /// of the server.
    fn parse_validation_ast(
        &self,
        uri: &str,
        content: &str,
    ) -> (Arc<ast::Script>, Vec<(String, ast::Range)>) {
        if self.documents.contains_key(uri) {
            self.ensure_ast_cached(uri)
                .unwrap_or_else(|| self.cache_ast(uri, content))
        } else {
            let (script, errors) = parser::parse_script(content);
            (Arc::new(script), errors)
        }
    }

    /// Turn parser errors into diagnostics. One mapping for every validation
    /// path: each recovery family owns its code and severity here.
    fn push_parse_error_diagnostics(
        diagnostics: &mut Vec<Diagnostic>,
        parse_errors: &[(String, ast::Range)],
        mapper: &RangeMapper,
    ) {
        for (msg, range) in parse_errors {
            let (severity, code) = if msg.starts_with(advanced_validation::IMPLICIT_EOF_CLOSE) {
                (
                    Some(DiagnosticSeverity::INFORMATION),
                    Some(NumberOrString::String(
                        advanced_validation::IMPLICIT_EOF_CLOSE.to_string(),
                    )),
                )
            } else if msg.starts_with(advanced_validation::STRAY_BRACE) {
                (
                    Some(DiagnosticSeverity::INFORMATION),
                    Some(NumberOrString::String(
                        advanced_validation::STRAY_BRACE.to_string(),
                    )),
                )
            } else if msg.starts_with(advanced_validation::SECTION_SIGN_IN_VALUE) {
                (
                    Some(DiagnosticSeverity::WARNING),
                    Some(NumberOrString::String(
                        advanced_validation::SECTION_SIGN_IN_VALUE.to_string(),
                    )),
                )
            } else if msg.starts_with(advanced_validation::DOUBLE_ASSIGNMENT) {
                (
                    Some(DiagnosticSeverity::ERROR),
                    Some(NumberOrString::String(
                        advanced_validation::DOUBLE_ASSIGNMENT.to_string(),
                    )),
                )
            } else if msg.starts_with(advanced_validation::MALFORMED_LEADING_DOT_NUMBER) {
                (
                    Some(DiagnosticSeverity::ERROR),
                    Some(NumberOrString::String(
                        advanced_validation::MALFORMED_LEADING_DOT_NUMBER.to_string(),
                    )),
                )
            } else {
                (
                    Some(DiagnosticSeverity::ERROR),
                    Some(NumberOrString::String(
                        advanced_validation::PARSE_ERROR.to_string(),
                    )),
                )
            };
            diagnostics.push(Diagnostic {
                range: mapper.range(range),
                severity,
                message: msg.clone(),
                code,
                source: Some("Hearts of Modding".to_string()),
                ..Default::default()
            });
        }
    }

    pub(crate) fn validate_content(
        &self,
        uri: &Uri,
        content: &str,
        skip_styling: bool,
    ) -> Vec<Diagnostic> {
        let mut diagnostics = Vec::new();

        let mapper = RangeMapper::new(content);

        // Skip known-ignored files: internal Paradox data, gfx/fonts credits, etc.
        if let Some(path) = uri.to_file_path() {
            if crate::utils::fs_util::is_known_ignored_file(&path) {
                return diagnostics;
            }
        }

        // Non-ASCII file name in a checksummed directory (HOM6006): the game's
        // MP checksum hashes the file list of common/, events/, history/ and
        // map/ (checksum_manifest.txt); non-ASCII names encode differently per
        // OS, so Linux and Windows players compute different checksums and MP
        // refuses. Pure URI logic — no disk access — and it covers both open
        // documents and every workspace-scanned file.
        if let Some(rel) = self.workspace_relative_path(uri) {
            if let Some(diagnostic) = non_ascii_checksum_filename_diagnostic(&rel) {
                diagnostics.push(diagnostic);
            }
        }

        // Check for .txt files in events/ subdirectories — the game does not load them
        if uri.as_str().ends_with(".txt") {
            let uri_str = uri.as_str();
            if let Some(events_pos) = uri_str.find("/events/") {
                let after_events = &uri_str[events_pos + 8..]; // skip past "/events/"
                if after_events.contains('/') {
                    diagnostics.push(tower_lsp_server::ls_types::Diagnostic {
                        range: tower_lsp_server::ls_types::Range {
                            start: tower_lsp_server::ls_types::Position {
                                line: 0,
                                character: 0,
                            },
                            end: tower_lsp_server::ls_types::Position {
                                line: 0,
                                character: 0,
                            },
                        },
                        severity: Some(tower_lsp_server::ls_types::DiagnosticSeverity::ERROR),
                        message: "Files in events/ subdirectories are not loaded by the game. \
                                  Move this file directly into events/ for it to be recognised."
                            .to_string(),
                        code: Some(tower_lsp_server::ls_types::NumberOrString::String(
                            crate::validation::advanced_validation::EVENTS_SUBDIRECTORY_FILE
                                .to_string(),
                        )),
                        source: Some("Hearts of Modding".to_string()),
                        ..Default::default()
                    });
                    return diagnostics;
                }
            }
        }

        let styling_enabled = self.config.styling_enabled();
        let mut script_opt: Option<Arc<ast::Script>> = None;
        // Map config resolved against the workspace root containing this
        // document (multi-root safe), not the server CWD.
        let map_config = self.map_config_for_uri(uri.as_str());

        let uri_str = uri.as_str();
        if uri_str.ends_with(".yml") {
            self.validate_localization_content(uri, content, &mut diagnostics);
        } else if let Some(validator) = map_text_validator(uri_str) {
            validator(self, content, &mut diagnostics);
        } else if uri_str.ends_with(&map_config.adjacencies) {
            self.validate_adjacencies_content(content, &mut diagnostics);
        } else if uri_str.ends_with(&map_config.definitions) {
            self.validate_definition_content(content, &mut diagnostics);
        } else if uri_str.contains("/common/strategic_regions/") && uri_str.ends_with(".txt") {
            let (script, parse_errors) = self.parse_validation_ast(uri_str, content);
            Self::push_parse_error_diagnostics(&mut diagnostics, &parse_errors, &mapper);
            self.validate_strategic_region_content(&script, &mut diagnostics);
            self.check_semantic(&script, &mut diagnostics, styling_enabled, uri_str);
            script_opt = Some(script);
        } else if uri_str.ends_with(".csv") {
            // Do not parse other CSV files as clausewitz scripts
        } else {
            let (script, parse_errors) = self.parse_validation_ast(uri_str, content);
            Self::push_parse_error_diagnostics(&mut diagnostics, &parse_errors, &mapper);
            // Semantic validation
            self.check_semantic(&script, &mut diagnostics, styling_enabled, uri_str);
            script_opt = Some(script);
        }

        if styling_enabled && !skip_styling {
            let is_yaml = uri.as_str().ends_with(".yml");
            self.check_styling(
                content,
                script_opt.as_deref(),
                &mut diagnostics,
                is_yaml,
                uri.as_str(),
            );
        }

        // `# hom-ignore` / `# hom-ignore-next-line` comments drop suppressed
        // diagnostics on the way out, so every validation route (open buffer,
        // workspace scan, CLI analyze) sees the same filtered set.
        crate::validation::suppression::apply_inline_suppressions(content, &mut diagnostics);

        diagnostics
    }

    fn validate_supply_nodes_content(&self, content: &str, diagnostics: &mut Vec<Diagnostic>) {
        let provs = &self.scanner_data.provinces;
        for (i, line) in content.lines().enumerate() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 2 {
                if let Ok(id) = parts[1].parse::<u32>() {
                    if !provs.is_empty() && !provs.contains_key(&id) {
                        diagnostics.push(Diagnostic {
                            range: Range {
                                start: Position {
                                    line: i as u32,
                                    character: 0,
                                },
                                end: Position {
                                    line: i as u32,
                                    character: 100,
                                },
                            },
                            severity: Some(DiagnosticSeverity::WARNING),
                            message: format!("Unknown province ID: {}", id),
                            ..Default::default()
                        });
                    }
                }
            }
        }
    }

    fn validate_railways_content(&self, content: &str, diagnostics: &mut Vec<Diagnostic>) {
        let provs = &self.scanner_data.provinces;
        for (i, line) in content.lines().enumerate() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 2 {
                if let Ok(num_provs) = parts[1].parse::<usize>() {
                    for j in 0..num_provs {
                        if parts.len() > 2 + j {
                            if let Ok(id) = parts[2 + j].parse::<u32>() {
                                if !provs.is_empty() && !provs.contains_key(&id) {
                                    diagnostics.push(Diagnostic {
                                        range: Range {
                                            start: Position {
                                                line: i as u32,
                                                character: 0,
                                            },
                                            end: Position {
                                                line: i as u32,
                                                character: 100,
                                            },
                                        },
                                        severity: Some(DiagnosticSeverity::WARNING),
                                        message: format!("Unknown province ID: {}", id),
                                        ..Default::default()
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    fn validate_map_buildings_content(&self, content: &str, diagnostics: &mut Vec<Diagnostic>) {
        let states = &self.scanner_data.states;
        for (i, line) in content.lines().enumerate() {
            if line.trim().is_empty() {
                diagnostics.push(Diagnostic {
                    range: Range {
                        start: Position {
                            line: i as u32,
                            character: 0,
                        },
                        end: Position {
                            line: i as u32,
                            character: line.len() as u32,
                        },
                    },
                    severity: Some(DiagnosticSeverity::WARNING),
                    message:
                        "Empty line in buildings.txt is counted as an error in HOI4 error logs."
                            .to_string(),
                    ..Default::default()
                });
                continue;
            }
            let parts: Vec<&str> = line.split(';').collect();
            if parts.len() >= 7 {
                if let Ok(id) = parts[0].parse::<u32>() {
                    if !states.is_empty() && !states.contains_key(&id) {
                        diagnostics.push(Diagnostic {
                            range: Range {
                                start: Position {
                                    line: i as u32,
                                    character: 0,
                                },
                                end: Position {
                                    line: i as u32,
                                    character: parts[0].len() as u32,
                                },
                            },
                            severity: Some(DiagnosticSeverity::WARNING),
                            message: format!("Unknown state ID: {}", id),
                            ..Default::default()
                        });
                    }
                }
            }
        }
    }

    fn validate_weather_positions_content(&self, content: &str, diagnostics: &mut Vec<Diagnostic>) {
        let regions = &self.scanner_data.strategic_regions;
        for (i, line) in content.lines().enumerate() {
            let parts: Vec<&str> = line.split(';').collect();
            if parts.len() >= 5 {
                if let Ok(id) = parts[0].parse::<u32>() {
                    if !regions.is_empty() && !regions.contains_key(&id) {
                        diagnostics.push(Diagnostic {
                            range: Range {
                                start: Position {
                                    line: i as u32,
                                    character: 0,
                                },
                                end: Position {
                                    line: i as u32,
                                    character: parts[0].len() as u32,
                                },
                            },
                            severity: Some(DiagnosticSeverity::WARNING),
                            message: format!("Unknown strategic region ID: {}", id),
                            ..Default::default()
                        });
                    }
                }
            }
        }
    }

    fn validate_unitstacks_content(&self, content: &str, diagnostics: &mut Vec<Diagnostic>) {
        let provs = &self.scanner_data.provinces;
        for (i, line) in content.lines().enumerate() {
            let parts: Vec<&str> = line.split(';').collect();
            if parts.len() >= 7 {
                if let Ok(id) = parts[0].parse::<u32>() {
                    if !provs.is_empty() && !provs.contains_key(&id) {
                        diagnostics.push(Diagnostic {
                            range: Range {
                                start: Position {
                                    line: i as u32,
                                    character: 0,
                                },
                                end: Position {
                                    line: i as u32,
                                    character: 100,
                                },
                            },
                            severity: Some(DiagnosticSeverity::WARNING),
                            message: format!("Unknown province ID: {}", id),
                            ..Default::default()
                        });
                    }
                }
            }
        }
    }

    fn validate_definition_content(&self, content: &str, diagnostics: &mut Vec<Diagnostic>) {
        // Build known terrain category names from scanned data, falling back to
        // vanilla HOI4 defaults if no mod/game terrain files were scanned.
        // This ensures province terrain validation works even without a game path.
        let terrain_names: HashSet<String> = {
            let mut names: HashSet<String> = self
                .scanner_data
                .terrain_categories
                .iter()
                .map(|entry| entry.key().to_string())
                .collect();
            if names.is_empty() {
                // Fallback: vanilla HOI4 terrain categories (stable across versions)
                names.insert("unknown".to_string());
                names.insert("ocean".to_string());
                names.insert("forest".to_string());
                names.insert("hills".to_string());
                names.insert("mountain".to_string());
                names.insert("plains".to_string());
                names.insert("urban".to_string());
                names.insert("jungle".to_string());
                names.insert("marsh".to_string());
                names.insert("desert".to_string());
                names.insert("lakes".to_string());
                names.insert("water_fjords".to_string());
                names.insert("water_shallow_sea".to_string());
                names.insert("water_deep_ocean".to_string());
            }
            names
        };

        for (i, line) in content.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let parts: Vec<&str> = line.split(';').collect();
            if parts.len() < 8 {
                diagnostics.push(Diagnostic {
                    range: Range {
                        start: Position {
                            line: i as u32,
                            character: 0,
                        },
                        end: Position {
                            line: i as u32,
                            character: line.len() as u32,
                        },
                    },
                    severity: Some(DiagnosticSeverity::ERROR),
                    message: format!("Expected at least 8 columns, found {}", parts.len()),
                    ..Default::default()
                });
                continue;
            }

            if parts[0].parse::<u32>().is_err() {
                diagnostics.push(Diagnostic {
                    range: Range {
                        start: Position {
                            line: i as u32,
                            character: 0,
                        },
                        end: Position {
                            line: i as u32,
                            character: parts[0].len() as u32,
                        },
                    },
                    severity: Some(DiagnosticSeverity::ERROR),
                    message: "Province ID must be an integer".to_string(),
                    ..Default::default()
                });
            }

            for j in 1..=3 {
                if parts[j].parse::<u8>().is_err() {
                    let mut start_col = 0;
                    for part in parts.iter().take(j) {
                        start_col += part.len() as u32 + 1;
                    }
                    diagnostics.push(Diagnostic {
                        range: Range {
                            start: Position {
                                line: i as u32,
                                character: start_col,
                            },
                            end: Position {
                                line: i as u32,
                                character: start_col + parts[j].len() as u32,
                            },
                        },
                        severity: Some(DiagnosticSeverity::ERROR),
                        message: "Color component must be an integer between 0 and 255".to_string(),
                        ..Default::default()
                    });
                }
            }

            let p_type = parts[4].trim();
            if p_type != "land" && p_type != "sea" && p_type != "lake" {
                let mut start_col = 0;
                for part in parts.iter().take(4) {
                    start_col += part.len() as u32 + 1;
                }
                diagnostics.push(Diagnostic {
                    range: Range {
                        start: Position {
                            line: i as u32,
                            character: start_col,
                        },
                        end: Position {
                            line: i as u32,
                            character: start_col + parts[4].len() as u32,
                        },
                    },
                    severity: Some(DiagnosticSeverity::ERROR),
                    message: "Province type must be 'land', 'sea', or 'lake'".to_string(),
                    ..Default::default()
                });
            }

            let coastal = parts[5].trim();
            if coastal != "true" && coastal != "false" {
                let mut start_col = 0;
                for part in parts.iter().take(5) {
                    start_col += part.len() as u32 + 1;
                }
                diagnostics.push(Diagnostic {
                    range: Range {
                        start: Position {
                            line: i as u32,
                            character: start_col,
                        },
                        end: Position {
                            line: i as u32,
                            character: start_col + parts[5].len() as u32,
                        },
                    },
                    severity: Some(DiagnosticSeverity::ERROR),
                    message: "Coastal status must be 'true' or 'false'".to_string(),
                    ..Default::default()
                });
            }

            if parts[7].parse::<u32>().is_err() {
                let mut start_col = 0;
                for part in parts.iter().take(7) {
                    start_col += part.len() as u32 + 1;
                }
                diagnostics.push(Diagnostic {
                    range: Range {
                        start: Position {
                            line: i as u32,
                            character: start_col,
                        },
                        end: Position {
                            line: i as u32,
                            character: start_col + parts[7].len() as u32,
                        },
                    },
                    severity: Some(DiagnosticSeverity::ERROR),
                    message: "Continent must be an integer".to_string(),
                    ..Default::default()
                });
            }

            // Validate terrain column (parts[6]) against known terrain categories
            if let Some(diag) = check_province_terrain_csv(
                parts[6],
                &terrain_names,
                i as u32,
                {
                    let mut col = 0;
                    for part in parts.iter().take(6) {
                        col += part.len() as u32 + 1;
                    }
                    col
                },
                parts[6].len() as u32,
            ) {
                diagnostics.push(diag);
            }
        }
    }

    fn validate_adjacencies_content(&self, content: &str, diagnostics: &mut Vec<Diagnostic>) {
        let provs = &self.scanner_data.provinces;
        let rules = &self.scanner_data.adjacency_rules;
        for (i, line) in content.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("From;To;") {
                continue;
            }
            let parts: Vec<&str> = trimmed.split(';').collect();
            if parts.first().map(|p| p.trim()) == Some("-1") {
                continue;
            }
            if parts.len() < 9 {
                diagnostics.push(Diagnostic {
                    range: Range {
                        start: Position {
                            line: i as u32,
                            character: 0,
                        },
                        end: Position {
                            line: i as u32,
                            character: line.len() as u32,
                        },
                    },
                    severity: Some(DiagnosticSeverity::ERROR),
                    message: format!("Expected at least 9 columns, found {}", parts.len()),
                    ..Default::default()
                });
                continue;
            }

            if parts.len() >= 9 {
                if let Ok(id) = parts[0].parse::<u32>() {
                    if !provs.is_empty() && !provs.contains_key(&id) {
                        diagnostics.push(Diagnostic {
                            range: Range {
                                start: Position {
                                    line: i as u32,
                                    character: 0,
                                },
                                end: Position {
                                    line: i as u32,
                                    character: parts[0].len() as u32,
                                },
                            },
                            severity: Some(DiagnosticSeverity::WARNING),
                            message: format!("Unknown start province ID: {}", id),
                            ..Default::default()
                        });
                    }
                } else {
                    diagnostics.push(Diagnostic {
                        range: Range {
                            start: Position {
                                line: i as u32,
                                character: 0,
                            },
                            end: Position {
                                line: i as u32,
                                character: parts[0].len() as u32,
                            },
                        },
                        severity: Some(DiagnosticSeverity::ERROR),
                        message: "Start province ID must be an integer".to_string(),
                        ..Default::default()
                    });
                }

                let p1_len = parts[0].len() as u32 + 1;
                if let Ok(id) = parts[1].parse::<u32>() {
                    if !provs.is_empty() && !provs.contains_key(&id) {
                        diagnostics.push(Diagnostic {
                            range: Range {
                                start: Position {
                                    line: i as u32,
                                    character: p1_len,
                                },
                                end: Position {
                                    line: i as u32,
                                    character: p1_len + parts[1].len() as u32,
                                },
                            },
                            severity: Some(DiagnosticSeverity::WARNING),
                            message: format!("Unknown end province ID: {}", id),
                            ..Default::default()
                        });
                    }
                } else {
                    diagnostics.push(Diagnostic {
                        range: Range {
                            start: Position {
                                line: i as u32,
                                character: p1_len,
                            },
                            end: Position {
                                line: i as u32,
                                character: p1_len + parts[1].len() as u32,
                            },
                        },
                        severity: Some(DiagnosticSeverity::ERROR),
                        message: "End province ID must be an integer".to_string(),
                        ..Default::default()
                    });
                }

                let mut p3_col = 0;
                for part in parts.iter().take(3) {
                    p3_col += part.len() as u32 + 1;
                }
                if let Ok(id) = parts[3].parse::<i32>() {
                    if id > 0 && !provs.is_empty() && !provs.contains_key(&(id as u32)) {
                        diagnostics.push(Diagnostic {
                            range: Range {
                                start: Position {
                                    line: i as u32,
                                    character: p3_col,
                                },
                                end: Position {
                                    line: i as u32,
                                    character: p3_col + parts[3].len() as u32,
                                },
                            },
                            severity: Some(DiagnosticSeverity::WARNING),
                            message: format!("Unknown through province ID: {}", id),
                            ..Default::default()
                        });
                    }

                    if parts[2].eq_ignore_ascii_case("sea") && id <= 0 {
                        diagnostics.push(Diagnostic {
                            range: Range {
                                start: Position {
                                    line: i as u32,
                                    character: p3_col,
                                },
                                end: Position {
                                    line: i as u32,
                                    character: p3_col + parts[3].len() as u32,
                                },
                            },
                            severity: Some(DiagnosticSeverity::HINT),
                            message: "Sea adjacencies usually require a Through province unless they directly border.".to_string(),
                            ..Default::default()
                        });
                    }
                } else if !parts[3].trim().is_empty() {
                    diagnostics.push(Diagnostic {
                        range: Range {
                            start: Position {
                                line: i as u32,
                                character: p3_col,
                            },
                            end: Position {
                                line: i as u32,
                                character: p3_col + parts[3].len() as u32,
                            },
                        },
                        severity: Some(DiagnosticSeverity::ERROR),
                        message: "Through province ID must be an integer".to_string(),
                        ..Default::default()
                    });
                }

                // Check coords
                for j in 4..=7 {
                    if !parts[j].trim().is_empty() && parts[j].parse::<i32>().is_err() {
                        let mut start_col = 0;
                        for part in parts.iter().take(j) {
                            start_col += part.len() as u32 + 1;
                        }
                        diagnostics.push(Diagnostic {
                            range: Range {
                                start: Position {
                                    line: i as u32,
                                    character: start_col,
                                },
                                end: Position {
                                    line: i as u32,
                                    character: start_col + parts[j].len() as u32,
                                },
                            },
                            severity: Some(DiagnosticSeverity::ERROR),
                            message: "Coordinate must be an integer".to_string(),
                            ..Default::default()
                        });
                    }
                }

                let p8_col = {
                    let mut c = 0;
                    for part in parts.iter().take(8) {
                        c += part.len() as u32 + 1;
                    }
                    c
                };
                let rule_name = parts[8].trim();
                if !rule_name.is_empty() && !rules.is_empty() && !rules.contains_key(rule_name) {
                    diagnostics.push(Diagnostic {
                        range: Range {
                            start: Position {
                                line: i as u32,
                                character: p8_col,
                            },
                            end: Position {
                                line: i as u32,
                                character: p8_col + parts[8].len() as u32,
                            },
                        },
                        severity: Some(DiagnosticSeverity::WARNING),
                        message: format!("Unknown adjacency rule: {}", rule_name),
                        ..Default::default()
                    });
                }
            }
        }
    }

    fn validate_adjacency_rules_content(&self, content: &str, diagnostics: &mut Vec<Diagnostic>) {
        let provs = &self.scanner_data.provinces;
        let (script, errors) = parser::parse_script(content);
        let mapper = RangeMapper::new(content);
        for (msg, range) in errors {
            diagnostics.push(Diagnostic {
                range: mapper.range(&range),
                severity: Some(DiagnosticSeverity::ERROR),
                message: msg,
                ..Default::default()
            });
        }

        for entry in script.entries {
            if let ast::Entry::Assignment(ass) = entry {
                if ass.key_text(content).eq_ignore_ascii_case("adjacency_rule") {
                    if let ast::Value::Block(rule_entries) = &ass.value.value {
                        for rule_entry in rule_entries {
                            if let ast::Entry::Assignment(r_ass) = rule_entry {
                                if r_ass
                                    .key_text(content)
                                    .eq_ignore_ascii_case("required_provinces")
                                {
                                    if let ast::Value::Block(prov_entries) = &r_ass.value.value {
                                        for p_entry in prov_entries {
                                            if let ast::Entry::Value(p_val) = p_entry {
                                                if let ast::Value::Number(n) = &p_val.value {
                                                    let prov_id = *n as u32;
                                                    if !provs.is_empty()
                                                        && !provs.contains_key(&prov_id)
                                                    {
                                                        diagnostics.push(Diagnostic {
                                                            range: mapper.range(&p_val.range),
                                                            severity: Some(
                                                                DiagnosticSeverity::WARNING,
                                                            ),
                                                            message: format!(
                                                                "Unknown province ID: {}",
                                                                prov_id
                                                            ),
                                                            ..Default::default()
                                                        });
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    fn validate_strategic_region_content(
        &self,
        script: &ast::Script,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        let provs = &self.scanner_data.provinces;
        let mapper = RangeMapper::new(&script.source);

        for entry in &script.entries {
            if let ast::Entry::Assignment(ass) = entry {
                if ass
                    .key_text(&script.source)
                    .eq_ignore_ascii_case("strategic_region")
                {
                    if let ast::Value::Block(region_entries) = &ass.value.value {
                        for region_entry in region_entries {
                            if let ast::Entry::Assignment(r_ass) = region_entry {
                                if r_ass
                                    .key_text(&script.source)
                                    .eq_ignore_ascii_case("provinces")
                                {
                                    if let ast::Value::Block(prov_entries) = &r_ass.value.value {
                                        for prov_entry in prov_entries {
                                            if let ast::Entry::Value(val) = prov_entry {
                                                if let ast::Value::Number(id) = &val.value {
                                                    let id_u32 = *id as u32;
                                                    if !provs.is_empty()
                                                        && !provs.contains_key(&id_u32)
                                                    {
                                                        diagnostics.push(Diagnostic {
                                                            range: mapper.range(&val.range),
                                                            severity: Some(
                                                                DiagnosticSeverity::WARNING,
                                                            ),
                                                            message: format!(
                                                                "Unknown province ID: {}",
                                                                id_u32
                                                            ),
                                                            ..Default::default()
                                                        });
                                                    }
                                                }
                                            }
                                        }
                                    } else if let ast::Value::TaggedBlock(_, prov_entries, _) =
                                        &r_ass.value.value
                                    {
                                        for prov_entry in prov_entries {
                                            if let ast::Entry::Value(val) = prov_entry {
                                                if let ast::Value::Number(id) = &val.value {
                                                    let id_u32 = *id as u32;
                                                    if !provs.is_empty()
                                                        && !provs.contains_key(&id_u32)
                                                    {
                                                        diagnostics.push(Diagnostic {
                                                            range: mapper.range(&val.range),
                                                            severity: Some(
                                                                DiagnosticSeverity::WARNING,
                                                            ),
                                                            message: format!(
                                                                "Unknown province ID: {}",
                                                                id_u32
                                                            ),
                                                            ..Default::default()
                                                        });
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    fn validate_localization_content(
        &self,
        uri: &Uri,
        content: &str,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        let path_str = uri
            .to_file_path()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        // Use the shared loc parse cache (populated by did_open/did_change/
        // did_save) instead of re-parsing the whole .yml on every validation.
        let cached = self.ensure_loc_cached(uri.as_str(), content, &path_str);
        let (parsed, loc_diagnostics_structural, doc_lang) = (&cached.0, &cached.1, &cached.2);
        let mapper = RangeMapper::new(content);
        let doc_lang_str = doc_lang.clone().unwrap_or_else(|| "unknown".to_string());
        let event_targets = &self.scanner_data.event_targets;
        let scripted_locs = &self.scanner_data.scripted_locs;
        let color_codes = &self.scanner_data.color_codes;
        let dups = &self.scanner_data.duplicated_loc_keys;
        let game_loc_keys = &self.scanner_data.game_loc_keys;

        // BOM problems (zero or multiple UTF-8 BOMs) are only detectable on
        // raw disk bytes — the scan/did_save paths maintain the set. Emit one
        // file-level warning; the editor cannot show where a second BOM ends
        // because VS Code hides it, so line 0 col 0 is the anchor.
        let path_norm = crate::scanner::incremental_scanner::index_key(&path_str);
        if self.scanner_data.bom_issue_loc_files.contains(&path_norm) {
            diagnostics.push(Diagnostic {
                range: tower_lsp_server::ls_types::Range {
                    start: tower_lsp_server::ls_types::Position { line: 0, character: 0 },
                    end: tower_lsp_server::ls_types::Position { line: 0, character: 1 },
                },
                severity: Some(DiagnosticSeverity::ERROR),
                message: "Localization file must start with EXACTLY ONE UTF-8 BOM. \
                          The on-disk file has none (game may not load these strings) \
                          or has several (stray invisible characters corrupt the language header). \
                          Re-save with encoding 'UTF-8 with BOM' after removing any extra BOM bytes."
                    .to_string(),
                code: Some(NumberOrString::String(
                    crate::validation::advanced_validation::LOC_BOM_ISSUE.to_string(),
                )),
                source: Some("Hearts of Modding".to_string()),
                ..Default::default()
            });
        }

        // Add structural diagnostics
        // (d is a &LocDiagnostic from the shared cache — clone the owned fields)
        for d in loc_diagnostics_structural {
            diagnostics.push(Diagnostic {
                range: mapper.range(&d.range),
                severity: Some(match d.severity {
                    ast::DiagnosticSeverity::Error => DiagnosticSeverity::ERROR,
                    ast::DiagnosticSeverity::Warning => DiagnosticSeverity::WARNING,
                    ast::DiagnosticSeverity::Information => DiagnosticSeverity::INFORMATION,
                    ast::DiagnosticSeverity::Hint => DiagnosticSeverity::HINT,
                }),
                message: d.message.clone(),
                code: d.code.clone().map(NumberOrString::String),
                source: Some("Hearts of Modding".to_string()),
                tags: if d.tags.is_empty() {
                    None
                } else {
                    Some(d.tags.iter().map(ast_tag_to_lsp).collect())
                },
                related_information: if d.related_information.is_empty() {
                    None
                } else {
                    Some(
                        d.related_information
                            .iter()
                            .map(ast_related_info_to_lsp)
                            .collect(),
                    )
                },
                ..Default::default()
            });
        }

        // Pre-build these sets once before the entry loop instead of rebuilding
        // them on every iteration (1280 × 610 = 780k+ DashMap lookups per file).
        let color_code_set: std::collections::HashSet<String> =
            color_codes.iter().map(|e| e.key().to_string()).collect();
        // Union country tags with tag-alias keys (SOU, SPA, ...) so loc scopes
        // like [SOU.GetAdjective] validate. See R4-1.
        let mut country_tag_set: std::collections::HashSet<String> = self
            .scanner_data
            .country_tags
            .iter()
            .map(|e| e.key().to_string())
            .collect();
        for e in self.scanner_data.tag_aliases.iter() {
            country_tag_set.insert(e.key().to_string());
        }

        for entry in parsed.values() {
            // No yield needed: workspace scans run on Rayon's dedicated pool,
            // so the LSP runtime never blocks during large loc files.

            // Check for unnecessary version numbers is disabled by default:
            // `:0` is the canonical "new/updated" marker used by Paradox's
            // translation pipeline, so flagging every `:0` is noise (R4-3).
            let _ = entry;

            let mut loc_diagnostics = loc_parser::validate_loc_string(
                entry,
                event_targets,
                scripted_locs,
                &color_code_set,
                &country_tag_set,
                &self.scanner_data.characters,
            );
            if doc_lang_str.eq_ignore_ascii_case("l_english")
                || doc_lang_str.eq_ignore_ascii_case("english")
            {
                loc_diagnostics.extend(loc_parser::validate_loc_spelling(entry));
            }
            for d in loc_diagnostics {
                diagnostics.push(Diagnostic {
                    range: mapper.range(&d.range),
                    severity: Some(match d.severity {
                        ast::DiagnosticSeverity::Error => DiagnosticSeverity::ERROR,
                        ast::DiagnosticSeverity::Warning => DiagnosticSeverity::WARNING,
                        ast::DiagnosticSeverity::Information => DiagnosticSeverity::INFORMATION,
                        ast::DiagnosticSeverity::Hint => DiagnosticSeverity::HINT,
                    }),
                    message: d.message,
                    code: d.code.map(NumberOrString::String),
                    source: Some("Hearts of Modding".to_string()),
                    tags: if d.tags.is_empty() {
                        None
                    } else {
                        Some(d.tags.iter().map(ast_tag_to_lsp).collect())
                    },
                    related_information: if d.related_information.is_empty() {
                        None
                    } else {
                        Some(
                            d.related_information
                                .iter()
                                .map(ast_related_info_to_lsp)
                                .collect(),
                        )
                    },
                    ..Default::default()
                });
            }

            // Check for duplicated localization keys across files
            let is_duplicated = dups.contains(&(doc_lang_str.clone().into(), entry.key.clone()));

            if is_duplicated {
                // If the key exists in the vanilla game's localization files,
                // it's an intentional override — no warning needed.
                let is_game_override =
                    game_loc_keys.contains(&(doc_lang_str.clone().into(), entry.key.clone()));

                if !is_game_override {
                    let loc_map = &self.scanner_data.localization;
                    let mut is_intentional_override = false;
                    if entry.path.contains("replace") {
                        is_intentional_override = true;
                    } else if let Some(existing) = loc_map.get(&entry.key) {
                        if existing.path.contains("replace") {
                            is_intentional_override = true;
                        }
                    }

                    if !is_intentional_override {
                        diagnostics.push(Diagnostic {
                            range: mapper.range(&entry.range),
                            severity: Some(DiagnosticSeverity::WARNING),
                            message: format!("Duplicate localization key found: '{}'. The game will only use one of them unless one is in a 'replace' folder.", entry.key),
                            source: Some("Hearts of Modding".to_string()),
                            code: Some(NumberOrString::String(crate::diagnostic_codes::DUPLICATE_LOC_KEY.to_string())),
                            ..Default::default()
                        });
                    }
                }
            }
        }
    }

    fn check_styling(
        &self,
        content: &str,
        script_opt: Option<&ast::Script>,
        diagnostics: &mut Vec<Diagnostic>,
        is_yaml: bool,
        uri: &str,
    ) {
        // Pre-cache lines for O(1) index lookups — avoids content.lines().nth() O(n) scans
        // that were the main performance bottleneck in styling checks on large files.
        let lines: Vec<&str> = content.lines().collect();

        if !content.is_empty()
            && !content.ends_with('\n')
            && !content.ends_with("\r\n")
            && !uri.ends_with("map/buildings.txt")
        {
            let line_count = lines.len();
            let last_line = lines.last().copied().unwrap_or("");
            let line_idx = if line_count > 0 {
                line_count as u32 - 1
            } else {
                0
            };
            diagnostics.push(Diagnostic {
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
                severity: Some(DiagnosticSeverity::INFORMATION),
                code: Some(NumberOrString::String(
                    crate::diagnostic_codes::styling::EOF_NEWLINE.to_string(),
                )),
                message: "File should end with an empty newline.".to_string(),
                source: Some("Hearts of Modding".to_string()),
                ..Default::default()
            });
        }

        // Combined AST walk: indentations, single-line braces, assignment spacing.
        // Replaces 3 separate recursive walks (compute_expected_indentations,
        // check_single_line_braces, check_assignment_spacing) with a single traversal.
        // Also passes the pre-cached lines slice so helpers get O(1) line lookups.
        let mut expected_indents = HashMap::new();
        let mapper = RangeMapper::new(content);
        if let Some(script) = script_opt {
            Backend::check_styling_ast(
                &script.entries,
                &lines,
                &mapper,
                diagnostics,
                &mut expected_indents,
                0,
            );
        }

        for (line_idx, line) in lines.iter().enumerate() {
            // Skip styling checks for CSV files as they have their own formatting rules
            if uri.ends_with(".csv") {
                continue;
            }
            // 1. Trailing whitespace
            if line.ends_with(' ') || line.ends_with('\t') {
                let trimmed_len = line.trim_end().len();
                let start_col = utf16_len(&line[..trimmed_len]);
                let end_col = utf16_len(line);
                diagnostics.push(Diagnostic {
                    range: Range {
                        start: Position {
                            line: line_idx as u32,
                            character: start_col,
                        },
                        end: Position {
                            line: line_idx as u32,
                            character: end_col,
                        },
                    },
                    severity: Some(DiagnosticSeverity::INFORMATION),
                    code: Some(NumberOrString::String(
                        crate::diagnostic_codes::styling::TRAILING.to_string(),
                    )),
                    message: "Trailing whitespace detected.".to_string(),
                    source: Some("Hearts of Modding".to_string()),
                    ..Default::default()
                });
            }

            // 2. Indentation consistency
            let leading = line
                .chars()
                .take_while(|c| c.is_whitespace())
                .collect::<String>();
            if line.trim().is_empty() {
                continue; // Skip empty lines for indentation checking
            }

            // For YAML localization files, allow flexible indentation after the first tab
            if is_yaml {
                // Skip header line (l_english:)
                let trimmed = line.trim();
                if trimmed.starts_with("l_") && trimmed.contains(':') {
                    continue;
                }

                // Skip comments
                if trimmed.starts_with('#') {
                    continue;
                }

                // For content lines, require at least one tab at the start
                if !leading.is_empty() && !leading.starts_with('\t') {
                    diagnostics.push(Diagnostic {
                        range: Range {
                            start: Position {
                                line: line_idx as u32,
                                character: 0,
                            },
                            end: Position {
                                line: line_idx as u32,
                                character: leading.len() as u32,
                            },
                        },
                        severity: Some(DiagnosticSeverity::INFORMATION),
                        code: Some(NumberOrString::String(
                            crate::diagnostic_codes::styling::INDENT.to_string(),
                        )),
                        message: "Localization entries must start with at least one tab."
                            .to_string(),
                        source: Some("Hearts of Modding".to_string()),
                        ..Default::default()
                    });
                }
                // Allow any additional indentation after the first tab for cosmetic alignment
            } else {
                // Regular script files: strict tab-only indentation
                if let Some(&expected_tabs) = expected_indents.get(&(line_idx as u32)) {
                    let expected_str = "\t".repeat(expected_tabs);
                    if leading != expected_str {
                        let mut data = serde_json::Map::new();
                        data.insert(
                            "expected_tabs".to_string(),
                            serde_json::Value::Number(expected_tabs.into()),
                        );

                        diagnostics.push(Diagnostic {
                            range: Range {
                                start: Position {
                                    line: line_idx as u32,
                                    character: 0,
                                },
                                end: Position {
                                    line: line_idx as u32,
                                    character: leading.len() as u32,
                                },
                            },
                            severity: Some(DiagnosticSeverity::INFORMATION),
                            code: Some(NumberOrString::String(
                                crate::diagnostic_codes::styling::INDENT.to_string(),
                            )),
                            message: format!(
                                "Inconsistent indentation. Expected {} tab(s).",
                                expected_tabs
                            ),
                            source: Some("Hearts of Modding".to_string()),
                            data: Some(serde_json::Value::Object(data)),
                            ..Default::default()
                        });
                    }
                } else if leading.contains(' ') {
                    // Fallback if line wasn't in AST (e.g. unparsed strings or comments)
                    diagnostics.push(Diagnostic {
                        range: Range {
                            start: Position {
                                line: line_idx as u32,
                                character: 0,
                            },
                            end: Position {
                                line: line_idx as u32,
                                character: leading.len() as u32,
                            },
                        },
                        severity: Some(DiagnosticSeverity::INFORMATION),
                        code: Some(NumberOrString::String(
                            crate::diagnostic_codes::styling::INDENT.to_string(),
                        )),
                        message: "Spaces used in indentation. Please use tabs.".to_string(),
                        source: Some("Hearts of Modding".to_string()),
                        ..Default::default()
                    });
                }
            }
        }
    }

    fn check_semantic(
        &self,
        script: &ast::Script,
        diagnostics: &mut Vec<Diagnostic>,
        styling_enabled: bool,
        uri: &str,
    ) {
        let mut comments = Vec::new();
        for entry in &script.entries {
            if let ast::Entry::Comment(c, r) = entry {
                comments.push((*c, r.clone()));
            }
        }

        // Detect file type from URI for scope inference (shared with hover/completion).
        let initial_scope = scope::initial_scope_for_uri(uri);

        let game_path = self.config.game_path();

        // Load workspace roots for texture path resolution (wait-free read;
        // written once at startup in initialize)
        let workspace_roots = self.workspace_roots.load();
        let range_mapper = RangeMapper::new(&script.source);
        let ignored_loc_regex = self.config.ignored_loc_regex();

        // Build validation context
        let ctx = ValidationContext::from_parts(
            &self.scanner_data,
            uri,
            &script.source,
            &range_mapper,
            &comments,
            &ignored_loc_regex,
            game_path,
            styling_enabled,
            self.config.scope_validation_enabled(),
            &workspace_roots,
        );

        // ── Semantic rules ──
        // One registry entry per family; a family's rule and visitor hooks
        // share one id (abilities, provinces, state definitions, events,
        // decisions, ideologies) instead of living in two separate lists.
        let mut registry = rules::registry::semantic_registry(uri, &self.scanner_data);

        // Block-level rules: top-level entries only, NO recursion.
        for spec in &registry {
            if let Some(rule) = &spec.rule {
                rule.check_block(&script.entries, &ctx, diagnostics);
            }
        }

        // ── One AST traversal ──
        // This single walk replaces the old per-rule recursive pattern:
        // check_block (with internal recursion) × N rules
        // + check_entry_semantic (with inline recursion)
        // + check_value_semantic (with recursive entry calls)
        //
        // Now: 1 traversal, N visitor hooks + M check_assignment calls.
        rules::visitor::walk_script(
            &script.entries,
            &mut registry,
            &ctx,
            diagnostics,
            initial_scope,
            false,
        );
    }
}

/// Open-document / closed-batch validation coordinators (compute-pool dispatch,
/// panic isolation, diagnostics publication).
impl Backend {
    /// Validate a batch of CLOSED files from their on-disk contents and publish
    /// the results — the incremental half of the workspace scan. A branch
    /// checkout creates or rewrites files while no tab points at them, and
    /// `validate_document` serves open documents only, so without this a new
    /// file's problems stay invisible until the user opens it, and an external
    /// fix leaves the old Problems-panel entry stale until the next full scan.
    ///
    /// Mirrors `validate_workspace`: one Rayon pass on the compute pool (never
    /// the event loop), then a paced publish phase that skips any URI that was
    /// OPENED while the batch was computing (its buffer is the truth) and keeps
    /// the `workspace_problem_uris` bookkeeping in sync so the next full scan
    /// still owns the eventual clear.
    pub(crate) async fn validate_and_publish_closed(&self, batch: Vec<(Uri, String)>) {
        if batch.is_empty() {
            return;
        }
        use rayon::prelude::*;
        let ctx = ValidationCtx::from_backend(self);
        let results: Vec<(Uri, Vec<Diagnostic>)> =
            match run_in_compute_pool(&self.compute_pool, move || {
                batch
                    .into_par_iter()
                    .map(|(uri, content)| {
                        let diags = ctx.validate_content(&uri, &content, false);
                        (uri, diags)
                    })
                    .collect()
            })
            .await
            {
                Ok(results) => results,
                Err(error) => {
                    self.client
                        .log_message(
                            MessageType::ERROR,
                            format!("Watcher re-validation failed: {error}"),
                        )
                        .await;
                    return;
                }
            };

        for (i, (uri, diagnostics)) in results.into_iter().enumerate() {
            if !self
                .diagnostics
                .publish_workspace_result(uri, diagnostics, &self.documents)
                .await
            {
                continue;
            }
            // Same throttle as the scan: let VS Code drain its socket.
            if i > 0 && i % 100 == 0 {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        }
    }

    pub(crate) async fn validate_document(&self, uri: Uri) {
        let content = match self.documents.get(uri.as_str()) {
            Some(c) => c.value().clone(),
            _ => {
                return;
            }
        };

        // CPU-bound validation runs on the bounded compute pool, not the
        // tokio event loop: a 10 MB large-file validate takes seconds, and
        // blocking the loop here would hang every LSP message (hover,
        // completion, did_change for other files). Clone the validation
        // context (cheap Arc clones) so the closure is `'static`.
        let ctx = ValidationCtx::from_backend(self);
        let uri_for_validation = uri.clone();
        let content_for_validation = content.clone();
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.compute_pool.spawn(move || {
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                ctx.validate_content(&uri_for_validation, &content_for_validation, false)
            }));
            let diagnostics = match res {
                Ok(d) => d,
                Err(panic) => {
                    let msg = if let Some(s) = panic.downcast_ref::<&str>() {
                        (*s).to_string()
                    } else if let Some(s) = panic.downcast_ref::<String>() {
                        s.clone()
                    } else {
                        "unknown panic".to_string()
                    };
                    eprintln!(
                        "[hoi4] validate_content PANICKED for {:?}: {}",
                        uri_for_validation, msg
                    );
                    Vec::new()
                }
            };
            let _ = tx.send(diagnostics);
        });
        let start = std::time::Instant::now();
        // Timeout as defense-in-depth: a stuck validation must never pin the
        // did_open/did_change handler forever. 120s is far beyond any real
        // validation (worst known: ~5s for a 10 MB file).
        let diagnostics = match tokio::time::timeout(std::time::Duration::from_secs(120), rx).await
        {
            Ok(Ok(d)) => d,
            Ok(Err(_)) | Err(_) => {
                eprintln!(
                    "[hoi4] validate_document: oneshot for {} lost or timed out",
                    uri.as_str()
                );
                Vec::new()
            }
        };
        let elapsed = start.elapsed();

        // Log slow validations (>500ms) at DEBUG level so users can
        // diagnose which files are slow without cluttering default INFO.
        if elapsed > std::time::Duration::from_millis(500) {
            let path = uri
                .to_file_path()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default();
            let diag_types: std::collections::HashSet<&str> = diagnostics
                .iter()
                .filter_map(|d| {
                    d.code
                        .as_ref()
                        .and_then(|c| match c {
                            tower_lsp_server::ls_types::NumberOrString::String(s) => {
                                Some(s.as_str())
                            }
                            _ => None,
                        })
                        .or_else(|| {
                            if d.message.contains("styling")
                                || d.message.contains("trailing")
                                || d.message.contains("indent")
                                || d.message.contains("brace")
                            {
                                Some("styling")
                            } else {
                                None
                            }
                        })
                })
                .collect();
            self.log_msg(
                crate::log_level::LogLevel::Debug,
                format!(
                    "Validated {} in {:.1?} — {} diags ({:?})",
                    path,
                    elapsed,
                    diagnostics.len(),
                    diag_types,
                ),
            )
            .await;
        }

        self.diagnostics
            .publish_open_document(uri, diagnostics)
            .await;
    }
}
