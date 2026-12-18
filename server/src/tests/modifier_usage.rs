use crate::rules::modifier_usage::ModifierUsageVisitor;
use crate::scope::scope::initial_scope_for_uri;
use crate::test_support::TestCtx;
use crate::validation::advanced_validation::INCORRECT_MODIFIER_USAGE;
use tower_lsp_server::ls_types::{Diagnostic, DiagnosticSeverity, NumberOrString};

const IDEA_URI: &str = "/mod/common/ideas/zz_test_ideas.txt";
const DECISION_URI: &str = "/mod/common/decisions/zz_test_decisions.txt";
const TRAIT_URI: &str = "/mod/common/country_leader/zz_test_traits.txt";
const IDEOLOGY_URI: &str = "/mod/common/ideologies/zz_test_ideologies.txt";
const STATIC_MODIFIER_URI: &str = "/mod/common/modifiers/00_static_modifiers.txt";
const DYNAMIC_MODIFIER_URI: &str = "/mod/common/dynamic_modifiers/0_dynamic_modifiers.txt";
const UNIT_LEADER_TRAIT_URI: &str = "/mod/common/unit_leader/zz_test_traits.txt";

fn run_in(uri: &str, input: &str) -> Vec<Diagnostic> {
    let ctx = TestCtx::new();
    let initial = initial_scope_for_uri(uri);
    ctx.walk(
        input,
        uri,
        initial,
        vec![],
        vec![ModifierUsageVisitor::visitor()],
    )
}

fn modifier_diags(diags: &[Diagnostic]) -> Vec<&Diagnostic> {
    diags
        .iter()
        .filter(|d| {
            matches!(
                &d.code,
                Some(NumberOrString::String(code)) if code == INCORRECT_MODIFIER_USAGE
            )
        })
        .collect()
}

fn idea_with_modifier(modifier_block: &str) -> String {
    format!(
        "ideas = {{\n\tcountry = {{\n\t\ttest_idea = {{\n\t\t\t{modifier_block}\n\t\t}}\n\t}}\n}}"
    )
}

#[test]
fn idea_modifier_supply_factor_is_flagged() {
    let input = idea_with_modifier("modifier = {\n\t\t\t\tsupply_factor = -0.1\n\t\t\t}");
    let diags = run_in(IDEA_URI, &input);
    let hits = modifier_diags(&diags);
    assert_eq!(hits.len(), 1, "expected one HOM3033, got: {diags:#?}");
    let hit = hits[0];
    assert_eq!(hit.severity, Some(DiagnosticSeverity::WARNING));
    assert_eq!(
        hit.range.start.line, 4,
        "range should point at the key line"
    );
    assert!(
        hit.message.contains("supply_consumption_factor"),
        "message should name the replacement: {}",
        hit.message
    );
    assert!(
        hit.message.contains("no-op") && hit.message.contains("invert"),
        "message should stay short and actionable: {}",
        hit.message
    );
}

#[test]
fn idea_targeted_modifier_supply_factor_is_flagged() {
    let input = idea_with_modifier(
        "targeted_modifier = {\n\t\t\t\ttag = SAV\n\t\t\t\tsupply_factor = 0.05\n\t\t\t}",
    );
    let diags = run_in(IDEA_URI, &input);
    assert_eq!(modifier_diags(&diags).len(), 1, "{diags:#?}");
}

#[test]
fn idea_supply_consumption_factor_is_clean() {
    let input =
        idea_with_modifier("modifier = {\n\t\t\t\tsupply_consumption_factor = -0.1\n\t\t\t}");
    let diags = run_in(IDEA_URI, &input);
    assert!(modifier_diags(&diags).is_empty(), "{diags:#?}");
}

#[test]
fn uppercase_modifier_key_is_flagged() {
    let input = idea_with_modifier("modifier = {\n\t\t\t\tSUPPLY_FACTOR = -0.1\n\t\t\t}");
    let diags = run_in(IDEA_URI, &input);
    assert_eq!(modifier_diags(&diags).len(), 1, "{diags:#?}");
}

#[test]
fn stack_resets_between_sibling_ideas() {
    let input = "ideas = {
\tcountry = {
\t\tbad_idea = {
\t\t\tmodifier = {
\t\t\t\tsupply_factor = -0.1
\t\t\t}
\t\t}
\t\tgood_idea = {
\t\t\tmodifier = {
\t\t\t\tsupply_consumption_factor = 0.1
\t\t\t}
\t\t}
\t}
}";
    let diags = run_in(IDEA_URI, input);
    let hits = modifier_diags(&diags);
    assert_eq!(hits.len(), 1, "{diags:#?}");
    assert_eq!(hits[0].range.start.line, 4);
}

#[test]
fn nested_modifier_block_inside_idea_effect_is_not_flagged() {
    // Only an idea's own modifier/targeted_modifier block is checked — a
    // modifier nested in an effect (e.g. an opinion modifier) is not one.
    let input = "ideas = {
\tcountry = {
\t\ttest_idea = {
\t\t\ton_add = {
\t\t\t\tadd_opinion_modifier = {
\t\t\t\t\tmodifier = {
\t\t\t\t\t\tsupply_factor = 0.1
\t\t\t\t\t}
\t\t\t\t}
\t\t\t}
\t\t}
\t}
}";
    let diags = run_in(IDEA_URI, input);
    assert!(modifier_diags(&diags).is_empty(), "{diags:#?}");
}

#[test]
fn decision_level_modifier_supply_factor_is_flagged() {
    let input = "test_category = {
\ttest_decision = {
\t\tmodifier = {
\t\t\tsupply_factor = 0.4
\t\t}
\t}
}";
    let diags = run_in(DECISION_URI, input);
    let hits = modifier_diags(&diags);
    assert_eq!(hits.len(), 1, "{diags:#?}");
    assert_eq!(hits[0].range.start.line, 3);
}

#[test]
fn nested_modifier_block_inside_decision_is_not_flagged() {
    // `ai_will_do`'s weight modifier (and effect-nested modifier blocks) are
    // not the decision-level timer modifier payload.
    let input = "test_category = {
\ttest_decision = {
\t\tai_will_do = {
\t\t\tmodifier = {
\t\t\t\tsupply_factor = 0.1
\t\t\t}
\t\t}
\t}
}";
    let diags = run_in(DECISION_URI, input);
    assert!(modifier_diags(&diags).is_empty(), "{diags:#?}");
}

#[test]
fn country_leader_trait_supply_factor_is_flagged() {
    let input = "leader_traits = {\n\ttest_trait = {\n\t\tsupply_factor = 0.1\n\t}\n}";
    let diags = run_in(TRAIT_URI, input);
    let hits = modifier_diags(&diags);
    assert_eq!(hits.len(), 1, "{diags:#?}");
    assert_eq!(hits[0].range.start.line, 2);
}

#[test]
fn country_leader_trait_hidden_modifier_supply_factor_is_flagged() {
    let input = "leader_traits = {\n\ttest_trait = {\n\t\thidden_modifier = {\n\t\t\tsupply_factor = 0.1\n\t\t}\n\t}\n}";
    let diags = run_in(TRAIT_URI, input);
    assert_eq!(modifier_diags(&diags).len(), 1, "{diags:#?}");
}

#[test]
fn country_leader_trait_trigger_block_is_not_flagged() {
    let input = "leader_traits = {\n\ttest_trait = {\n\t\tallowed = {\n\t\t\tsupply_factor = 0.1\n\t\t}\n\t}\n}";
    let diags = run_in(TRAIT_URI, input);
    assert!(modifier_diags(&diags).is_empty(), "{diags:#?}");
}

#[test]
fn ideology_modifier_supply_factor_is_flagged() {
    let input = "ideologies = {\n\ttest_ideology = {\n\t\tmodifiers = {\n\t\t\tsupply_factor = -0.1\n\t\t}\n\t}\n}";
    let diags = run_in(IDEOLOGY_URI, input);
    let hits = modifier_diags(&diags);
    assert_eq!(hits.len(), 1, "{diags:#?}");
    assert_eq!(hits[0].range.start.line, 3);
}

#[test]
fn ideology_faction_modifier_supply_factor_is_flagged() {
    let input = "ideologies = {\n\ttest_ideology = {\n\t\tfaction_modifiers = {\n\t\t\tsupply_factor = -0.1\n\t\t}\n\t}\n}";
    let diags = run_in(IDEOLOGY_URI, input);
    assert_eq!(modifier_diags(&diags).len(), 1, "{diags:#?}");
}

#[test]
fn ideology_sub_ideology_body_is_not_flagged() {
    let input = "ideologies = {\n\ttest_ideology = {\n\t\ttypes = {\n\t\t\tsub_ideology = {\n\t\t\t\tsupply_factor = -0.1\n\t\t\t}\n\t\t}\n\t}\n}";
    let diags = run_in(IDEOLOGY_URI, input);
    assert!(modifier_diags(&diags).is_empty(), "{diags:#?}");
}

#[test]
fn weather_static_modifier_supply_factor_is_clean() {
    // State/province-scope static modifiers legitimately use supply_factor.
    let input = "weather_snow = {\n\tsupply_factor = -0.10\n}";
    let diags = run_in(STATIC_MODIFIER_URI, input);
    assert!(modifier_diags(&diags).is_empty(), "{diags:#?}");
}

#[test]
fn state_dynamic_modifier_supply_factor_is_clean() {
    // A dynamic modifier's scope is where add_dynamic_modifier applies it;
    // state-scoped ones keep supply_factor.
    let input = "sov_defend_moscow = {\n\tsupply_factor = 0.15\n}";
    let diags = run_in(DYNAMIC_MODIFIER_URI, input);
    assert!(modifier_diags(&diags).is_empty(), "{diags:#?}");
}

#[test]
fn collect_supply_factor_ranges_matches_rule_contexts() {
    let idea = idea_with_modifier("modifier = {\n\t\t\t\tsupply_factor = -0.1\n\t\t\t}");
    let (script, _) = crate::parser::parser::parse_script(&idea);
    let ranges = crate::rules::modifier_usage::collect_supply_factor_ranges(
        IDEA_URI,
        &script.entries,
        &script.source,
    );
    assert_eq!(ranges.len(), 1);
    assert_eq!(ranges[0].start_line, 4);

    // A legal state-scope usage in the same text shape must not be collected.
    let dyn_mod = "sov_defend_moscow = {\n\tsupply_factor = 0.15\n}";
    let (script, _) = crate::parser::parser::parse_script(dyn_mod);
    let ranges = crate::rules::modifier_usage::collect_supply_factor_ranges(
        DYNAMIC_MODIFIER_URI,
        &script.entries,
        &script.source,
    );
    assert!(ranges.is_empty());
}

#[test]
fn collect_supply_factor_ranges_covers_decisions_and_traits() {
    let decision = "test_category = {\n\ttest_decision = {\n\t\tmodifier = {\n\t\t\tsupply_factor = 0.4\n\t\t}\n\t}\n}";
    let (script, _) = crate::parser::parser::parse_script(decision);
    let ranges = crate::rules::modifier_usage::collect_supply_factor_ranges(
        DECISION_URI,
        &script.entries,
        &script.source,
    );
    assert_eq!(ranges.len(), 1);

    let trait_txt = "leader_traits = {\n\ttest_trait = {\n\t\thidden_modifier = {\n\t\t\tsupply_factor = 0.1\n\t\t}\n\t}\n}";
    let (script, _) = crate::parser::parser::parse_script(trait_txt);
    let ranges = crate::rules::modifier_usage::collect_supply_factor_ranges(
        TRAIT_URI,
        &script.entries,
        &script.source,
    );
    assert_eq!(ranges.len(), 1);
}

#[test]
fn unit_leader_trait_supply_factor_is_clean() {
    // Unit-leader traits are deliberately outside this rule: their bag
    // resolves on the leader/unit, not the country.
    let input = "leader_traits = {\n\ttest_trait = {\n\t\tsupply_factor = 0.1\n\t}\n}";
    let diags = run_in(UNIT_LEADER_TRAIT_URI, input);
    assert!(modifier_diags(&diags).is_empty(), "{diags:#?}");
}
