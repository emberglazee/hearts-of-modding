use crate::rules::ValidationRule;
use crate::rules::operations::OperationDefinitionRule;
use crate::rules::v2_scope::V2ScopeRule;
use crate::scope::scope::initial_scope_for_uri;
use crate::test_support::TestCtx;
use crate::utils::lsp_convert::RangeMapper;
use crate::validation::advanced_validation::{
    INVALID_OPERATION_VALUE, OPERATION_MISSING_REQUIRED_FIELD, UNKNOWN_OPERATION_KEY,
    UNKNOWN_OPERATION_PHASE, UNKNOWN_OPERATION_TOKEN,
};
use tower_lsp_server::ls_types::{Diagnostic, NumberOrString};

const OPS_URI: &str = "/mod/common/operations/zz_test.txt";
const PHASES_URI: &str = "/mod/common/operation_phases/zz_phases.txt";
const TOKENS_URI: &str = "/mod/common/operation_tokens/zz_tokens.txt";

const PHASE_SEED: &str = "test_phase = {\n\tname = test_phase\n\tdesc = test_phase_desc\n\ticon = GFX_phase\n\tpicture = GFX_phase_pic\n}\n";

const TOKEN_SEED: &str =
    "token_army = {\n\tname = TOKEN_ARMY\n\tdesc = TOKEN_ARMY_DESC\n\ticon = GFX_token\n}\n";

const VALID_OPERATION: &str = r#"test_operation = {
	icon = GFX_operation_test
	map_icon = GFX_operation_test_map
	name = test_operation
	desc = test_operation_desc
	priority = 10
	days = 30
	operatives = 1
	network_strength = 50
	risk_chance = 0.2
	visible = { always = yes }
	available = { always = yes }
	allowed = { original_tag = GER }
	phases = {
		test_phase = { base = 100 }
	}
	awarded_tokens = { token_army }
	required_tokens = { token_army }
	equipment = { infantry_equipment = 100 }
	selection_target = { targets = { GER } }
	selection_target_state = { has_resistance = yes }
	target_type = strategic_region
	outcome_execute = { add_compliance = -10 }
}"#;

/// Run the file-level rule the way `Backend::check_semantic` does: one
/// `check_block` call over the parsed top-level entries (NOT `TestCtx::walk`,
/// which only drives the per-assignment traversal and visitors).
fn run_rule_with(ctx: &TestCtx, uri: &str, input: &str) -> Vec<Diagnostic> {
    let (script, _) = crate::parser::parser::parse_script(input);
    let range_mapper = RangeMapper::new(&script.source);
    let vctx = ctx.build_context(uri, &script.source, &range_mapper);
    let mut diags = Vec::new();
    OperationDefinitionRule.check_block(&script.entries, &vctx, &mut diags);
    diags
}

fn run_rule(input: &str) -> Vec<Diagnostic> {
    let ctx = TestCtx::new()
        .with_file(PHASES_URI, PHASE_SEED)
        .with_file(TOKENS_URI, TOKEN_SEED);
    run_rule_with(&ctx, OPS_URI, input)
}

fn code_count(diags: &[Diagnostic], code: &str) -> usize {
    diags
        .iter()
        .filter(|d| matches!(&d.code, Some(NumberOrString::String(c)) if c == code))
        .count()
}

fn walk_scope(uri: &str, input: &str) -> Vec<Diagnostic> {
    let ctx = TestCtx::new().with_scope_validation(true);
    let initial = initial_scope_for_uri(uri);
    ctx.walk(input, uri, initial, vec![Box::new(V2ScopeRule)], vec![])
}

fn mismatched(diags: &[Diagnostic]) -> Vec<String> {
    diags
        .iter()
        .filter(|d| d.message.contains("is not valid in"))
        .map(|d| d.message.clone())
        .collect()
}

#[test]
fn scanner_captures_fields_phases_and_tokens() {
    let (script, _) = crate::parser::parser::parse_script(VALID_OPERATION);
    let mut map = std::collections::HashMap::new();
    crate::scanner::operation_scanner::find_operations_in_entries(
        &script.entries,
        &script.source,
        OPS_URI,
        &mut map,
    );
    let op = map.get("test_operation").expect("test_operation parsed");
    assert_eq!(op.phases.len(), 1);
    assert_eq!(op.phases[0].name, "test_phase");
    assert_eq!(op.awarded_tokens.len(), 1);
    assert_eq!(op.awarded_tokens[0].name, "token_army");
    assert_eq!(op.required_tokens.len(), 1);
    assert_eq!(op.required_tokens[0].name, "token_army");
    let days = op
        .fields
        .iter()
        .find(|f| f.name == "days")
        .expect("days field");
    assert_eq!(days.value.as_deref(), Some("30"));
    let visible = op
        .fields
        .iter()
        .find(|f| f.name == "visible")
        .expect("visible block");
    assert_eq!(visible.value, None);
}

#[test]
fn scanner_captures_phase_and_token_ids() {
    let ctx = TestCtx::new()
        .with_file(PHASES_URI, PHASE_SEED)
        .with_file(TOKENS_URI, TOKEN_SEED);
    let data = ctx.scanner_data();
    assert!(data.operation_phases.contains_key("test_phase"));
    assert!(data.operation_tokens.contains_key("token_army"));
    assert_eq!(data.operation_phases.len(), 1);
    assert_eq!(data.operation_tokens.len(), 1);
}

#[test]
fn operation_entities_resolve_through_entity_lookup() {
    let ctx = TestCtx::new()
        .with_file(OPS_URI, VALID_OPERATION)
        .with_file(PHASES_URI, PHASE_SEED)
        .with_file(TOKENS_URI, TOKEN_SEED);
    let lookup = crate::data::entity_lookup::EntityLookup::new(ctx.scanner_data());
    let op = lookup.find_definition("test_operation");
    assert!(
        op.iter()
            .any(|loc| loc.kind == crate::data::entity_lookup::EntityKind::Operation),
        "operation definition missing from lookup: {op:#?}"
    );
    let phase = lookup.find_definition("test_phase");
    assert!(
        phase
            .iter()
            .any(|loc| loc.kind == crate::data::entity_lookup::EntityKind::OperationPhase),
        "operation phase missing from lookup: {phase:#?}"
    );
    let token = lookup.find_definition("token_army");
    assert!(
        token
            .iter()
            .any(|loc| loc.kind == crate::data::entity_lookup::EntityKind::OperationToken),
        "operation token missing from lookup: {token:#?}"
    );
}

#[test]
fn operation_registries_track_add_edit_delete() {
    use crate::parser::parser::parse_script;
    use crate::scanner::incremental_scanner::{
        remove_path_from_scanner_data, update_scanner_data_from_ast,
    };

    let data = crate::data::scanner_data::ScannerData::new();

    // ── operations ──
    let path = "/mod/common/operations/00_ops.txt";
    let (script, _) = parse_script("zz_op = { days = 1 }");
    update_scanner_data_from_ast(&data, path, &script, "definition.csv");
    assert!(data.operations.contains_key("zz_op"));
    let (script, _) = parse_script("zz_op2 = { days = 2 }");
    update_scanner_data_from_ast(&data, path, &script, "definition.csv");
    assert!(data.operations.contains_key("zz_op2"));
    assert!(!data.operations.contains_key("zz_op"));
    assert_eq!(data.operations.len(), 1);
    remove_path_from_scanner_data(&data, path, "definition.csv");
    assert_eq!(data.operations.len(), 0);

    // ── operation phases ──
    let path = "/mod/common/operation_phases/00_phases.txt";
    let (script, _) = parse_script("phase_a = { name = x }");
    update_scanner_data_from_ast(&data, path, &script, "definition.csv");
    assert!(data.operation_phases.contains_key("phase_a"));
    let (script, _) = parse_script("phase_b = { name = y }");
    update_scanner_data_from_ast(&data, path, &script, "definition.csv");
    assert!(data.operation_phases.contains_key("phase_b"));
    assert!(!data.operation_phases.contains_key("phase_a"));
    assert_eq!(data.operation_phases.len(), 1);
    remove_path_from_scanner_data(&data, path, "definition.csv");
    assert_eq!(data.operation_phases.len(), 0);

    // ── operation tokens ──
    let path = "/mod/common/operation_tokens/00_tokens.txt";
    let (script, _) = parse_script("token_a = { name = x }");
    update_scanner_data_from_ast(&data, path, &script, "definition.csv");
    assert!(data.operation_tokens.contains_key("token_a"));
    let (script, _) = parse_script("token_b = { name = y }");
    update_scanner_data_from_ast(&data, path, &script, "definition.csv");
    assert!(data.operation_tokens.contains_key("token_b"));
    assert!(!data.operation_tokens.contains_key("token_a"));
    assert_eq!(data.operation_tokens.len(), 1);
    remove_path_from_scanner_data(&data, path, "definition.csv");
    assert_eq!(data.operation_tokens.len(), 0);
}

#[test]
fn valid_operation_is_clean() {
    let diags = run_rule(VALID_OPERATION);
    assert!(
        diags.is_empty(),
        "valid fixture should be clean, got {diags:#?}"
    );
}

#[test]
fn unknown_key_is_flagged() {
    let diags = run_rule(
        "zz_op = { days = 1 operatives = 1 network_strength = 1 phases = { } bogus_key = yes }",
    );
    assert_eq!(code_count(&diags, UNKNOWN_OPERATION_KEY), 1, "{diags:#?}");
    assert!(diags[0].message.contains("bogus_key"));
}

#[test]
fn missing_required_keys_are_flagged() {
    let diags = run_rule("zz_op = { icon = GFX_x }");
    assert_eq!(
        code_count(&diags, OPERATION_MISSING_REQUIRED_FIELD),
        4,
        "{diags:#?}"
    );
    for key in ["days", "operatives", "network_strength", "phases"] {
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains(&format!("'{key}'"))),
            "missing message for {key}: {diags:#?}"
        );
    }
}

#[test]
fn invalid_value_shapes_types_and_ranges_are_flagged() {
    let input = r#"zz_op = {
	days = "many"
	operatives = 1
	network_strength = 150
	risk_chance = 1.5
	return_on_complete = maybe
	target_type = continent
	phases = { test_phase = { base = fast } }
}"#;
    let diags = run_rule(input);
    assert_eq!(code_count(&diags, INVALID_OPERATION_VALUE), 6, "{diags:#?}");
}

#[test]
fn unknown_phase_is_flagged() {
    let diags = run_rule(
        "zz_op = { days = 1 operatives = 1 network_strength = 1 phases = { missing_phase = { base = 10 } } }",
    );
    assert_eq!(code_count(&diags, UNKNOWN_OPERATION_PHASE), 1, "{diags:#?}");
    assert!(diags[0].message.contains("missing_phase"));
}

#[test]
fn unknown_phase_entry_key_is_flagged() {
    let diags = run_rule(
        "zz_op = { days = 1 operatives = 1 network_strength = 1 phases = { test_phase = { base = 10 bogus_phase_key = yes } } }",
    );
    assert_eq!(code_count(&diags, UNKNOWN_OPERATION_KEY), 1, "{diags:#?}");
    assert!(diags[0].message.contains("bogus_phase_key"));
}

#[test]
fn unknown_token_is_flagged() {
    let diags = run_rule(
        "zz_op = { days = 1 operatives = 1 network_strength = 1 phases = { test_phase = { base = 1 } } awarded_tokens = { token_nope } required_tokens = { token_army token_other } }",
    );
    assert_eq!(code_count(&diags, UNKNOWN_OPERATION_TOKEN), 2, "{diags:#?}");
    assert!(diags.iter().any(|d| d.message.contains("token_nope")));
    assert!(diags.iter().any(|d| d.message.contains("token_other")));
}

#[test]
fn cross_reference_checks_are_skipped_when_registries_are_empty() {
    let ctx = TestCtx::new();
    let diags = run_rule_with(
        &ctx,
        OPS_URI,
        "zz_op = { days = 1 operatives = 1 network_strength = 1 phases = { missing_phase = { base = 1 } } awarded_tokens = { token_nope } }",
    );
    assert_eq!(code_count(&diags, UNKNOWN_OPERATION_PHASE), 0, "{diags:#?}");
    assert_eq!(code_count(&diags, UNKNOWN_OPERATION_TOKEN), 0, "{diags:#?}");
}

#[test]
fn other_files_are_ignored() {
    let diags = run_rule_with(
        &TestCtx::new(),
        "/mod/common/ideas/zz_test.txt",
        "zz_op = { bogus_key = yes }",
    );
    assert!(diags.is_empty(), "{diags:#?}");
}

#[test]
fn from_from_in_operation_is_state() {
    let diags = walk_scope(
        OPS_URI,
        "zz_op = { outcome_execute = { FROM.FROM = { add_resistance_target = { amount = 10 } } } }",
    );
    assert!(
        mismatched(&diags).is_empty(),
        "FROM.FROM should be State in operations: {diags:#?}"
    );
}

#[test]
fn operation_scope_fix_is_gated_to_operations() {
    // Control 1: FROM.FROM outside an operations file still resolves to Country.
    let diags = walk_scope(
        "/mod/common/decisions/zz_test.txt",
        "zz_cat = { zz_decision = { complete_effect = { FROM.FROM = { add_resistance_target = { amount = 10 } } } } }",
    );
    assert!(
        mismatched(&diags)
            .iter()
            .any(|m| m.contains("add_resistance_target")),
        "control outside operations should still flag: {diags:#?}"
    );

    // Control 2: a State-only effect directly inside an operation body is still Country.
    let diags = walk_scope(
        OPS_URI,
        "zz_op = { outcome_execute = { add_resistance_target = { amount = 10 } } }",
    );
    assert!(
        mismatched(&diags)
            .iter()
            .any(|m| m.contains("add_resistance_target")),
        "control outside FROM.FROM should still flag: {diags:#?}"
    );
}

#[test]
fn static_keywords_cover_operation_vocabulary() {
    let keywords = crate::backend::build_static_semantic_keywords();
    for key in [
        "map_icon",
        "priority",
        "days",
        "danger_level",
        "operatives",
        "network_strength",
        "is_captured_cipher",
        "prevent_captured_operative_to_die",
        "is_staged_coup",
        "time_multiplier",
        "cost_multiplier",
        "experience",
        "scale_cost_independent_of_target",
        "phases",
        "risk_chance",
        "risk_modifiers",
        "awarded_tokens",
        "cost_modifiers",
        "operation_target",
        "selection_target",
        "selection_target_state",
        "target_type",
        "equipment",
        "required_tokens",
        "target_weight",
        "requirements",
        "return_on_complete",
        "on_start",
        "outcome_potential",
        "outcome_extra_chance",
        "outcome_modifiers",
        "outcome_execute",
        "outcome_extra_execute",
        "will_lead_to_war_with",
        "base",
        "modifier",
    ] {
        assert!(keywords.contains(key), "missing static keyword {key}");
    }
}
