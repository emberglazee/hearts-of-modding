//! Standard 1:1 scanner descriptors — the single source of truth for every
//! scanner with a one-module / one-struct / one-map / one-directory shape.
//!
//! One row per scanner: module, value type, `EntityKind` variant,
//! `ScannerData` field, overlay directories, extensions, scan function, log
//! line, `FileCategory` variant, incremental extract function, extract path
//! style (`str` = `&str` path, `path` = `&Path`), dependency-affected prefixes
//! and classify exclusion fragments. Everything else is produced from this
//! table:
//!
//! - `data/scanner_data.rs`: the per-entry `DashMap` + `*_file_index` pair
//!   (`StandardScannerFields`, reached through `ScannerData`'s `Deref`), its
//!   constructor and file-index rebuild;
//! - `scanner/orchestrator.rs`: `scan_standard_scanners` — one boxed future
//!   per row, joined together;
//! - `scanner/incremental_scanner.rs`: `FileCategory` classification (`.txt`
//!   directory pass + extension pass for `.gfx`/`.gui`), `update_from_ast`
//!   dispatch, `remove_path_from_scanner_data` dispatch,
//!   `dependency_affected_prefixes` and the `HasPath` impls;
//! - `data/entity_lookup.rs`: definition, entity-at and name-enumeration arms;
//!   and the test snapshots (count, directory and classification parity).
//!
//! Rows that still need hand-written handling and are skipped by the generated
//! passes: `sprite_scanner` in the orchestrator (DLC `interface/` dirs +
//! dedupe), `decision_scanner` in the orchestrator (decision-category extras),
//! `technology_scanner` in the orchestrator (tech dep-graph rebuild) and in
//! `update_from_ast`/remove (dep-graph edge scrubbing in `update_technologies`
//! and the manual remove arm).
//!
//! Tuple fields are `(module, type, entity_kind, field, dirs, extensions,
//! scan_fn, log_message, file_category, extract_fn, path_style, affected,
//! classify_exclude)`.
//! A new standard scanner adds one row here; the `ScannerData` field/index
//! pair, orchestrator scan and join, `HasPath`, lookup arms, classification,
//! incremental update/remove dispatch, affected prefixes and the `EntityKind`
//! join are all generated from it.

#[macro_export]
macro_rules! standard_scanners {
    ($mac:ident) => {
        $mac!(
            (
                ability_scanner,
                Ability,
                Ability,
                abilities,
                &["common/abilities"],
                &["txt"],
                scan_ability_files,
                "Total: Loaded {} abilities",
                Abilities,
                find_abilities_in_entries,
                str,
                &["/common/abilities/"],
                &[]
            ),
            (
                ace_scanner,
                AceModifier,
                AceModifier,
                ace_modifiers,
                &["common/aces"],
                &["txt"],
                scan_ace_files,
                "Total: Loaded {} ace modifiers",
                AceModifiers,
                find_aces_in_entries,
                str,
                &[],
                &[]
            ),
            (
                achievement_scanner,
                Achievement,
                Achievement,
                achievements,
                &["common/achievements"],
                &["txt"],
                scan_achievement_files,
                "Total: Loaded {} achievements",
                Achievements,
                find_achievements_in_entries,
                str,
                &[],
                &[]
            ),
            (
                ai_area_scanner,
                AiArea,
                AiArea,
                ai_areas,
                &["common/ai_areas"],
                &["txt"],
                scan_ai_area_files,
                "Total: Loaded {} AI areas",
                AiAreas,
                extract_areas,
                path,
                &["/common/ai_areas/"],
                &[]
            ),
            (
                ai_strategy_plan_scanner,
                AiStrategyPlan,
                AiStrategyPlan,
                ai_strategy_plans,
                &["common/ai_strategy_plans"],
                &["txt"],
                scan_ai_strategy_plan_files,
                "Total: Loaded {} AI strategy plans",
                AiStrategyPlans,
                extract_plans,
                path,
                &["/common/ai_strategy_plans/"],
                &[]
            ),
            (
                building_scanner,
                Building,
                Building,
                buildings,
                &["common/buildings"],
                &["txt"],
                scan_building_files,
                "Total: Loaded {} buildings",
                Buildings,
                extract_buildings,
                path,
                &[],
                &[]
            ),
            (
                character_scanner,
                Character,
                Character,
                characters,
                &["common/characters"],
                &["txt"],
                scan_character_files,
                "Total: Loaded {} characters",
                Characters,
                find_characters_in_entries,
                str,
                &["/common/characters/"],
                &[]
            ),
            (
                focus_scanner,
                Focus,
                Focus,
                focuses,
                &["common/national_focus", "common/continuous_focus"],
                &["txt"],
                scan_focus_files,
                "Total: Loaded {} focus definitions",
                Focuses,
                find_focuses_in_entries,
                str,
                &["/common/national_focus/", "/common/continuous_focus/"],
                &[]
            ),
            (
                idea_scanner,
                Idea,
                Idea,
                ideas,
                &["common/ideas"],
                &["txt"],
                scan_idea_files,
                "Total: Loaded {} ideas",
                Ideas,
                find_ideas_in_entries,
                str,
                &["/common/ideas/"],
                &[]
            ),
            (
                portrait_scanner,
                Portrait,
                Portrait,
                portraits,
                &["portraits"],
                &["txt"],
                scan_portrait_files,
                "Total: Loaded {} portrait definitions",
                Portraits,
                extract_portraits,
                path,
                &[],
                &[]
            ),
            (
                resource_scanner,
                Resource,
                Resource,
                resources,
                &["common/resources"],
                &["txt"],
                scan_resource_files,
                "Total: Loaded {} resources",
                Resources,
                extract_resources,
                path,
                &["/history/states/"],
                &[]
            ),
            (
                sprite_scanner,
                Sprite,
                Sprite,
                sprites,
                &["interface"],
                &["gfx", "gui"],
                scan_sprite_files,
                "Total: Loaded {} sprite definitions",
                Sprites,
                find_sprites_in_entries,
                str,
                &["/common/ideas/", "/events/", "/portraits/"],
                &[]
            ),
            (
                state_category_scanner,
                StateCategory,
                StateCategory,
                state_categories,
                &["common/state_category"],
                &["txt"],
                scan_state_category_files,
                "Total: Loaded {} state categories",
                StateCategories,
                extract_categories,
                path,
                &["/history/states/"],
                &[]
            ),
            (
                terrain_scanner,
                TerrainCategory,
                TerrainCategory,
                terrain_categories,
                &["common/terrain"],
                &["txt"],
                scan_terrain_files,
                "Loaded {} terrain categories",
                Terrains,
                extract_terrain_categories,
                path,
                &["/common/terrain/", "/map/"],
                &[]
            ),
            (
                unit_scanner,
                UnitType,
                UnitType,
                unit_types,
                &["common/units"],
                &["txt"],
                scan_unit_files,
                "Total: Loaded {} unit types from common/units",
                Units,
                extract_unit_types,
                str,
                &["/history/units/"],
                &[]
            ),
            (
                technology_scanner,
                Technology,
                Technology,
                technologies,
                &["common/technologies"],
                &["txt"],
                scan_technology_files,
                "Total: Loaded {} technologies",
                Technologies,
                find_technologies_in_entries,
                str,
                &["/common/technologies/"],
                &[]
            ),
            (
                bop_scanner,
                BalanceOfPower,
                BalanceOfPower,
                balance_of_powers,
                &["common/bop"],
                &["txt"],
                scan_balance_of_power_files,
                "Total: Loaded {} balance of power definitions",
                BalanceOfPower,
                extract_balance_of_powers,
                str,
                &["/common/bop/"],
                &[]
            ),
            (
                decision_scanner,
                Decision,
                Decision,
                decisions,
                &["common/decisions"],
                &["txt"],
                scan_decision_files,
                "Total: Loaded {} decisions",
                Decisions,
                find_decisions_in_entries,
                str,
                &["/common/decisions/"],
                &["/common/decisions/categories/"]
            ),
            (
                equipment_scanner,
                Equipment,
                Equipment,
                equipments,
                &["common/units/equipment"],
                &["txt"],
                scan_equipment_files,
                "Total: Loaded {} equipments",
                Equipments,
                find_equipments_in_entries,
                str,
                &[],
                &[]
            ),
            (
                gfx_scanner,
                ColorCode,
                ColorCode,
                color_codes,
                &["interface"],
                &["gfx"],
                scan_color_code_files,
                "Total: Loaded {} color codes from interface/*.gfx",
                ColorCodes,
                find_color_codes_in_entries,
                str,
                &[],
                &[]
            ),
            (
                operation_scanner,
                Operation,
                Operation,
                operations,
                &["common/operations"],
                &["txt"],
                scan_operation_files,
                "Total: Loaded {} operations",
                Operations,
                find_operations_in_entries,
                str,
                &[],
                &[]
            ),
            (
                operation_phase_scanner,
                OperationPhase,
                OperationPhase,
                operation_phases,
                &["common/operation_phases"],
                &["txt"],
                scan_operation_phase_files,
                "Total: Loaded {} operation phases",
                OperationPhases,
                find_operation_phases_in_entries,
                str,
                &["/common/operations/"],
                &[]
            ),
            (
                operation_token_scanner,
                OperationToken,
                OperationToken,
                operation_tokens,
                &["common/operation_tokens"],
                &["txt"],
                scan_operation_token_files,
                "Total: Loaded {} operation tokens",
                OperationTokens,
                find_operation_tokens_in_entries,
                str,
                &["/common/operations/"],
                &[]
            ),
        );
    };
}
