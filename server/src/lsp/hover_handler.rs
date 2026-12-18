use crate::Backend;
use crate::document::DocKind;
use crate::parser::ast;
use crate::parser::loc_parser;
use crate::parser::parser;
use crate::scanner::ideology_scanner::IdeologyModifierEntry;
use crate::scope::scope;
use crate::utils::loc_preview::paradox_to_markdown;
use crate::utils::loc_preview::paradox_to_markdown_with_flags;
use crate::utils::modifier_display;
use crate::utils::symbol_search::find_identifier_at;
use crate::validation::modifier_format::format_modifier_value;
use std::sync::Arc;
use tower_lsp_server::jsonrpc::Result;
use tower_lsp_server::ls_types::*;

impl Backend {
    pub(crate) async fn handle_hover(&self, params: HoverParams) -> Result<Option<Hover>> {
        let uri = params
            .text_document_position_params
            .text_document
            .uri
            .to_string();
        let position = params.text_document_position_params.position;
        // Map config resolved against the workspace root CONTAINING this
        // document (multi-root safe), not the server CWD.
        let map_config = self.map_config_for_uri(&uri);

        let color_map = crate::utils::loc_preview::build_color_map(&self.scanner_data);
        // Flag resolver for `@TAG` inline images in loc previews: mod roots
        // shadow the game path (same layering as texture validation).
        let roots = self.workspace_roots.load();
        let game_path = self.config.game_path();
        let resolve_flag = |tag: &str| {
            crate::utils::loc_preview::resolve_flag_image(
                tag,
                &roots,
                game_path.as_deref(),
                &crate::utils::loc_preview::FLAG_CACHE,
            )
        };
        if let Some(view) = self.doc_view(&uri) {
            let content = view.text();
            let mapper = view.range_mapper();
            if view.kind() == DocKind::Loc {
                // Use the shared loc parse cache (populated by did_open/
                // did_change/did_save) — parse_loc_file used to re-parse the
                // whole .yml on every hover.
                let cached = self.ensure_loc_cached(&uri, content, &uri);
                let locs = &cached.0;
                let global_loc = &self.scanner_data.localization;
                // Loc entry columns are byte-based; convert the UTF-16 cursor to
                // byte so hover hits the key/value on multi-byte lines.
                let byte_position = crate::utils::lsp_convert::to_byte_position(content, position);
                for entry in locs.values() {
                    // Check key
                    if byte_position.line == entry.range.start_line
                        && byte_position.character >= entry.range.start_col
                        && byte_position.character <= entry.range.end_col
                    {
                        let mut hover_text = format!(
                            "{}\n\n",
                            crate::utils::loc_preview::localization_heading(&entry.key)
                        );

                        // Add achievement context
                        let achievements = &self.scanner_data.achievements;
                        if entry.key.ends_with("_NAME") {
                            let ach_id = &entry.key[..entry.key.len() - 5];
                            if let Some(ach) = achievements.get(ach_id) {
                                hover_text.push_str(&format!(
                                    "**Context:** Name for {} `{}`\n\n",
                                    if ach.is_ribbon {
                                        "Ribbon"
                                    } else {
                                        "Achievement"
                                    },
                                    ach_id
                                ));
                                hover_text.push_str(&format!(
                                    "Defined in: {}\n\n---\n\n",
                                    self.location_link(&ach.path, Some(ach.range.start_line + 1))
                                ));
                            }
                        } else if entry.key.ends_with("_DESC") {
                            let ach_id = &entry.key[..entry.key.len() - 5];
                            if let Some(ach) = achievements.get(ach_id) {
                                hover_text.push_str(&format!(
                                    "**Context:** Description for {} `{}`\n\n",
                                    if ach.is_ribbon {
                                        "Ribbon"
                                    } else {
                                        "Achievement"
                                    },
                                    ach_id
                                ));
                                hover_text.push_str(&format!(
                                    "Defined in: {}\n\n---\n\n",
                                    self.location_link(&ach.path, Some(ach.range.start_line + 1))
                                ));
                            }
                        }

                        hover_text.push_str(&crate::utils::loc_preview::localization_preview_body(
                            &entry.value,
                            Some(global_loc),
                            Some(&color_map),
                            &resolve_flag,
                        ));

                        return Ok(Some(Hover {
                            contents: HoverContents::Markup(MarkupContent {
                                kind: MarkupKind::Markdown,
                                value: hover_text,
                            }),
                            range: Some(mapper.range(&entry.range)),
                        }));
                    }
                    // Check value
                    if byte_position.line == entry.range.start_line
                        && byte_position.character >= entry.value_start_col
                        && byte_position.character
                            <= entry.value_start_col + entry.value.len() as u32
                    {
                        let mut hover_text = "### 👁️ Localization Preview\n\n".to_string();
                        hover_text.push_str(&paradox_to_markdown_with_flags(
                            &entry.value,
                            Some(global_loc),
                            Some(&color_map),
                            &resolve_flag,
                        ));

                        return Ok(Some(Hover {
                            contents: HoverContents::Markup(MarkupContent {
                                kind: MarkupKind::Markdown,
                                value: hover_text,
                            }),
                            range: Some(mapper.range(&entry.range)),
                        }));
                    }
                }
                return Ok(None);
            } else if uri.ends_with("/map/buildings.txt") || uri.ends_with("\\map\\buildings.txt") {
                if let Some(line) = content.lines().nth(position.line as usize) {
                    let mut hover_text = String::from("### 🏗️ Map Building Definition\n\n");
                    hover_text.push_str("`State ID (integer); building ID (string); X position; Y position; Z position; Rotation; Adjacent sea province (integer)`\n\n---\n\n");

                    let parts: Vec<&str> = line.split(';').collect();
                    if parts.len() >= 7 {
                        let mut current_col = 0;
                        let mut hovered_index = None;
                        for (i, part) in parts.iter().enumerate() {
                            let end_col = current_col + part.len() as u32;
                            if position.character >= current_col && position.character <= end_col {
                                hovered_index = Some(i);
                                break;
                            }
                            current_col = end_col + 1;
                        }

                        match hovered_index {
                            Some(0) => {
                                if let Ok(state_id) = parts[0].parse::<u32>() {
                                    let states = &self.scanner_data.states;
                                    if let Some(state) = states.get(&state_id) {
                                        let loc = &self.scanner_data.localization;
                                        let state_name =
                                            if let Some(loc_entry) = loc.get(state.name.as_str()) {
                                                loc_entry.value.clone()
                                            } else {
                                                state.name.clone()
                                            };
                                        hover_text.push_str(&format!(
                                            "**Hovered:** State ID `{}` (🗺️ {})\n",
                                            state_id, state_name
                                        ));
                                    } else {
                                        hover_text.push_str(&format!(
                                            "**Hovered:** State ID `{}`\n",
                                            state_id
                                        ));
                                    }
                                }
                            }
                            Some(1) => {
                                hover_text.push_str(&format!(
                                    "**Hovered:** Building ID `{}`\n",
                                    parts[1]
                                ));
                            }
                            Some(2) => {
                                hover_text
                                    .push_str(&format!("**Hovered:** X Position `{}`\n", parts[2]));
                            }
                            Some(3) => {
                                hover_text
                                    .push_str(&format!("**Hovered:** Y Position `{}`\n", parts[3]));
                            }
                            Some(4) => {
                                hover_text
                                    .push_str(&format!("**Hovered:** Z Position `{}`\n", parts[4]));
                            }
                            Some(5) => {
                                hover_text
                                    .push_str(&format!("**Hovered:** Rotation `{}`\n", parts[5]));
                            }
                            Some(6) => {
                                if let Ok(prov_id) = parts[6].parse::<u32>() {
                                    let provs = &self.scanner_data.provinces;
                                    if let Some(province) = provs.get(&prov_id) {
                                        hover_text.push_str(&format!("**Hovered:** Adjacent Sea Province `{}` (Coastal: {}, Terrain: {})\n", prov_id, province.is_coastal, province.terrain));
                                    } else {
                                        hover_text.push_str(&format!(
                                            "**Hovered:** Adjacent Sea Province `{}`\n",
                                            prov_id
                                        ));
                                    }
                                }
                            }
                            _ => {}
                        }
                    }

                    return Ok(Some(Hover {
                        contents: HoverContents::Markup(MarkupContent {
                            kind: MarkupKind::Markdown,
                            value: hover_text,
                        }),
                        range: None,
                    }));
                }
                return Ok(None);
            } else if uri.ends_with("/map/unitstacks.txt") || uri.ends_with("\\map\\unitstacks.txt")
            {
                if let Some(line) = content.lines().nth(position.line as usize) {
                    let mut hover_text = String::from("### 🪖 Unit Stack Definition\n\n");
                    hover_text.push_str("`Province ID (integer); Type (integer); X position; Y position; Z position; Rotation; Offset`\n\n---\n\n");

                    let parts: Vec<&str> = line.split(';').collect();
                    if parts.len() >= 7 {
                        let mut current_col = 0;
                        let mut hovered_index = None;
                        for (i, part) in parts.iter().enumerate() {
                            let end_col = current_col + part.len() as u32;
                            if position.character >= current_col && position.character <= end_col {
                                hovered_index = Some(i);
                                break;
                            }
                            current_col = end_col + 1;
                        }

                        match hovered_index {
                            Some(0) => {
                                if let Ok(prov_id) = parts[0].parse::<u32>() {
                                    let provs = &self.scanner_data.provinces;
                                    if let Some(province) = provs.get(&prov_id) {
                                        hover_text.push_str(&format!("**Hovered:** Province ID `{}` (Coastal: {}, Terrain: {})\n", prov_id, province.is_coastal, province.terrain));
                                    } else {
                                        hover_text.push_str(&format!(
                                            "**Hovered:** Province ID `{}`\n",
                                            prov_id
                                        ));
                                    }
                                }
                            }
                            Some(1) => {
                                hover_text
                                    .push_str(&format!("**Hovered:** Stack Type `{}`\n", parts[1]));
                            }
                            Some(2) => {
                                hover_text
                                    .push_str(&format!("**Hovered:** X Position `{}`\n", parts[2]));
                            }
                            Some(3) => {
                                hover_text
                                    .push_str(&format!("**Hovered:** Y Position `{}`\n", parts[3]));
                            }
                            Some(4) => {
                                hover_text
                                    .push_str(&format!("**Hovered:** Z Position `{}`\n", parts[4]));
                            }
                            Some(5) => {
                                hover_text
                                    .push_str(&format!("**Hovered:** Rotation `{}`\n", parts[5]));
                            }
                            Some(6) => {
                                hover_text
                                    .push_str(&format!("**Hovered:** Offset `{}`\n", parts[6]));
                            }
                            _ => {}
                        }
                    }

                    return Ok(Some(Hover {
                        contents: HoverContents::Markup(MarkupContent {
                            kind: MarkupKind::Markdown,
                            value: hover_text,
                        }),
                        range: None,
                    }));
                }
                return Ok(None);
            } else if uri.ends_with("/map/weatherpositions.txt")
                || uri.ends_with("\\map\\weatherpositions.txt")
            {
                if let Some(line) = content.lines().nth(position.line as usize) {
                    let mut hover_text = String::from("### ☁️ Weather Position Definition\n\n");
                    hover_text.push_str("`Strategic Region ID (integer); X position; Y position; Z position; Size (string: small or large)`\n\n---\n\n");

                    let parts: Vec<&str> = line.split(';').collect();
                    if parts.len() >= 5 {
                        let mut current_col = 0;
                        let mut hovered_index = None;
                        for (i, part) in parts.iter().enumerate() {
                            let end_col = current_col + part.len() as u32;
                            if position.character >= current_col && position.character <= end_col {
                                hovered_index = Some(i);
                                break;
                            }
                            current_col = end_col + 1;
                        }

                        match hovered_index {
                            Some(0) => {
                                if let Ok(region_id) = parts[0].parse::<u32>() {
                                    let regions = &self.scanner_data.strategic_regions;
                                    if let Some(region) = regions.get(&region_id) {
                                        let loc = &self.scanner_data.localization;
                                        let region_name = if let Some(loc_entry) =
                                            loc.get(region.name.as_str())
                                        {
                                            loc_entry.value.clone()
                                        } else {
                                            region.name.clone()
                                        };
                                        hover_text.push_str(&format!(
                                            "**Hovered:** Strategic Region ID `{}` (🗺️ {})\n",
                                            region_id, region_name
                                        ));
                                    } else {
                                        hover_text.push_str(&format!(
                                            "**Hovered:** Strategic Region ID `{}`\n",
                                            region_id
                                        ));
                                    }
                                }
                            }
                            Some(1) => {
                                hover_text
                                    .push_str(&format!("**Hovered:** X Position `{}`\n", parts[1]));
                            }
                            Some(2) => {
                                hover_text
                                    .push_str(&format!("**Hovered:** Y Position `{}`\n", parts[2]));
                            }
                            Some(3) => {
                                hover_text
                                    .push_str(&format!("**Hovered:** Z Position `{}`\n", parts[3]));
                            }
                            Some(4) => {
                                hover_text.push_str(&format!("**Hovered:** Size `{}`\n", parts[4]));
                            }
                            _ => {}
                        }
                    }

                    return Ok(Some(Hover {
                        contents: HoverContents::Markup(MarkupContent {
                            kind: MarkupKind::Markdown,
                            value: hover_text,
                        }),
                        range: None,
                    }));
                }
                return Ok(None);
            } else if uri.ends_with("/map/supply_nodes.txt")
                || uri.ends_with("\\map\\supply_nodes.txt")
            {
                let hover_text = String::from(
                    "### 📦 Supply Node Definition\n\n`Level (integer) Province ID (integer)`",
                );
                return Ok(Some(Hover {
                    contents: HoverContents::Markup(MarkupContent {
                        kind: MarkupKind::Markdown,
                        value: hover_text,
                    }),
                    range: None,
                }));
            } else if uri.ends_with("/map/railways.txt") || uri.ends_with("\\map\\railways.txt") {
                let hover_text = String::from(
                    "### 🚂 Railway Definition\n\n`Level (integer) Amount of provinces (integer) List of provinces (space-separated integers)`",
                );
                return Ok(Some(Hover {
                    contents: HoverContents::Markup(MarkupContent {
                        kind: MarkupKind::Markdown,
                        value: hover_text,
                    }),
                    range: None,
                }));
            } else if uri.ends_with(&map_config.adjacencies) {
                if let Some(line) = content.lines().nth(position.line as usize) {
                    let mut hover_text = String::from("### 🚢 Adjacency Definition\n\n");
                    hover_text.push_str("`Start province ID; End province ID; Adjacency type; Through province ID; Starting X; Starting Y; Ending X; Ending Y; Adjacency rule; Comment`\n\n---\n\n");

                    let parts: Vec<&str> = line.split(';').collect();
                    if parts.len() >= 2 {
                        let mut current_col = 0;
                        let mut hovered_index = None;
                        for (i, part) in parts.iter().enumerate() {
                            let end_col = current_col + part.len() as u32;
                            if position.character >= current_col && position.character <= end_col {
                                hovered_index = Some(i);
                                break;
                            }
                            current_col = end_col + 1;
                        }

                        match hovered_index {
                            Some(0) | Some(1) | Some(3) => {
                                let label = match hovered_index {
                                    Some(0) => "Start Province ID",
                                    Some(1) => "End Province ID",
                                    _ => "Through Province ID",
                                };
                                if let Ok(prov_id) = parts[hovered_index.unwrap()].parse::<u32>() {
                                    let provs = &self.scanner_data.provinces;
                                    if let Some(province) = provs.get(&prov_id) {
                                        hover_text.push_str(&format!(
                                            "**Hovered:** {} `{}` (Terrain: {}, Type: {})\n",
                                            label, prov_id, province.terrain, province.prov_type
                                        ));
                                    } else {
                                        hover_text.push_str(&format!(
                                            "**Hovered:** {} `{}`\n",
                                            label, prov_id
                                        ));
                                    }
                                }
                            }
                            Some(2) => {
                                hover_text.push_str(&format!(
                                    "**Hovered:** Adjacency Type `{}`\n",
                                    parts[2]
                                ));
                            }
                            Some(4) => {
                                hover_text
                                    .push_str(&format!("**Hovered:** Starting X `{}`\n", parts[4]));
                            }
                            Some(5) => {
                                hover_text
                                    .push_str(&format!("**Hovered:** Starting Y `{}`\n", parts[5]));
                            }
                            Some(6) => {
                                hover_text
                                    .push_str(&format!("**Hovered:** Ending X `{}`\n", parts[6]));
                            }
                            Some(7) => {
                                hover_text
                                    .push_str(&format!("**Hovered:** Ending Y `{}`\n", parts[7]));
                            }
                            Some(8) => {
                                let rule_name = parts[8].trim();
                                if !rule_name.is_empty() {
                                    let rules = &self.scanner_data.adjacency_rules;
                                    if let Some(rule) = rules.get(rule_name) {
                                        let mut rule_info = format!(
                                            "**Hovered:** Adjacency Rule `{}`\n",
                                            rule_name
                                        );
                                        if !rule.required_provinces.is_empty() {
                                            rule_info.push_str(&format!(
                                                "- Required Provinces: `{:?}`\n",
                                                rule.required_provinces
                                            ));
                                        }
                                        if let Some(icon) = rule.icon {
                                            rule_info.push_str(&format!("- Icon ID: `{}`\n", icon));
                                        }
                                        hover_text.push_str(&rule_info);
                                    } else {
                                        hover_text.push_str(&format!(
                                            "**Hovered:** Adjacency Rule `{}`\n",
                                            rule_name
                                        ));
                                    }
                                } else {
                                    hover_text.push_str("**Hovered:** Adjacency Rule (None)\n");
                                }
                            }
                            Some(9) => {
                                hover_text
                                    .push_str(&format!("**Hovered:** Comment `{}`\n", parts[9]));
                            }
                            _ => {}
                        }
                    }

                    return Ok(Some(Hover {
                        contents: HoverContents::Markup(MarkupContent {
                            kind: MarkupKind::Markdown,
                            value: hover_text,
                        }),
                        range: None,
                    }));
                }
                return Ok(None);
            } else if uri.ends_with(&map_config.definitions) {
                if let Some(line) = content.lines().nth(position.line as usize) {
                    let mut hover_text = String::from("### 🗺️ Province Definition\n\n");
                    hover_text.push_str("`Province ID; R; G; B; Province type; Coastal status; Terrain; Continent`\n\n---\n\n");

                    let parts: Vec<&str> = line.split(';').collect();
                    if parts.len() >= 8 {
                        let mut current_col = 0;
                        let mut hovered_index = None;
                        for (i, part) in parts.iter().enumerate() {
                            let end_col = current_col + part.len() as u32;
                            if position.character >= current_col && position.character <= end_col {
                                hovered_index = Some(i);
                                break;
                            }
                            current_col = end_col + 1;
                        }

                        match hovered_index {
                            Some(0) => {
                                hover_text.push_str(&format!(
                                    "**Hovered:** Province ID `{}`\n",
                                    parts[0]
                                ));
                            }
                            Some(1) => {
                                hover_text.push_str(&format!("**Hovered:** Red `{}`\n", parts[1]));
                            }
                            Some(2) => {
                                hover_text
                                    .push_str(&format!("**Hovered:** Green `{}`\n", parts[2]));
                            }
                            Some(3) => {
                                hover_text.push_str(&format!("**Hovered:** Blue `{}`\n", parts[3]));
                            }
                            Some(4) => {
                                hover_text.push_str(&format!(
                                    "**Hovered:** Province Type `{}` (land, sea, or lake)\n",
                                    parts[4]
                                ));
                            }
                            Some(5) => {
                                hover_text.push_str(&format!(
                                    "**Hovered:** Coastal Status `{}` (true or false)\n",
                                    parts[5]
                                ));
                            }
                            Some(6) => {
                                hover_text
                                    .push_str(&format!("**Hovered:** Terrain `{}`\n", parts[6]));
                            }
                            Some(7) => {
                                hover_text.push_str(&format!(
                                    "**Hovered:** Continent ID `{}`\n",
                                    parts[7]
                                ));
                            }
                            _ => {}
                        }
                    }

                    return Ok(Some(Hover {
                        contents: HoverContents::Markup(MarkupContent {
                            kind: MarkupKind::Markdown,
                            value: hover_text,
                        }),
                        range: None,
                    }));
                }
                return Ok(None);
            } else if uri.ends_with(".csv") {
                return Ok(None); // Skip CSV files for script hover
            }

            {
                let (script, _) = self.ensure_ast_cached(&uri).unwrap_or_else(|| {
                    let (s, e) = parser::parse_script(content);
                    (Arc::new(s), e)
                });
                let initial_scope = scope::initial_scope_for_uri(&uri);
                let mut scope_stack = scope::ScopeStack::new(initial_scope);
                let achievements = &self.scanner_data.achievements;
                let sctx = scope::ScopeCtx::new(
                    &uri,
                    Some(&self.scanner_data.event_targets),
                    Some(&self.scanner_data.characters),
                    Some(achievements),
                    Some(&self.scanner_data.variables),
                )
                .with_unit_types(Some(&self.scanner_data.unit_types))
                .with_arrays(Some(&self.scanner_data.arrays));
                if let Some((identifier, final_scopes, assigned_value, context_key)) =
                    find_identifier_at(&script, position, &mut scope_stack, &sctx)
                {
                    let mut hover_text = String::new();
                    let context_key_lower = context_key.as_ref().map(|s| s.to_ascii_lowercase());

                    fn push_section(full_text: &mut String, section: &str) {
                        if !full_text.is_empty() && !full_text.ends_with("---\n\n") {
                            full_text.push_str("\n\n---\n\n");
                        }
                        full_text.push_str(section);
                    }

                    // Show scope stack
                    let is_music = final_scopes.iter().any(|s| {
                        *s == scope::Scope::MusicTrack || *s == scope::Scope::MusicStation
                    });
                    let is_achievement = final_scopes
                        .iter()
                        .any(|s| *s == scope::Scope::Achievement || *s == scope::Scope::Ribbon);

                    let mut scope_text = String::from(if is_music {
                        "### 🎵 Music Definition Stack\n"
                    } else if is_achievement {
                        "### 🏆 Achievement Context Stack\n"
                    } else {
                        "### 🔍 Scope Stack\n"
                    });

                    for (i, s) in final_scopes.iter().enumerate() {
                        if i > 0 {
                            scope_text.push_str(" > ");
                        }
                        scope_text.push_str(s.as_str());
                    }
                    push_section(&mut hover_text, &scope_text);

                    // Documented parameter of the enclosing block (e.g.
                    // `days` inside `add_timed_idea = { ... }`), from the
                    // block data — not a generic trigger/effect/modifier.
                    // Hovering a param VALUES (e.g. an idea ref `SPE_x`) does
                    // not match a param name, so it falls through to the
                    // entity checks below. Dual-shape keys resolve against
                    // the table matching THIS file (`title` of a
                    // `country_event` definition in events/ vs `days` of the
                    // invocation effect elsewhere); instance-scoped bodies
                    // (decision instances, idea entries, character entries)
                    // resolve against the document's schema and display it as
                    // the owner.
                    let cat_names = self.file_category_names(&uri);
                    let chain = crate::scope::scope_context::find_enclosing_block_key_chain(
                        &script, position,
                    );
                    let param_with_owner = context_key
                        .as_deref()
                        .and_then(|pk| {
                            crate::data::hoi4_data::lookup_parameter_in_file(
                                pk,
                                &identifier,
                                &cat_names,
                                chain.len() == 1,
                            )
                            .map(|p| (pk.to_string(), p))
                        })
                        .or_else(|| {
                            let schema = if crate::data::hoi4_data::is_instance_scoped_body(
                                &chain, &cat_names,
                            ) {
                                crate::data::hoi4_data::instance_scoped_schema_name(&cat_names)
                            } else if crate::data::hoi4_data::is_trait_definition_body(
                                &chain, &cat_names,
                            ) {
                                Some("leader_trait")
                            } else if crate::data::hoi4_data::is_equipment_body(&chain, &cat_names)
                            {
                                Some("equipment")
                            } else if crate::data::hoi4_data::is_equipment_bonus_group(
                                &chain, &cat_names,
                            ) {
                                Some("equipment_bonus_group")
                            } else {
                                None
                            };
                            schema.and_then(|name| {
                                crate::data::hoi4_data::lookup_definition(name)
                                    .and_then(|d| {
                                        d.parameters.get(&identifier).or_else(|| {
                                            d.parameters.get(&identifier.to_ascii_lowercase())
                                        })
                                    })
                                    .map(|p| (name.to_string(), p))
                            })
                        });
                    if let Some((param_owner, param)) = param_with_owner {
                        let mut p_text =
                            format!("### 🧩 Parameter: `{}` of `{}`\n", identifier, param_owner);
                        if !param.description.is_empty() {
                            p_text.push_str(&format!("\n{}", param.description));
                        }
                        if !param.param_type.is_empty() {
                            p_text.push_str(&format!(
                                "\n\n**Type:** `{}`{}",
                                param.param_type,
                                if param.optional { " · optional" } else { "" }
                            ));
                        }
                        if param.repeated {
                            p_text.push_str(" · may repeat");
                        }
                        push_section(&mut hover_text, &p_text);
                    }

                    // Achievement specialized hover
                    if let Some(achievement) = achievements.get(identifier.as_str()) {
                        let mut ach_text = if achievement.is_ribbon {
                            format!("### 🎀 Ribbon: `{}`\n", identifier)
                        } else {
                            format!("### 🏆 Achievement: `{}`\n", identifier)
                        };

                        let loc = &self.scanner_data.localization;

                        let name_key = format!("{}_NAME", identifier);
                        if let Some(name_loc) = loc.get(name_key.as_str()) {
                            ach_text.push_str(&format!(
                                "\n**Name (`{}`):** {}\n",
                                name_key,
                                paradox_to_markdown(&name_loc.value, Some(loc), Some(&color_map))
                            ));
                        } else {
                            ach_text.push_str(&format!("\n**Name:** *Missing `{}`*\n", name_key));
                        }

                        let desc_key = format!("{}_DESC", identifier);
                        if let Some(desc_loc) = loc.get(desc_key.as_str()) {
                            ach_text.push_str(&format!(
                                "\n**Description (`{}`):** {}\n",
                                desc_key,
                                paradox_to_markdown(&desc_loc.value, Some(loc), Some(&color_map))
                            ));
                        } else {
                            ach_text.push_str(&format!(
                                "\n**Description:** *Missing `{}`*\n",
                                desc_key
                            ));
                        }

                        ach_text.push_str(&format!(
                            "\n---\nDefined in: {}",
                            self.location_link(
                                &achievement.path,
                                Some(achievement.range.start_line + 1)
                            )
                        ));
                        push_section(&mut hover_text, &ach_text);
                    }

                    // Technology hover — name loc, year/cost, category + folder,
                    // and tree relationships from the dep graph.
                    if let Some(tech) = self.scanner_data.technologies.get(identifier.as_str()) {
                        let tech = tech.resolve();
                        let mut t_text = format!("### 🔬 Technology: `{}`\n", identifier);

                        let loc = &self.scanner_data.localization;
                        let name_key = identifier.as_str();
                        if let Some(name_loc) = loc.get(name_key) {
                            t_text.push_str(&format!(
                                "\n**Name:** {}",
                                paradox_to_markdown(&name_loc.value, Some(loc), Some(&color_map))
                            ));
                        }

                        if let Some(year) = tech.start_year {
                            t_text.push_str(&format!("\n**Start year:** {}", year));
                        }
                        if let Some(cost) = tech.research_cost {
                            t_text.push_str(&format!("\n**Research cost:** {}", cost));
                        }
                        if !tech.categories.is_empty() {
                            t_text.push_str(&format!(
                                "\n**Categories:** {}",
                                tech.categories.join(", ")
                            ));
                        }
                        if let Some(folder) = &tech.folder {
                            t_text.push_str(&format!("\n**Folder:** `{}`", folder));
                        }
                        if !tech.leads_to_tech.is_empty() {
                            t_text.push_str(&format!(
                                "\n**Leads to:** {}",
                                tech.leads_to_tech.join(", ")
                            ));
                        }
                        if !tech.dependencies.is_empty() {
                            t_text.push_str(&format!(
                                "\n**Dependencies:** {}",
                                tech.dependencies.join(", ")
                            ));
                        }
                        if !tech.xor.is_empty() {
                            t_text.push_str(&format!(
                                "\n**Mutually exclusive with:** {}",
                                tech.xor.join(", ")
                            ));
                        }
                        if !tech.enable_subunits.is_empty() {
                            t_text.push_str(&format!(
                                "\n**Enables subunits:** {}",
                                tech.enable_subunits.join(", ")
                            ));
                        }
                        if !tech.enable_equipments.is_empty() {
                            t_text.push_str(&format!(
                                "\n**Enables equipment:** {}",
                                tech.enable_equipments.join(", ")
                            ));
                        }

                        // Tree context: which techs lead here
                        let callers = self.scanner_data.tech_dep_graph.callers_of(&identifier);
                        if !callers.is_empty() {
                            t_text.push_str(&format!(
                                "\n\n**Prerequisites of:** {}",
                                callers.join(", ")
                            ));
                        }

                        t_text.push_str(&format!(
                            "\n\n---\nDefined in: {}",
                            self.location_link(&tech.path, Some(tech.range.start_line + 1))
                        ));
                        push_section(&mut hover_text, &t_text);
                    }

                    // Technology tag (category/folder) hover
                    if let Some(tag) = self.scanner_data.technology_tags.get(identifier.as_str()) {
                        use crate::scanner::technology_tags_scanner::TechnologyTagKind;
                        let tag = tag.resolve();
                        let kind_label = match tag.tag_kind {
                            TechnologyTagKind::Category => "Technology Category",
                            TechnologyTagKind::Folder => "Technology Folder",
                        };
                        let mut tg_text = format!("### 🗂️ {}: `{}`\n", kind_label, identifier);
                        if let Some(ledger) = &tag.ledger {
                            tg_text.push_str(&format!("\n**Ledger:** {}", ledger));
                        }
                        if tag.doctrine {
                            tg_text.push_str("\n**Doctrine folder:** yes");
                        }
                        tg_text.push_str(&format!(
                            "\n\n---\nDefined in: {}",
                            self.location_link(&tag.path, Some(tag.range.start_line + 1))
                        ));
                        push_section(&mut hover_text, &tg_text);
                    }

                    // Check for states
                    let mut id_opt = None;
                    if let Some(ast::Value::Number(n)) = &assigned_value {
                        id_opt = Some(*n as u32);
                    } else if let Ok(n) = identifier.parse::<u32>() {
                        id_opt = Some(n);
                    }

                    if let Some(id) = id_opt {
                        let states = &self.scanner_data.states;
                        if let Some(state) = states.get(&id) {
                            // To prevent false positives, we only show this if the identifier is explicitly related to states
                            // Or if the identifier *is* the number (meaning it's an element in an array, like in any_state_of)
                            let ident_lower = identifier.to_ascii_lowercase();
                            let is_state_key = ident_lower.contains("state")
                                || ident_lower.contains("capital")
                                || (ident_lower == "id"
                                    && context_key_lower.as_deref() == Some("state"))
                                || ident_lower == "add_core_of"
                                || ident_lower == "add_claim_by"
                                || (identifier.parse::<u32>().is_ok()
                                    && context_key_lower
                                        .as_ref()
                                        .is_some_and(|ck| ck.contains("state")));

                            if is_state_key {
                                let loc = &self.scanner_data.localization;
                                let state_name =
                                    if let Some(loc_entry) = loc.get(state.name.as_str()) {
                                        paradox_to_markdown(
                                            &loc_entry.value,
                                            Some(loc),
                                            Some(&color_map),
                                        )
                                    } else {
                                        state.name.clone()
                                    };

                                push_section(
                                    &mut hover_text,
                                    &format!(
                                        "### 🗺️ State: {}\n\nID: `{}`\n\nDefined in: {}",
                                        state_name,
                                        id,
                                        self.location_link(
                                            &state.path,
                                            Some(state.range.start_line + 1)
                                        )
                                    ),
                                );
                            }
                        }

                        let provinces = &self.scanner_data.provinces;
                        if let Some(province) = provinces.get(&id) {
                            let ident_lower = identifier.to_ascii_lowercase();
                            let is_province_key = ident_lower.contains("province")
                                || ident_lower == "victory_points"
                                || (identifier.parse::<u32>().is_ok()
                                    && context_key_lower.as_ref().is_some_and(|ck| {
                                        ck.contains("province") || ck == "victory_points"
                                    }));

                            if is_province_key {
                                let mut text = format!("### 📍 Province: {}\n\n", id);
                                text.push_str(&format!("**Terrain:** `{}`\n", province.terrain));
                                text.push_str(&format!("**Type:** `{}`\n", province.prov_type));
                                text.push_str(&format!(
                                    "**Coastal:** {}\n",
                                    if province.is_coastal { "Yes" } else { "No" }
                                ));
                                text.push_str(&format!(
                                    "**Continent:** `{}`\n",
                                    province.continent
                                ));
                                text.push_str(&format!(
                                    "**Color (RGB):** `{}, {}, {}`\n",
                                    province.rgb.0, province.rgb.1, province.rgb.2
                                ));
                                text.push_str(&format!(
                                    "\nDefined in: {}",
                                    self.location_link(
                                        &province.path,
                                        Some(province.range.start_line + 1)
                                    )
                                ));
                                push_section(&mut hover_text, &text);
                            }
                        }

                        let regions = &self.scanner_data.strategic_regions;
                        if let Some(region) = regions.get(&id) {
                            let ident_lower = identifier.to_ascii_lowercase();
                            let is_region_key = ident_lower.contains("strategic_region")
                                || (ident_lower == "id"
                                    && context_key_lower.as_deref() == Some("strategic_region"))
                                || (identifier.parse::<u32>().is_ok()
                                    && context_key_lower
                                        .as_ref()
                                        .is_some_and(|ck| ck.contains("strategic_region")));

                            if is_region_key {
                                let loc = &self.scanner_data.localization;
                                let region_name =
                                    if let Some(loc_entry) = loc.get(region.name.as_str()) {
                                        loc_entry.value.clone()
                                    } else {
                                        region.name.clone()
                                    };

                                let mut text = format!(
                                    "### 🗺️ Strategic Region: {}\n\nID: `{}`\n\n",
                                    region_name, id
                                );
                                if let Some(weather) = &region.weather {
                                    text.push_str(&format!("**Weather:** `{}`\n", weather));
                                }
                                if let Some(naval) = &region.naval_terrain {
                                    text.push_str(&format!("**Naval Terrain:** `{}`\n", naval));
                                }
                                text.push_str(&format!(
                                    "**Provinces:** `{}`\n",
                                    region.provinces.len()
                                ));
                                text.push_str(&format!(
                                    "\nDefined in: {}",
                                    self.location_link(
                                        &region.path,
                                        Some(region.range.start_line + 1)
                                    )
                                ));
                                push_section(&mut hover_text, &text);
                            }
                        }
                    }

                    // Check triggers/effects/modifiers from hardcoded data
                    if let Some(entity) = crate::TRIGGERS.get(identifier.as_str()) {
                        push_section(
                            &mut hover_text,
                            &format!("### 🔍 Trigger: {}\n\n{}", entity.name, entity.description),
                        );
                    } else if let Some(entity) = crate::EFFECTS.get(identifier.as_str()) {
                        push_section(
                            &mut hover_text,
                            &format!("### ⚡ Effect: {}\n\n{}", entity.name, entity.description),
                        );
                    } else if context_key_lower.as_deref() == Some("rules")
                        && let Some(description) =
                            crate::data::ideology_schema::ideology_rule_description(&identifier)
                    {
                        push_section(
                            &mut hover_text,
                            &format!("### 🗳️ Ideology rule: `{}`\n\n{}", identifier, description),
                        );
                    } else if let Some(entity) = crate::MODIFIERS.get(identifier.as_str()) {
                        let mut m_text =
                            format!("### 📊 Modifier: {}\n\n{}", entity.name, entity.description);
                        // Show scope applicability if known
                        let scopes = &entity.scopes;
                        if !scopes.usage.is_empty() {
                            let scope_names: Vec<String> =
                                scopes.usage.iter().map(|s| format!("{:?}", s)).collect();
                            m_text.push_str(&format!("\n\n**Scopes:** {}", scope_names.join(", ")));
                        }
                        if !scopes.usage_restriction.is_empty() {
                            m_text.push_str(&format!(
                                "\n**Restriction:** {}",
                                scopes.usage_restriction
                            ));
                        }
                        push_section(&mut hover_text, &m_text);
                    } else if let Some(def) =
                        crate::data::hoi4_data::lookup_definition(identifier.as_str())
                    {
                        push_section(
                            &mut hover_text,
                            &format!(
                                "### 🧱 Definition block: {}\n\n{}",
                                def.name, def.description
                            ),
                        );
                    } else if crate::SCOPES.contains(&identifier.to_uppercase().as_str()) {
                        let up = identifier.to_uppercase();
                        // Try JSON scope description first (Country/State/Character/Unit/Global)
                        let scope_desc = crate::data::hoi4_data::get_scope_info()
                            .get(&up)
                            .map(|s| s.description.as_str()).filter(|d| !d.is_empty())
                            .map(|d| d.to_string())
                            .unwrap_or_else(|| match up.as_str() {
                                "ROOT" => "The root scope of the current script context (usually the country the script is running for).".to_string(),
                                "FROM" => "The scope that invoked the current effect/trigger (context-dependent; often the source country, state, or character).".to_string(),
                                "PREV" => "The previous scope before the last scope change.".to_string(),
                                "THIS" => "The current scope.".to_string(),
                                "OWNER" => "The owner of the current scope (e.g. state owner when in state scope, country owner in character scope).".to_string(),
                                "CONTROLLER" => "The controller of the current state scope.".to_string(),
                                "CAPITAL_SCOPE" => "The capital state scope of the current country.".to_string(),
                                "OVERLORD" => "The overlord country of the current subject country.".to_string(),
                                "FACTION_LEADER" => "The leader country of the current country's faction.".to_string(),
                                _ => "Standard Paradox scope token.".to_string(),
                            });
                        push_section(
                            &mut hover_text,
                            &format!("### 🎯 Scope: {}\n\n{}", up, scope_desc),
                        );
                    } else if crate::LOC_COMMANDS.contains(&identifier.as_str()) {
                        push_section(
                            &mut hover_text,
                            &format!(
                                "### 🛠️ Localization Command: {}\n\nStandard localization command.",
                                identifier
                            ),
                        );
                    }

                    // Check localization — exact key match only.
                    // (A `{key}:`-prefixed fallback scan used to live here:
                    // stored loc keys are the text before the first `:` — e.g.
                    // `foo` from `foo:0 "..."` — so they can never contain `:`
                    // and the scan was O(N) dead work on every hover that
                    // missed the exact key.)
                    let loc = &self.scanner_data.localization;
                    let entry: Option<loc_parser::LocEntry> = loc
                        .get(identifier.as_str())
                        .map(|e| e.value().resolve().clone());

                    if let Some(e) = entry {
                        let text = crate::utils::loc_preview::localization_entry_markdown(
                            &e.key,
                            &e.value,
                            Some(loc),
                            Some(&color_map),
                            &|_| None,
                        );
                        push_section(&mut hover_text, &text);
                    } else {
                        // Check scripted triggers
                        let st = &self.scanner_data.scripted_triggers;
                        if let Some(entity) = st.get(identifier.as_str()) {
                            push_section(
                                &mut hover_text,
                                &format!(
                                    "### 📜 Scripted Trigger: {}\n\nDefined in: {}",
                                    identifier,
                                    self.location_link(
                                        &entity.path,
                                        Some(entity.range.start_line + 1)
                                    )
                                ),
                            );
                        } else {
                            // Check scripted effects
                            let se = &self.scanner_data.scripted_effects;
                            if let Some(entity) = se.get(identifier.as_str()) {
                                push_section(
                                    &mut hover_text,
                                    &format!(
                                        "### 🛠️ Scripted Effect: {}\n\nDefined in: {}",
                                        identifier,
                                        self.location_link(
                                            &entity.path,
                                            Some(entity.range.start_line + 1)
                                        )
                                    ),
                                );
                            } else {
                                // Check scripted locs
                                let sl = &self.scanner_data.scripted_locs;
                                if let Some(loc) = sl.get(identifier.as_str()) {
                                    push_section(
                                        &mut hover_text,
                                        &format!(
                                            "### 📝 Scripted Localisation: {}\n\nDefined in: {}",
                                            identifier,
                                            self.location_link(
                                                &loc.path,
                                                Some(loc.range.start_line + 1)
                                            )
                                        ),
                                    );
                                }
                            }
                        }
                    }

                    // Check ideologies
                    let id_map = &self.scanner_data.ideologies;
                    if let Some(ideology) = id_map.get(identifier.as_str()) {
                        let mut ideology_text = format!(
                            "### 🗳️ Ideology: {}\n\nDefined in: {}\n\nSub-ideologies: {}",
                            ideology.name,
                            self.location_link(&ideology.path, Some(ideology.range.start_line + 1)),
                            ideology.sub_ideologies.join(", ")
                        );
                        if !ideology.rules.is_empty() {
                            let rules = ideology
                                .rules
                                .iter()
                                .map(|r| match &r.value {
                                    Some(v) => format!("{} = {}", r.name, v),
                                    None => r.name.clone(),
                                })
                                .collect::<Vec<_>>()
                                .join(", ");
                            ideology_text.push_str(&format!("\n\n**Rules:** {}", rules));
                        }
                        if !ideology.modifiers.is_empty() {
                            ideology_text.push_str(&format!(
                                "\n\n**Modifiers:** {}",
                                format_ideology_modifiers(&ideology.modifiers)
                            ));
                        }
                        if !ideology.faction_modifiers.is_empty() {
                            ideology_text.push_str(&format!(
                                "\n\n**Faction modifiers:** {}",
                                format_ideology_modifiers(&ideology.faction_modifiers)
                            ));
                        }
                        if !ideology.fields.is_empty() {
                            let fields = ideology
                                .fields
                                .iter()
                                .map(|f| match &f.value {
                                    Some(v) => format!("{} = {}", f.name, v),
                                    None => f.name.clone(),
                                })
                                .collect::<Vec<_>>()
                                .join(", ");
                            ideology_text.push_str(&format!("\n\n**Fields:** {}", fields));
                        }
                        push_section(&mut hover_text, &ideology_text);
                    }

                    // Check sub-ideologies
                    let sid_map = &self.scanner_data.sub_ideologies;
                    if let Some(entry) = sid_map.get(identifier.as_str()) {
                        let (parent, range, path) = entry.value().resolve();
                        let mut sub_text = format!(
                            "### 🗳️ Sub-Ideology: {}\n\nParent Ideology: `{}`\n\nDefined in: {}",
                            identifier,
                            parent,
                            self.location_link(path, Some(range.start_line + 1))
                        );
                        if let Some(ideology) = id_map.get(parent.as_ref())
                            && let Some(details) =
                                ideology.sub_ideology_details.get(identifier.as_str())
                        {
                            if let Some([r, g, b]) = details.color {
                                sub_text.push_str(&format!("\n\nColor: rgb({}, {}, {})", r, g, b));
                            }
                            if let Some(selected) = details.can_be_randomly_selected {
                                sub_text.push_str(&format!(
                                    "\n\nRandomly selected: {}",
                                    if selected { "yes" } else { "no" }
                                ));
                            }
                        }
                        push_section(&mut hover_text, &sub_text);
                    }

                    // Check intelligence operations
                    let op_map = &self.scanner_data.operations;
                    if let Some(operation) = op_map.get(identifier.as_str()) {
                        let mut op_text = format!(
                            "### 🕵️ Operation: {}\n\nDefined in: {}",
                            operation.name,
                            self.location_link(
                                &operation.path,
                                Some(operation.range.start_line + 1)
                            )
                        );
                        let field = |name: &str| {
                            operation
                                .fields
                                .iter()
                                .find(|f| f.name.eq_ignore_ascii_case(name))
                                .and_then(|f| f.value.as_deref())
                        };
                        if let Some(days) = field("days") {
                            op_text.push_str(&format!("\n\nDuration: {} days", days));
                        }
                        if let Some(operatives) = field("operatives") {
                            op_text.push_str(&format!("\n\nOperatives: {}", operatives));
                        }
                        if let Some(network) = field("network_strength") {
                            op_text.push_str(&format!("\n\nNetwork strength: {}", network));
                        }
                        if let Some(risk) = field("risk_chance") {
                            op_text.push_str(&format!("\n\nRisk chance: {}", risk));
                        }
                        if !operation.phases.is_empty() {
                            let phases = operation
                                .phases
                                .iter()
                                .map(|phase| phase.name.as_str())
                                .collect::<Vec<_>>()
                                .join(", ");
                            op_text.push_str(&format!("\n\n**Phases:** {}", phases));
                        }
                        if !operation.awarded_tokens.is_empty() {
                            let tokens = operation
                                .awarded_tokens
                                .iter()
                                .map(|token| token.name.as_str())
                                .collect::<Vec<_>>()
                                .join(", ");
                            op_text.push_str(&format!("\n\n**Awarded tokens:** {}", tokens));
                        }
                        if !operation.required_tokens.is_empty() {
                            let tokens = operation
                                .required_tokens
                                .iter()
                                .map(|token| token.name.as_str())
                                .collect::<Vec<_>>()
                                .join(", ");
                            op_text.push_str(&format!("\n\n**Required tokens:** {}", tokens));
                        }
                        push_section(&mut hover_text, &op_text);
                    }

                    // Check operation phases
                    let phase_map = &self.scanner_data.operation_phases;
                    if let Some(phase) = phase_map.get(identifier.as_str()) {
                        push_section(
                            &mut hover_text,
                            &format!(
                                "### 🕵️ Operation Phase: {}\n\nDefined in: {}",
                                phase.name,
                                self.location_link(&phase.path, Some(phase.range.start_line + 1))
                            ),
                        );
                    }

                    // Check operation tokens
                    let token_map = &self.scanner_data.operation_tokens;
                    if let Some(token) = token_map.get(identifier.as_str()) {
                        push_section(
                            &mut hover_text,
                            &format!(
                                "### 🕵️ Operation Token: {}\n\nDefined in: {}",
                                token.name,
                                self.location_link(&token.path, Some(token.range.start_line + 1))
                            ),
                        );
                    }

                    // Check traits
                    let t_map = &self.scanner_data.traits;
                    if let Some(trait_info) = t_map.get(identifier.as_str()) {
                        push_section(
                            &mut hover_text,
                            &format!(
                                "### 🎖️ Trait: {}\n\nType: `{}`\n\nDefined in: {}",
                                trait_info.name,
                                trait_info.trait_type,
                                self.location_link(
                                    &trait_info.path,
                                    Some(trait_info.range.start_line + 1)
                                )
                            ),
                        );
                    }

                    // Check sprites
                    let s_map = &self.scanner_data.sprites;
                    if let Some(sprite) = s_map.get(identifier.as_str()) {
                        let mut texture_link = sprite.texture_file.clone();
                        // Attempt to resolve texture path relative to root
                        let gfx_path = std::path::Path::new(&*sprite.path);
                        let mut root = gfx_path.parent();
                        while let Some(r) = root {
                            if r.join("interface").exists() || r.join("common").exists() {
                                let full_texture = r.join(&sprite.texture_file);
                                if full_texture.exists() {
                                    texture_link =
                                        self.make_file_link(&full_texture.to_string_lossy());
                                    break;
                                }
                            }
                            root = r.parent();
                        }

                        // No `Defined in:` line here: the value's DocumentLink
                        // tooltip already carries the definition file:line and
                        // VS Code renders it inside the same hover box, so the
                        // old line showed the location twice.
                        push_section(
                            &mut hover_text,
                            &format!(
                                "### 🖼️ Sprite: {}\n\nTexture: {}",
                                sprite.name, texture_link
                            ),
                        );
                    }

                    // Check events
                    let e_map = &self.scanner_data.events;
                    if let Some(event) = e_map.get(identifier.as_str()) {
                        let trigger_text = if event.triggered_events.is_empty() {
                            "None".to_string()
                        } else {
                            event.triggered_events.join(", ")
                        };
                        let callers = self.scanner_data.event_dep_graph.callers_of(&event.id);
                        let called_by = if callers.is_empty() {
                            "None".to_string()
                        } else {
                            callers.join(", ")
                        };
                        push_section(
                            &mut hover_text,
                            &format!(
                                "### 📅 Event: {}\n\nType: `{}`\n\nDefined in: {}\n\nTriggers: {}\n\nCalled by: {}",
                                event.id,
                                event.event_type,
                                self.location_link(&event.path, Some(event.range.start_line + 1)),
                                trigger_text,
                                called_by,
                            ),
                        );
                    }

                    // Check ideas
                    let idea_map = &self.scanner_data.ideas;
                    if let Some(idea) = idea_map.get(identifier.as_str()) {
                        push_section(
                            &mut hover_text,
                            &format!(
                                "### 💡 Idea: {}\n\nCategory: `{}`\n\nDefined in: {}",
                                idea.name,
                                idea.category,
                                self.location_link(&idea.path, Some(idea.range.start_line + 1))
                            ),
                        );
                    }

                    // Check characters
                    let char_map = &self.scanner_data.characters;
                    if let Some(character) = char_map.get(identifier.as_str()) {
                        let mut char_text = format!("### 👤 Character: `{}`\n", identifier);

                        let loc = &self.scanner_data.localization;
                        if let Some(name_key) = &character.name {
                            if let Some(name_loc) = loc.get(name_key.as_str()) {
                                char_text.push_str(&format!(
                                    "\n**Name:** {}\n",
                                    paradox_to_markdown(
                                        &name_loc.value,
                                        Some(loc),
                                        Some(&color_map)
                                    )
                                ));
                            } else {
                                char_text
                                    .push_str(&format!("\n**Name:** *Missing `{}`*\n", name_key));
                            }
                        }

                        if let Some(gender) = &character.gender {
                            char_text.push_str(&format!("**Gender:** {}\n", gender));
                        }

                        if let Some(desc_key) = &character.desc {
                            if let Some(desc_loc) = loc.get(desc_key.as_str()) {
                                char_text.push_str(&format!(
                                    "**Description:** {}\n",
                                    paradox_to_markdown(
                                        &desc_loc.value,
                                        Some(loc),
                                        Some(&color_map)
                                    )
                                ));
                            } else {
                                char_text.push_str(&format!(
                                    "**Description:** *Missing `{}`*\n",
                                    desc_key
                                ));
                            }
                        }

                        if !character.portraits.is_empty() {
                            char_text.push_str("\n**Portraits:**\n");
                            let s_map = &self.scanner_data.sprites;
                            for (cat, sprite_name) in &character.portraits {
                                let mut texture_link = sprite_name.clone();
                                if let Some(sprite) = s_map.get(sprite_name.as_str()) {
                                    let gfx_path = std::path::Path::new(&*sprite.path);
                                    let mut root = gfx_path.parent();
                                    while let Some(r) = root {
                                        if r.join("interface").exists() || r.join("common").exists()
                                        {
                                            let full_texture = r.join(&sprite.texture_file);
                                            if full_texture.exists() {
                                                texture_link = format!(
                                                    "[{}]({})",
                                                    sprite_name,
                                                    Backend::file_url(
                                                        &full_texture.to_string_lossy()
                                                    )
                                                );
                                                break;
                                            }
                                        }
                                        root = r.parent();
                                    }
                                } else if sprite_name.starts_with("gfx/") {
                                    let char_path = std::path::Path::new(&*character.path);
                                    let mut root = char_path.parent();
                                    while let Some(r) = root {
                                        if r.join("common").exists() {
                                            let full_texture = r.join(sprite_name);
                                            if full_texture.exists() {
                                                texture_link = format!(
                                                    "[{}]({})",
                                                    sprite_name,
                                                    Backend::file_url(
                                                        &full_texture.to_string_lossy()
                                                    )
                                                );
                                                break;
                                            }
                                        }
                                        root = r.parent();
                                    }
                                }
                                char_text.push_str(&format!("- {}: {}\n", cat, texture_link));
                            }
                        }

                        if !character.roles.is_empty() {
                            char_text.push_str("\n**Roles:**\n");
                            for role in &character.roles {
                                char_text.push_str(&format!("- `{}`", role.role_type));
                                if let Some(ideology) = &role.ideology {
                                    char_text.push_str(&format!(" (Ideology: `{}`)\n", ideology));
                                } else {
                                    char_text.push('\n');
                                }

                                let mut skills = Vec::new();
                                if let Some(s) = role.skill {
                                    skills.push(format!("Skill: {}", s));
                                }
                                if let Some(s) = role.attack_skill {
                                    skills.push(format!("Attack: {}", s));
                                }
                                if let Some(s) = role.defense_skill {
                                    skills.push(format!("Defense: {}", s));
                                }
                                if let Some(s) = role.planning_skill {
                                    skills.push(format!("Planning: {}", s));
                                }
                                if let Some(s) = role.logistics_skill {
                                    skills.push(format!("Logistics: {}", s));
                                }
                                if let Some(s) = role.maneuvering_skill {
                                    skills.push(format!("Maneuvering: {}", s));
                                }
                                if let Some(s) = role.coordination_skill {
                                    skills.push(format!("Coordination: {}", s));
                                }

                                if !skills.is_empty() {
                                    char_text.push_str(&format!(" [{}]", skills.join(", ")));
                                }

                                if !role.traits.is_empty() {
                                    char_text.push_str(&format!(
                                        "\n  - Traits: `{}`",
                                        role.traits.join(", ")
                                    ));
                                }
                                char_text.push('\n');
                            }
                        }

                        char_text.push_str(&format!(
                            "\n---\nDefined in: {}",
                            self.location_link(
                                &character.path,
                                Some(character.range.start_line + 1)
                            )
                        ));
                        push_section(&mut hover_text, &char_text);
                    }

                    // Check abilities
                    let ability_map = &self.scanner_data.abilities;
                    if let Some(ability) = ability_map.get(identifier.as_str()) {
                        let mut text = format!("### ⚔️ Leader Ability: `{}`\n", ability.key);
                        let loc = &self.scanner_data.localization;

                        if let Some(name_key) = &ability.name_loc {
                            if let Some(name_loc) = loc.get(name_key.as_str()) {
                                text.push_str(&format!(
                                    "\n**Name:** {}\n",
                                    paradox_to_markdown(
                                        &name_loc.value,
                                        Some(loc),
                                        Some(&color_map)
                                    )
                                ));
                            } else {
                                text.push_str(&format!("\n**Name:** *Missing `{}`*\n", name_key));
                            }
                        }

                        if let Some(desc_key) = &ability.desc_loc {
                            if let Some(desc_loc) = loc.get(desc_key.as_str()) {
                                text.push_str(&format!(
                                    "\n**Description:** {}\n",
                                    paradox_to_markdown(
                                        &desc_loc.value,
                                        Some(loc),
                                        Some(&color_map)
                                    )
                                ));
                            }
                        }

                        if let Some(cost) = ability.cost {
                            text.push_str(&format!("\n**Cost:** {}\n", cost));
                        }
                        if let Some(duration) = ability.duration {
                            text.push_str(&format!("\n**Duration:** {} hours\n", duration));
                        }
                        if let Some(cooldown) = ability.cooldown {
                            text.push_str(&format!("\n**Cooldown:** {} hours\n", cooldown));
                        }
                        if let Some(type_name) = &ability.type_name {
                            text.push_str(&format!("\n**Type:** `{}`\n", type_name));
                        }
                        if let Some(cancelable) = ability.cancelable {
                            text.push_str(&format!(
                                "\n**Cancelable:** {}\n",
                                if cancelable { "Yes" } else { "No" }
                            ));
                        }
                        if let Some(sound) = &ability.sound_effect {
                            text.push_str(&format!("\n**Sound Effect:** `{}`\n", sound));
                        }
                        if let Some(icon) = &ability.icon {
                            text.push_str(&format!("\n**Icon:** `{}`\n", icon));
                        }

                        // Block presence indicators
                        let mut blocks = Vec::new();
                        if ability.has_allowed {
                            blocks.push("allowed");
                        }
                        if ability.has_unit_modifiers {
                            blocks.push("unit_modifiers");
                        }
                        if ability.has_one_time_effect {
                            blocks.push("one_time_effect");
                        }
                        if ability.has_ai_will_do {
                            blocks.push("ai_will_do");
                        }
                        if !blocks.is_empty() {
                            text.push_str(&format!("\n**Blocks:** {}\n", blocks.join(", ")));
                        }

                        text.push_str(&format!(
                            "\n---\nDefined in: {}",
                            self.location_link(&ability.path, Some(ability.range.start_line + 1))
                        ));
                        push_section(&mut hover_text, &text);
                    }

                    // Check portraits
                    let portrait_map = &self.scanner_data.portraits;
                    if let Some(portrait) = portrait_map.get(identifier.as_str()) {
                        let block_kind = match portrait.block_type {
                            crate::scanner::portrait_scanner::PortraitBlockType::Default => {
                                "Default"
                            }
                            crate::scanner::portrait_scanner::PortraitBlockType::Continent => {
                                "Continent"
                            }
                            crate::scanner::portrait_scanner::PortraitBlockType::Tag => {
                                "Country Tag"
                            }
                        };

                        let mut text = format!("### 🖼️ Portrait Definition: `{}`\n", portrait.name);
                        text.push_str(&format!("\n**Type:** {}\n", block_kind));
                        if let Some(cont) = &portrait.continent_name {
                            text.push_str(&format!("**Continent:** `{}`\n", cont));
                        }

                        let mut blocks: Vec<String> = Vec::new();
                        if portrait.has_male {
                            blocks.push("male".to_string());
                        }
                        if portrait.has_female {
                            blocks.push("female".to_string());
                        }
                        if portrait.has_army {
                            blocks.push("army".to_string());
                        }
                        if portrait.has_navy {
                            blocks.push("navy".to_string());
                        }
                        if portrait.has_operative {
                            blocks.push("operative".to_string());
                        }
                        if portrait.has_scientist {
                            blocks.push("scientist".to_string());
                        }
                        if portrait.has_political {
                            blocks.push(format!("political [{}]", portrait.ideologies.join(", ")));
                        }
                        if !blocks.is_empty() {
                            text.push_str(&format!("\n**Blocks:** {}\n", blocks.join(", ")));
                        }

                        if !portrait.gfx_entries.is_empty() {
                            let gfx_count = portrait.gfx_entries.len();
                            text.push_str(&format!(
                                "\n**GFX References:** {} sprite(s)\n",
                                gfx_count
                            ));
                            let s_map = &self.scanner_data.sprites;
                            for gfx in portrait.gfx_entries.iter().take(10) {
                                if let Some(sprite) = s_map.get(gfx.as_str()) {
                                    text.push_str(&format!(
                                        "\n- `{}` → `{}`",
                                        gfx, sprite.texture_file
                                    ));
                                } else {
                                    text.push_str(&format!("\n- `{}`", gfx));
                                }
                            }
                            if gfx_count > 10 {
                                text.push_str(&format!("\n- ... and {} more", gfx_count - 10));
                            }
                        }

                        text.push_str(&format!(
                            "\n\n---\nDefined in: {}",
                            self.location_link(&portrait.path, Some(portrait.range.start_line + 1))
                        ));
                        push_section(&mut hover_text, &text);
                    }

                    // Check AI strategy plans
                    let ap_map = &self.scanner_data.ai_strategy_plans;
                    if let Some(plan) = ap_map.get(identifier.as_str()) {
                        let mut text = format!("### AI Strategy Plan: `{}`\n", plan.name);

                        let mut blocks = Vec::new();
                        if plan.has_ai_national_focuses {
                            blocks.push("ai_national_focuses");
                        }
                        if plan.has_research {
                            blocks.push("research");
                        }
                        if plan.has_ideas {
                            blocks.push("ideas");
                        }
                        if plan.has_traits {
                            blocks.push("traits");
                        }
                        if plan.has_ai_strategy {
                            blocks.push("ai_strategy");
                        }
                        if plan.has_focus_factors {
                            blocks.push("focus_factors");
                        }
                        if plan.has_weight {
                            blocks.push("weight");
                        }
                        if !blocks.is_empty() {
                            text.push_str(&format!("\n**Blocks:** {}\n", blocks.join(", ")));
                        }

                        text.push_str(&format!(
                            "\n---\nDefined in: {}",
                            self.location_link(&plan.path, Some(plan.range.start_line + 1))
                        ));
                        push_section(&mut hover_text, &text);
                    }

                    // Check for modifier blocks (modifier = { ... } or modifiers = { ... })
                    let identifier_lower = identifier.to_ascii_lowercase();
                    if (identifier_lower == "modifier"
                        || identifier_lower == "modifiers"
                        || identifier_lower == "unit_modifiers")
                        && matches!(assigned_value, Some(ast::Value::Block(_)))
                    {
                        let mappings: std::collections::HashMap<String, String> = self
                            .scanner_data
                            .modifier_mappings
                            .iter()
                            .map(|e| (e.key().to_string(), e.value().clone()))
                            .collect();
                        let formats: std::collections::HashMap<String, String> = self
                            .scanner_data
                            .modifier_formats
                            .iter()
                            .map(|e| (e.key().to_string(), e.value().clone()))
                            .collect();
                        let loc: std::collections::HashMap<String, loc_parser::LocEntry> = self
                            .scanner_data
                            .localization
                            .iter()
                            .map(|e| (e.key().to_string(), e.value().resolve().clone()))
                            .collect();

                        let display_service =
                            modifier_display::ModifierDisplayService::new(mappings, formats, loc);

                        if let Some(value) = &assigned_value {
                            let blocks =
                                display_service.extract_modifier_blocks(value, &script.source);
                            if !blocks.is_empty() {
                                let section_title = if identifier_lower == "unit_modifiers" {
                                    "### 📊 Unit Modifiers\n\n"
                                } else {
                                    "### 📊 Modifier Block\n\n"
                                };
                                let formatted = display_service.format_all_blocks(&blocks);
                                push_section(
                                    &mut hover_text,
                                    &format!("{}{}", section_title, formatted),
                                );
                            }
                        }
                    }

                    // Check for one_time_effect blocks
                    if identifier_lower == "one_time_effect"
                        && matches!(assigned_value, Some(ast::Value::Block(_)))
                    {
                        if let Some(ast::Value::Block(entries)) = &assigned_value {
                            let mut effect_list = Vec::new();
                            for entry in entries {
                                if let ast::Entry::Assignment(ass) = entry {
                                    if matches!(&ass.value.value, ast::Value::Block(_)) {
                                        effect_list.push(format!(
                                            "`{}` {{ ... }}",
                                            ass.key_text(&script.source)
                                        ));
                                    } else {
                                        effect_list
                                            .push(format!("`{}`", ass.key_text(&script.source)));
                                    }
                                }
                            }
                            if !effect_list.is_empty() {
                                push_section(
                                    &mut hover_text,
                                    &format!(
                                        "### ⚡ One-Time Effects\n\n{}",
                                        effect_list.join("\n")
                                    ),
                                );
                            }
                        }
                    }

                    // Check modifiers
                    let custom_mods = &self.scanner_data.custom_modifiers;
                    if let Some(modifier) = custom_mods.get(identifier.as_str()) {
                        push_section(
                            &mut hover_text,
                            &format!(
                                "### 🔧 Custom Modifier: {}\n\nDefined in: {}",
                                identifier,
                                self.location_link(
                                    &modifier.path,
                                    Some(modifier.range.start_line + 1)
                                )
                            ),
                        );
                    }
                    let mappings = &self.scanner_data.modifier_mappings;
                    if let Some(loc_key) = mappings.get(identifier.as_str()) {
                        let loc = &self.scanner_data.localization;
                        let loc_text = if let Some(e) = loc.get(loc_key.as_str()) {
                            paradox_to_markdown(&e.value, Some(loc), Some(&color_map))
                        } else {
                            loc_key.clone()
                        };

                        let formats = &self.scanner_data.modifier_formats;
                        let format_info = formats.get(loc_key.as_str());

                        let parsed_val = match assigned_value {
                            Some(ast::Value::Number(val)) => Some(val),
                            Some(ast::Value::String(s)) => {
                                s.resolve(&script.source).parse::<f64>().ok()
                            }
                            _ => None,
                        };

                        if let Some(val) = parsed_val {
                            let formatted_val =
                                format_modifier_value(&identifier, val, format_info.as_deref());
                            push_section(
                                &mut hover_text,
                                &format!("### 📈 {}\n\n{}", loc_text, formatted_val),
                            );
                        } else {
                            push_section(
                                &mut hover_text,
                                &format!(
                                    "### 📉 {}\n\nEngine Modifier: `{}`",
                                    loc_text, identifier
                                ),
                            );
                        }
                    }

                    // Check variables
                    let var_map = &self.scanner_data.variables;
                    if let Some(vars) = var_map.get(identifier.as_str()) {
                        let paths: Vec<String> = vars
                            .iter()
                            .map(|v| self.location_link(&v.path, Some(v.range.start_line + 1)))
                            .collect();
                        push_section(
                            &mut hover_text,
                            &format!(
                                "### 🔢 Variable: {}\n\nUsed/Defined in:\n- {}",
                                identifier,
                                paths.join("\n- ")
                            ),
                        );
                    }

                    // Check event targets
                    let target_map = &self.scanner_data.event_targets;
                    if let Some(targets) = target_map.get(identifier.as_str()) {
                        let paths: Vec<String> = targets
                            .iter()
                            .map(|t| {
                                format!(
                                    "{} ({})",
                                    self.location_link(&t.path, Some(t.range.start_line + 1)),
                                    if t.is_global { "Global" } else { "Local" }
                                )
                            })
                            .collect();
                        push_section(
                            &mut hover_text,
                            &format!(
                                "### 🎯 Event Target: {}\n\nSaved in:\n- {}",
                                identifier,
                                paths.join("\n- ")
                            ),
                        );
                    }

                    // Check music
                    let m_assets = &self.scanner_data.music_assets;
                    if let Some(asset) = m_assets.get(identifier.as_str()) {
                        push_section(
                            &mut hover_text,
                            &format!(
                                "### 🎵 Music Asset: {}\n\nFile: `{}`\n\nDefined in: {}",
                                asset.name,
                                asset.file,
                                self.location_link(&asset.path, Some(asset.range.start_line + 1))
                            ),
                        );
                    }

                    let m_stations = &self.scanner_data.music_stations;
                    if let Some(station) = m_stations.get(identifier.as_str()) {
                        push_section(
                            &mut hover_text,
                            &format!(
                                "### 📻 Music Station: {}\n\nDefined in: {}",
                                station.name,
                                self.location_link(
                                    &station.path,
                                    Some(station.range.start_line + 1)
                                )
                            ),
                        );
                    }

                    let m_songs = &self.scanner_data.songs;
                    if let Some(song) = m_songs.get(identifier.as_str()) {
                        push_section(
                            &mut hover_text,
                            &format!(
                                "### 🎶 Song: {}\n\nDefined in: {}",
                                song.name,
                                self.location_link(&song.path, Some(song.range.start_line + 1))
                            ),
                        );
                    }

                    // Check sounds
                    let s_sounds = &self.scanner_data.sounds;
                    if let Some(sound) = s_sounds.get(identifier.as_str()) {
                        let mut file_link = sound.file.clone();
                        // Try to resolve file link
                        let asset_path = std::path::Path::new(&*sound.path);
                        if let Some(root) = asset_path.parent().and_then(|p| p.parent()) {
                            let full_sound_path = root.join("sound").join(&sound.file);
                            if full_sound_path.exists() {
                                file_link = self.make_file_link(&full_sound_path.to_string_lossy());
                            }
                        }

                        push_section(
                            &mut hover_text,
                            &format!(
                                "### 🔊 Sound: {}\n\nFile: {}\n\nDefined in: {}",
                                sound.name,
                                file_link,
                                self.location_link(&sound.path, Some(sound.range.start_line + 1))
                            ),
                        );
                    }

                    let s_effects = &self.scanner_data.sound_effects;
                    if let Some(effect) = s_effects.get(identifier.as_str()) {
                        push_section(
                            &mut hover_text,
                            &format!(
                                "### 🔉 Sound Effect: {}\n\nSounds: `{}`\n\nDefined in: {}",
                                effect.name,
                                effect.sounds.join(", "),
                                self.location_link(&effect.path, Some(effect.range.start_line + 1))
                            ),
                        );
                    }

                    let s_falloffs = &self.scanner_data.falloffs;
                    if let Some(falloff) = s_falloffs.get(identifier.as_str()) {
                        push_section(
                            &mut hover_text,
                            &format!(
                                "### 📉 Sound Falloff: {}\n\nDefined in: {}",
                                falloff.name,
                                self.location_link(
                                    &falloff.path,
                                    Some(falloff.range.start_line + 1)
                                )
                            ),
                        );
                    }

                    let s_categories = &self.scanner_data.sound_categories;
                    if let Some(category) = s_categories.get(identifier.as_str()) {
                        push_section(
                            &mut hover_text,
                            &format!(
                                "### 📂 Sound Category: {}\n\nEffects: `{}`\n\nDefined in: {}",
                                category.name,
                                category.soundeffects.join(", "),
                                self.location_link(
                                    &category.path,
                                    Some(category.range.start_line + 1)
                                )
                            ),
                        );
                    }

                    // Check unit types (common/units/*.txt)
                    let unit_types = &self.scanner_data.unit_types;
                    if let Some(unit) = unit_types.get(identifier.as_str()) {
                        push_section(
                            &mut hover_text,
                            &format!(
                                "### ⚔️ Unit Type: {}\n\nGroup: {}\nCombat Width: {}\nSupport: {}\nCategories: {}\n\nDefined in: {}",
                                unit.name,
                                unit.group.as_deref().unwrap_or("unknown"),
                                unit.combat_width,
                                unit.is_support,
                                unit.categories.join(", "),
                                self.location_link(&unit.path, Some(unit.range.start_line + 1))
                            ),
                        );
                    }

                    if !hover_text.is_empty() {
                        return Ok(Some(Hover {
                            contents: HoverContents::Markup(MarkupContent {
                                kind: MarkupKind::Markdown,
                                value: hover_text,
                            }),
                            range: None,
                        }));
                    }
                }
            }
        }
        Ok(None)
    }
}

/// Render an ideology modifier list for hover, keeping nested modifier bags
/// (`hidden_modifier = { ... }`) readable instead of flattening their names.
fn format_ideology_modifiers(entries: &[IdeologyModifierEntry]) -> String {
    entries
        .iter()
        .map(|m| {
            if m.children.is_empty() {
                match &m.value {
                    Some(v) => format!("{} = {}", m.name, v),
                    None => m.name.clone(),
                }
            } else {
                format!(
                    "{} {{ {} }}",
                    m.name,
                    format_ideology_modifiers(&m.children)
                )
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}
