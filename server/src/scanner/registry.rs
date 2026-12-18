//! Standard 1:1 scanner descriptors — the single source of truth for every
//! scanner with a one-module / one-struct / one-map / one-directory shape.
//!
//! One row per scanner: module, value type, `EntityKind` variant,
//! `ScannerData` field, overlay directories, extensions, scan function and the
//! log line it reports. Everything else is produced from this table:
//!
//! - `data/scanner_data.rs`: the per-entry `DashMap` + `*_file_index` pair
//!   (`StandardScannerFields`, reached through `ScannerData`'s `Deref`), its
//!   constructor and file-index rebuild;
//! - `scanner/orchestrator.rs`: `scan_standard_scanners` — one boxed future
//!   per row, joined together;
//! - `scanner/incremental_scanner.rs`: `HasPath` impls;
//! - `data/entity_lookup.rs`: definition, entity-at and name-enumeration arms;
//!   and the test snapshots (count, directory and classification parity).
//!
//! `sprite_scanner` is the one row whose full scan needs more than one
//! directory + extension filter (it also reads DLC `interface/` folders and
//! dedupes): the generated orchestrator skips it and `Backend::scan_sprites`
//! stays hand-written.
//!
//! Tuple fields are
//! `(module, type, entity_kind, field, dirs, extensions, scan_fn, log_message)`.
//! A new standard scanner adds one row here; the `ScannerData` field/index
//! pair, orchestrator scan and join, `HasPath`, lookup arms and the
//! `EntityKind` join are all generated from it.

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
                "Total: Loaded {} abilities"
            ),
            (
                ace_scanner,
                AceModifier,
                AceModifier,
                ace_modifiers,
                &["common/aces"],
                &["txt"],
                scan_ace_files,
                "Total: Loaded {} ace modifiers"
            ),
            (
                achievement_scanner,
                Achievement,
                Achievement,
                achievements,
                &["common/achievements"],
                &["txt"],
                scan_achievement_files,
                "Total: Loaded {} achievements"
            ),
            (
                ai_area_scanner,
                AiArea,
                AiArea,
                ai_areas,
                &["common/ai_areas"],
                &["txt"],
                scan_ai_area_files,
                "Total: Loaded {} AI areas"
            ),
            (
                ai_strategy_plan_scanner,
                AiStrategyPlan,
                AiStrategyPlan,
                ai_strategy_plans,
                &["common/ai_strategy_plans"],
                &["txt"],
                scan_ai_strategy_plan_files,
                "Total: Loaded {} AI strategy plans"
            ),
            (
                building_scanner,
                Building,
                Building,
                buildings,
                &["common/buildings"],
                &["txt"],
                scan_building_files,
                "Total: Loaded {} buildings"
            ),
            (
                character_scanner,
                Character,
                Character,
                characters,
                &["common/characters"],
                &["txt"],
                scan_character_files,
                "Total: Loaded {} characters"
            ),
            (
                focus_scanner,
                Focus,
                Focus,
                focuses,
                &["common/national_focus", "common/continuous_focus"],
                &["txt"],
                scan_focus_files,
                "Total: Loaded {} focus definitions"
            ),
            (
                idea_scanner,
                Idea,
                Idea,
                ideas,
                &["common/ideas"],
                &["txt"],
                scan_idea_files,
                "Total: Loaded {} ideas"
            ),
            (
                portrait_scanner,
                Portrait,
                Portrait,
                portraits,
                &["portraits"],
                &["txt"],
                scan_portrait_files,
                "Total: Loaded {} portrait definitions"
            ),
            (
                resource_scanner,
                Resource,
                Resource,
                resources,
                &["common/resources"],
                &["txt"],
                scan_resource_files,
                "Total: Loaded {} resources"
            ),
            (
                sprite_scanner,
                Sprite,
                Sprite,
                sprites,
                &["interface"],
                &["gfx", "gui"],
                scan_sprite_files,
                "Total: Loaded {} sprite definitions"
            ),
            (
                state_category_scanner,
                StateCategory,
                StateCategory,
                state_categories,
                &["common/state_category"],
                &["txt"],
                scan_state_category_files,
                "Total: Loaded {} state categories"
            ),
            (
                terrain_scanner,
                TerrainCategory,
                TerrainCategory,
                terrain_categories,
                &["common/terrain"],
                &["txt"],
                scan_terrain_files,
                "Loaded {} terrain categories"
            ),
            (
                unit_scanner,
                UnitType,
                UnitType,
                unit_types,
                &["common/units"],
                &["txt"],
                scan_unit_files,
                "Total: Loaded {} unit types from common/units"
            ),
            (
                technology_scanner,
                Technology,
                Technology,
                technologies,
                &["common/technologies"],
                &["txt"],
                scan_technology_files,
                "Total: Loaded {} technologies"
            ),
            (
                bop_scanner,
                BalanceOfPower,
                BalanceOfPower,
                balance_of_powers,
                &["common/bop"],
                &["txt"],
                scan_balance_of_power_files,
                "Total: Loaded {} balance of power definitions"
            ),
            (
                decision_scanner,
                Decision,
                Decision,
                decisions,
                &["common/decisions"],
                &["txt"],
                scan_decision_files,
                "Total: Loaded {} decisions"
            ),
            (
                equipment_scanner,
                Equipment,
                Equipment,
                equipments,
                &["common/units/equipment"],
                &["txt"],
                scan_equipment_files,
                "Total: Loaded {} equipments"
            ),
            (
                gfx_scanner,
                ColorCode,
                ColorCode,
                color_codes,
                &["interface"],
                &["gfx"],
                scan_color_code_files,
                "Total: Loaded {} color codes from interface/*.gfx"
            ),
            (
                operation_scanner,
                Operation,
                Operation,
                operations,
                &["common/operations"],
                &["txt"],
                scan_operation_files,
                "Total: Loaded {} operations"
            ),
            (
                operation_phase_scanner,
                OperationPhase,
                OperationPhase,
                operation_phases,
                &["common/operation_phases"],
                &["txt"],
                scan_operation_phase_files,
                "Total: Loaded {} operation phases"
            ),
            (
                operation_token_scanner,
                OperationToken,
                OperationToken,
                operation_tokens,
                &["common/operation_tokens"],
                &["txt"],
                scan_operation_token_files,
                "Total: Loaded {} operation tokens"
            )
        );
    };
}
