//! Phase 0 parity snapshots for the architecture refactor.
//!
//! These tests do not describe game behaviour: they pin the *wiring* that the
//! descriptor-driven scanner registry and the rule registry are about to
//! replace, so every migration step must show an explicit diff instead of
//! silently dropping a category, a scanner directory or a registered rule.
//!
//! - `file_category_*` / `ast_dispatch_*`: `classify_file` ↔ `FileCategory` ↔
//!   `update_from_ast` coverage.
//! - `standard_scanner_classification_snapshot`: each `for_each_standard_scanner!`
//!   entry's directory still classifies to the same categories.
//! - `rule_registry_snapshot`: the two registration lists in
//!   `check_semantic` (transitional source snapshot; delete it when the rule
//!   registry lands in Phase 1 and exposes real introspection).

use crate::scanner::incremental_scanner::{FileCategory, classify_file};

/// Fixture path → categories `classify_file` must produce, in order.
///
/// Every `FileCategory` has at least one row (checked by
/// `file_category_fixture_covers_every_variant`). `.txt` files always end with
/// `Variables` because the generic variable extractor runs on every script file.
const CATEGORY_FIXTURES: &[(&str, &[&str])] = &[
    (
        "/mod/localisation/english/00_probe_l_english.yml",
        &["Localization"],
    ),
    ("/mod/events/00_probe.txt", &["Events", "Variables"]),
    (
        "/mod/common/scripted_triggers/00_probe.txt",
        &["ScriptedTriggers", "Variables"],
    ),
    (
        "/mod/common/scripted_effects/00_probe.txt",
        &["ScriptedEffects", "Variables"],
    ),
    (
        "/mod/common/scripted_localisation/00_probe.txt",
        &["ScriptedLocalisation", "Variables"],
    ),
    (
        "/mod/common/achievements/00_probe.txt",
        &["Achievements", "Variables"],
    ),
    (
        "/mod/common/modifiers/00_probe.txt",
        &["Modifiers", "Variables"],
    ),
    (
        "/mod/common/ideologies/00_probe.txt",
        &["Ideologies", "Variables"],
    ),
    (
        "/mod/common/unit_leader/00_probe.txt",
        &["UnitLeaderTraits", "Variables"],
    ),
    (
        "/mod/common/country_leader/00_probe.txt",
        &["CountryLeaderTraits", "Variables"],
    ),
    ("/mod/common/traits/00_probe.txt", &["Traits", "Variables"]),
    ("/mod/common/ideas/00_probe.txt", &["Ideas", "Variables"]),
    (
        "/mod/common/characters/00_probe.txt",
        &["Characters", "Variables"],
    ),
    (
        "/mod/common/buildings/00_probe.txt",
        &["Buildings", "Variables"],
    ),
    (
        "/mod/common/resources/00_probe.txt",
        &["Resources", "Variables"],
    ),
    (
        "/mod/common/state_category/00_probe.txt",
        &["StateCategories", "Variables"],
    ),
    ("/mod/map/continent.txt", &["Continents", "Variables"]),
    (
        "/mod/common/country_tag_aliases/00_probe.txt",
        &["TagAliases", "Variables"],
    ),
    (
        "/mod/common/abilities/00_probe.txt",
        &["Abilities", "Variables"],
    ),
    (
        "/mod/common/ai_strategy_plans/00_probe.txt",
        &["AiStrategyPlans", "Variables"],
    ),
    (
        "/mod/common/ai_areas/00_probe.txt",
        &["AiAreas", "Variables"],
    ),
    ("/mod/common/defines/00_probe.lua", &["Defines"]),
    (
        "/mod/common/country_tags/00_probe.txt",
        &["Countries", "Variables"],
    ),
    (
        "/mod/common/scripted_variables/00_probe.txt",
        &["Variables"],
    ),
    ("/mod/music/00_probe.asset", &["MusicAssets"]),
    ("/mod/sound/00_probe.asset", &["Sounds"]),
    ("/mod/portraits/00_probe.txt", &["Portraits", "Variables"]),
    ("/mod/interface/00_probe.gfx", &["Sprites"]),
    (
        "/mod/map/strategicregions/00_probe.txt",
        &["StrategicRegions", "Variables"],
    ),
    ("/mod/history/states/00_probe.txt", &["States", "Variables"]),
    ("/mod/map/definition.csv", &["Provinces"]),
    (
        "/mod/common/terrain/00_probe.txt",
        &["Terrains", "Variables"],
    ),
    (
        "/mod/common/bop/00_probe.txt",
        &["BalanceOfPower", "Variables"],
    ),
    ("/mod/history/units/00_probe.txt", &["Oob", "Variables"]),
    ("/mod/common/units/00_probe.txt", &["Units", "Variables"]),
    (
        "/mod/common/units/equipment/00_probe.txt",
        &["Units", "Equipments", "Variables"],
    ),
    (
        "/mod/common/national_focus/00_probe.txt",
        &["Focuses", "Variables"],
    ),
    (
        "/mod/common/decisions/00_probe.txt",
        &["Decisions", "Variables"],
    ),
    (
        "/mod/common/decisions/categories/00_probe.txt",
        &["DecisionCategories", "Variables"],
    ),
    (
        "/mod/common/technologies/00_probe.txt",
        &["Technologies", "Variables"],
    ),
    (
        "/mod/common/technology_tags/00_probe.txt",
        &["TechnologyTags", "Variables"],
    ),
    (
        "/mod/common/operations/00_probe.txt",
        &["Operations", "Variables"],
    ),
    (
        "/mod/common/operation_phases/00_probe.txt",
        &["OperationPhases", "Variables"],
    ),
    (
        "/mod/common/operation_tokens/00_probe.txt",
        &["OperationTokens", "Variables"],
    ),
];

/// Compile-time anchor: a new `FileCategory` variant fails this match, forcing
/// the fixture table above and the total below to be extended in the same
/// change instead of silently leaving the new category uncovered.
#[allow(dead_code)]
fn file_category_exhaustive_anchor(category: FileCategory) {
    match category {
        FileCategory::Localization => {}
        FileCategory::Events => {}
        FileCategory::ScriptedTriggers => {}
        FileCategory::ScriptedEffects => {}
        FileCategory::ScriptedLocalisation => {}
        FileCategory::Achievements => {}
        FileCategory::Modifiers => {}
        FileCategory::Ideologies => {}
        FileCategory::UnitLeaderTraits => {}
        FileCategory::CountryLeaderTraits => {}
        FileCategory::Traits => {}
        FileCategory::Ideas => {}
        FileCategory::Characters => {}
        FileCategory::Buildings => {}
        FileCategory::Resources => {}
        FileCategory::StateCategories => {}
        FileCategory::Continents => {}
        FileCategory::TagAliases => {}
        FileCategory::Abilities => {}
        FileCategory::AiStrategyPlans => {}
        FileCategory::AiAreas => {}
        FileCategory::Defines => {}
        FileCategory::Countries => {}
        FileCategory::Variables => {}
        FileCategory::MusicAssets => {}
        FileCategory::Sounds => {}
        FileCategory::Portraits => {}
        FileCategory::Sprites => {}
        FileCategory::StrategicRegions => {}
        FileCategory::States => {}
        FileCategory::Provinces => {}
        FileCategory::Terrains => {}
        FileCategory::BalanceOfPower => {}
        FileCategory::Oob => {}
        FileCategory::Units => {}
        FileCategory::Equipments => {}
        FileCategory::Focuses => {}
        FileCategory::Decisions => {}
        FileCategory::DecisionCategories => {}
        FileCategory::Technologies => {}
        FileCategory::TechnologyTags => {}
        FileCategory::Operations => {}
        FileCategory::OperationPhases => {}
        FileCategory::OperationTokens => {}
    }
}

fn category_names(path: &str) -> Vec<&'static str> {
    classify_file(path, "definition.csv")
        .into_iter()
        .map(|category| category.as_str())
        .collect()
}

#[test]
fn file_category_classification_snapshot() {
    for (path, expected) in CATEGORY_FIXTURES {
        assert_eq!(
            category_names(path).as_slice(),
            *expected,
            "classify_file changed for {path}"
        );
    }
}

#[test]
fn file_category_fixture_covers_every_variant() {
    let mut seen: Vec<&'static str> = CATEGORY_FIXTURES
        .iter()
        .flat_map(|(_, expected)| expected.iter().copied())
        .collect();
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(
        seen.len(),
        44,
        "every FileCategory variant needs a fixture row: missing {:?}",
        seen
    );
}

/// Every `for_each_standard_scanner!` entry: the directory it scans plus its
/// first extension must classify to the same categories as today.
///
/// `ace_scanner` (`common/aces`) is the one entry without a dedicated
/// `FileCategory` — its probe classifies to the generic `["Variables"]` row.
/// That gap is real and tracked, not a snapshot to paper over: wiring a
/// dedicated Aces category belongs to the descriptor migration, not to a silent
/// edit here.
const STANDARD_SCANNER_CLASSIFICATION: &[(&str, &[&str])] = &[
    ("ability_scanner", &["Abilities", "Variables"]),
    ("ace_scanner", &["Variables"]),
    ("achievement_scanner", &["Achievements", "Variables"]),
    ("ai_area_scanner", &["AiAreas", "Variables"]),
    (
        "ai_strategy_plan_scanner",
        &["AiStrategyPlans", "Variables"],
    ),
    ("building_scanner", &["Buildings", "Variables"]),
    ("character_scanner", &["Characters", "Variables"]),
    ("focus_scanner", &["Focuses", "Variables"]),
    ("idea_scanner", &["Ideas", "Variables"]),
    ("portrait_scanner", &["Portraits", "Variables"]),
    ("resource_scanner", &["Resources", "Variables"]),
    ("sprite_scanner", &["Sprites"]),
    ("state_category_scanner", &["StateCategories", "Variables"]),
    ("terrain_scanner", &["Terrains", "Variables"]),
    ("unit_scanner", &["Units", "Variables"]),
    ("technology_scanner", &["Technologies", "Variables"]),
    ("bop_scanner", &["BalanceOfPower", "Variables"]),
    ("decision_scanner", &["Decisions", "Variables"]),
    ("equipment_scanner", &["Units", "Equipments", "Variables"]),
    ("gfx_scanner", &["Sprites"]),
    ("operation_scanner", &["Operations", "Variables"]),
    ("operation_phase_scanner", &["OperationPhases", "Variables"]),
    ("operation_token_scanner", &["OperationTokens", "Variables"]),
];

#[test]
fn standard_scanner_classification_snapshot() {
    let mut actual: Vec<(String, Vec<&'static str>)> = Vec::new();

    macro_rules! classify_entry {
        ($module:ident, $ty:ident, $kind:ident, $field:ident, $dir:expr, $ext:expr) => {{
            let path = format!("/mod/{}/00_probe.{}", $dir, $ext[0]);
            actual.push((stringify!($module).to_string(), category_names(&path)));
        }};
    }
    crate::for_each_standard_scanner!(classify_entry);

    assert_eq!(
        actual.len(),
        STANDARD_SCANNER_CLASSIFICATION.len(),
        "every for_each_standard_scanner! entry needs a snapshot row"
    );
    for (module, categories) in &actual {
        let Some((_, expected)) = STANDARD_SCANNER_CLASSIFICATION
            .iter()
            .find(|(name, _)| name == module)
        else {
            panic!("no classification snapshot row for standard scanner {module}");
        };
        assert_eq!(
            categories.as_slice(),
            *expected,
            "classification changed for standard scanner {module}"
        );
    }
}

/// Every `FileCategory` path must reach the incremental dispatcher with the
/// expected split: AST categories report `true`; the four raw-text categories
/// (localization, defines, countries, provinces) report `false` because they
/// refresh from content, not from `update_from_ast`. Removal must be wired for
/// every category (`remove_path_from_scanner_data` below).
#[test]
fn every_file_category_reaches_the_intended_update_dispatcher() {
    use crate::data::scanner_data::ScannerData;
    use crate::parser::parser::parse_script;
    use crate::scanner::incremental_scanner::{
        remove_path_from_scanner_data, update_scanner_data_from_ast,
    };

    const RAW_TEXT_CATEGORIES: &[&str] = &["Localization", "Defines", "Countries", "Provinces"];

    let (script, _) = parse_script("");
    for (path, expected) in CATEGORY_FIXTURES {
        let data = ScannerData::new();
        let updated = update_scanner_data_from_ast(&data, path, &script, "definition.csv");
        let expects_ast = expected
            .iter()
            .any(|category| !RAW_TEXT_CATEGORIES.contains(category));
        assert_eq!(
            updated, expects_ast,
            "AST-update dispatch result for {path} ({expected:?})"
        );

        remove_path_from_scanner_data(&data, path, "definition.csv");
    }
}

fn registry_names(source: &str, anchor: &str) -> Vec<String> {
    let start = source
        .find(anchor)
        .unwrap_or_else(|| panic!("registry anchor missing: {anchor}"))
        + anchor.len();
    let end = source[start..]
        .find("\n        ];")
        .unwrap_or_else(|| panic!("registry terminator missing after: {anchor}"))
        + start;
    let regex = regex::Regex::new(r"rules::([a-z0-9_]+::[A-Za-z_0-9]+)").unwrap();
    let mut names: Vec<String> = regex
        .captures_iter(&source[start..end])
        .map(|captures| captures[1].to_string())
        .collect();
    names.sort();
    names
}

/// Snapshot of the two registration lists `check_semantic` still hand-builds
/// (`backend.rs`). Transitional: when the `RuleSpec` registry replaces these
/// lists in Phase 1, this test is deleted with the source snapshot and
/// replaced by real introspection. Until then it makes any accidental drop or
/// addition visible in the diff.
#[test]
fn rule_registry_snapshot() {
    let source = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/backend.rs"));

    let visitors = registry_names(
        source,
        "let mut visitors: Vec<Box<dyn rules::visitor::AstVisitor>> = vec![",
    );
    assert_eq!(
        visitors,
        vec![
            "abilities::AbilityRule",
            "aces::AceVisitor",
            "ai_areas::AiAreaRule",
            "buildings::BuildingRule",
            "characters::CharacterRule",
            "decisions::DecisionsRule",
            "events::EventValidationRule",
            "ideologies::IdeologyDefinitionVisitor",
            "ideologies::IdeologyVisitor",
            "modifier_usage::ModifierUsageVisitor",
            "oob_regiments::OobRegimentVisitor",
            "portraits::PortraitRule",
            "provinces::ProvinceRule",
            "state_definitions::StateDefinitionRule",
            "strategic_regions::StrategicRegionRule",
        ]
    );

    let rules = registry_names(source, "let rules: Vec<Box<dyn ValidationRule>> = vec![");
    assert_eq!(
        rules,
        vec![
            "abilities::AbilityRule",
            "achievements::AchievementRule",
            "country_metadata::CountryMetadataRule",
            "country_tags::CountryTagRule",
            "decisions::DecisionsRule",
            "events::EventValidationRule",
            "focus_cost::FocusCostRule",
            "focus_search_filters::FocusSearchFilterRule",
            "ideas::IdeaRule",
            "ideologies::IdeologyRule",
            "leader_role_skills::LeaderRoleSkillRule",
            "localization::LocalizationRule",
            "on_actions::OnActionsRule",
            "operations::OperationDefinitionRule",
            "provinces::ProvinceRule",
            "sounds::SoundRule",
            "sprites::SpriteRule",
            "state_definitions::StateDefinitionRule",
            "terrains::TerrainRule",
            "traits::TraitRule",
            "v2_scope::V2ScopeRule",
            "variables::VariableRuleState",
        ]
    );
}
