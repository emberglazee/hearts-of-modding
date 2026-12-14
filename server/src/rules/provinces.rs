use std::collections::HashSet;

use crate::parser::ast;
use crate::rules::visitor::AstVisitor;
use crate::rules::{ParentContext, ValidationContext, ValidationRule};
use crate::scope::scope::ScopeStack;
use tower_lsp_server::ls_types::{Diagnostic, DiagnosticSeverity, NumberOrString};

/// Validates province references.
///
/// Per-entry: checks `province`, `on_province`, `is_province_id`, and
/// `victory_points` values against known province IDs.
///
/// Block-level (via AstVisitor): validates victory points reference
/// provinces in the state — accumulates data during the walk and
/// cross-references in `after_walk`.
pub(crate) struct ProvinceRule;

impl ValidationRule for ProvinceRule {
    fn check_assignment(
        &self,
        ass: &ast::Assignment,
        ctx: &ValidationContext,
        _scope: &ScopeStack,
        _pushed_scope: bool,
        _parent: ParentContext<'_>,
        diags: &mut Vec<Diagnostic>,
    ) {
        let key_lower = ass.key_text(ctx.source).to_ascii_lowercase();

        // Province existence checks
        if key_lower == "province" || key_lower == "on_province" || key_lower == "is_province_id" {
            check_is_province(&ass.value, ctx, diags);
            return;
        }

        if key_lower == "victory_points" {
            if let ast::Value::Block(entries) = &ass.value.value {
                for entry in entries {
                    if let ast::Entry::Value(val) = entry {
                        check_is_province(val, ctx, diags);
                        break;
                    }
                }
            }
        }
    }

    fn check_block(
        &self,
        _entries: &[ast::Entry],
        _ctx: &ValidationContext,
        _diags: &mut Vec<Diagnostic>,
    ) {
    }
}

/// Simple province ID existence check.
fn check_is_province(val: &ast::NodeedValue, ctx: &ValidationContext, diags: &mut Vec<Diagnostic>) {
    let id_opt = match &val.value {
        ast::Value::Number(n) => Some(*n as u32),
        ast::Value::String(s) => s.resolve(ctx.source).parse::<u32>().ok(),
        _ => None,
    };

    if let Some(id) = id_opt {
        if !ctx.provinces.is_empty() && !ctx.provinces.contains_key(&id) {
            diags.push(Diagnostic {
                range: ctx.range(&val.range),
                severity: Some(DiagnosticSeverity::WARNING),
                message: format!("Unknown province ID: {}", id),
                code: Some(NumberOrString::String(
                    crate::validation::advanced_validation::UNKNOWN_PROVINCE_ID.to_string(),
                )),
                source: Some("Hearts of Modding".to_string()),
                ..Default::default()
            });
        }
    }
}

/// Visitor state for victory point cross-reference.
///
/// For a state definition like:
/// ```hoi4
/// state = {
///     provinces = { 1 2 3 }
///     victory_points = { 1 10 3 5 }
/// }
/// ```
/// The visitor accumulates the province set and VP pairs during
/// `enter_assignment`. `after_walk` cross-references once both
/// data sets are collected.
///
/// `victory_points` REPEATS as separate blocks: a block holds exactly one
/// (province, score) pair, so a state with several victory points carries
/// one block per province (vanilla `38-Sweden.txt`). VP ids therefore
/// ACCUMULATE across blocks — assigning would keep only the last block and
/// silently skip every province declared earlier in the file.
struct ProvinceVpVisitor {
    /// Set of province IDs from `provinces = { ... }`
    state_provinces: Option<HashSet<i32>>,
    /// Victory point province IDs with their source ranges, accumulated
    /// across repeated `victory_points` blocks
    victory_points: Option<Vec<(i32, ast::Range)>>,
    /// Depth inside a `state = { }` block, so `id` is read from the state
    /// and not from a nested block.
    in_state: u32,
    /// This state's own id. Excludes a registry entry for the file being
    /// edited from the "belongs to" lookup, since that entry can lag the
    /// buffer.
    self_id: Option<u32>,
}

impl ProvinceVpVisitor {
    fn new() -> Self {
        Self {
            state_provinces: None,
            victory_points: None,
            in_state: 0,
            self_id: None,
        }
    }
}

impl AstVisitor for ProvinceVpVisitor {
    fn enter_assignment(
        &mut self,
        ass: &ast::Assignment,
        ctx: &ValidationContext,
        _scope: &ScopeStack,
        _diags: &mut Vec<Diagnostic>,
    ) {
        let key_lower = ass.key_text(ctx.source).to_ascii_lowercase();
        let is_block = matches!(
            &ass.value.value,
            ast::Value::Block(_) | ast::Value::TaggedBlock(_, _, _)
        );

        if key_lower == "state" && is_block {
            self.in_state += 1;
            return;
        }
        if self.in_state > 0 && key_lower == "id" && self.self_id.is_none() {
            if let ast::Value::Number(n) = &ass.value.value
                && *n >= 0.0
            {
                self.self_id = Some(*n as u32);
            }
            return;
        }

        // Collect province IDs from `provinces = { ... }`
        if key_lower == "provinces" {
            if let ast::Value::Block(entries) = &ass.value.value {
                let mut provs = HashSet::new();
                for entry in entries {
                    if let ast::Entry::Value(val) = entry {
                        match &val.value {
                            ast::Value::Number(n) => {
                                provs.insert(*n as i32);
                            }
                            ast::Value::String(s) => {
                                if let Ok(n) = s.resolve(ctx.source).parse::<i32>() {
                                    provs.insert(n);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                self.state_provinces = Some(provs);
            }
            return;
        }

        // Collect victory points from `victory_points = { ... }`
        if key_lower == "victory_points" {
            if let ast::Value::Block(entries) = &ass.value.value {
                let mut values: Vec<(i32, ast::Range)> = Vec::new();
                for entry in entries {
                    if let ast::Entry::Value(val) = entry {
                        let num = match &val.value {
                            ast::Value::Number(n) => Some(*n as i32),
                            ast::Value::String(s) => s.resolve(ctx.source).parse::<i32>().ok(),
                            _ => None,
                        };
                        if let Some(n) = num {
                            values.push((n, val.range.clone()));
                        }
                    }
                }
                // Parse pairs: (province_id, vp_value). The first of each
                // pair is the province, accumulated ACROSS repeated blocks
                // — a state file splits `victory_points` per province, so an
                // assign here would keep only the file's last block.
                let vps = self.victory_points.get_or_insert_with(Vec::new);
                for i in (0..values.len()).step_by(2) {
                    vps.push(values[i].clone());
                }
            }
        }
    }

    fn exit_assignment(
        &mut self,
        ass: &ast::Assignment,
        ctx: &ValidationContext,
        _scope: &ScopeStack,
        _diags: &mut Vec<Diagnostic>,
    ) {
        let is_block = matches!(
            &ass.value.value,
            ast::Value::Block(_) | ast::Value::TaggedBlock(_, _, _)
        );
        if is_block && ass.key_text(ctx.source).eq_ignore_ascii_case("state") {
            self.in_state = self.in_state.saturating_sub(1);
        }
    }

    fn after_walk(&mut self, ctx: &ValidationContext, diags: &mut Vec<Diagnostic>) {
        // Cross-reference: check that VP provinces exist in the state's province list
        if let (Some(provs), Some(vps)) =
            (self.state_provinces.as_ref(), self.victory_points.as_ref())
        {
            for (vp_province, range) in vps {
                if !provs.contains(vp_province) {
                    diags.push(Diagnostic {
                        range: ctx.range(range),
                        severity: Some(DiagnosticSeverity::WARNING),
                        message: format!(
                            "Victory point province {} is not in the state's province list{}",
                            vp_province,
                            owner_suffix(&owner_states(ctx, *vp_province, self.self_id))
                        ),
                        code: Some(NumberOrString::String(
                            crate::validation::advanced_validation::VICTORY_POINT_PROVINCE_NOT_IN_STATE
                                .to_string(),
                        )),
                        source: Some("Hearts of Modding".to_string()),
                        data: Some(serde_json::json!({
                            "fix": "Remove this victory point or add the province to the state"
                        })),
                        ..Default::default()
                    });
                }
            }
        }
    }
}

/// State ids whose `provinces` list contains `province`, excluding `self_id`.
///
/// The registry entry for the file being edited can lag the buffer, so the
/// state under validation is excluded by id. Without that, a province just
/// removed from the state would be reported as belonging to the state itself.
fn owner_states(ctx: &ValidationContext, province: i32, self_id: Option<u32>) -> Vec<u32> {
    if province < 0 {
        return Vec::new();
    }
    let province = province as u32;
    let mut owners: Vec<u32> = ctx
        .states
        .iter()
        .filter(|entry| {
            Some(*entry.key()) != self_id && entry.value().provinces.contains(&province)
        })
        .map(|entry| *entry.key())
        .collect();
    owners.sort_unstable();
    owners
}

/// `; it belongs to state 778` / `; it belongs to states 2, 3`, or nothing
/// when no scanned state lists the province. Single-file analysis has no
/// state registry, so silence must not claim the province is unowned.
fn owner_suffix(owners: &[u32]) -> String {
    match owners {
        [] => String::new(),
        [one] => format!("; it belongs to state {}", one),
        many => {
            let list = many
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            format!("; it belongs to states {}", list)
        }
    }
}

impl ProvinceRule {
    pub(crate) fn vp_visitor() -> Box<dyn AstVisitor> {
        Box::new(ProvinceVpVisitor::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scope::scope::Scope;
    use crate::test_support::TestCtx;
    use crate::validation::advanced_validation::VICTORY_POINT_PROVINCE_NOT_IN_STATE;

    const STATE_URI: &str = "/mod/history/states/1-Test.txt";

    fn vp_diags(input: &str) -> Vec<Diagnostic> {
        vp_diags_with(&TestCtx::new(), input)
    }

    fn vp_diags_with(ctx: &TestCtx, input: &str) -> Vec<Diagnostic> {
        ctx.walk(
            input,
            STATE_URI,
            Scope::Global,
            vec![],
            vec![ProvinceRule::vp_visitor()],
        )
    }

    /// Seed the scanned state registry, which is what the owner lookup reads.
    fn seed_state(ctx: &mut TestCtx, id: u32, provinces: &[u32]) {
        ctx.data().states.insert(
            id,
            crate::scanner::state_scanner::State {
                id,
                name: format!("STATE_{id}"),
                provinces: provinces.to_vec(),
                path: crate::data::interner::InternedStr::from("history/states/test.txt"),
                range: ast::Range {
                    start_line: 0,
                    start_col: 0,
                    end_line: 0,
                    end_col: 1,
                },
            },
        );
    }

    fn vp_warnings(diags: &[Diagnostic]) -> Vec<&Diagnostic> {
        diags
            .iter()
            .filter(|d| {
                d.code
                    == Some(NumberOrString::String(
                        VICTORY_POINT_PROVINCE_NOT_IN_STATE.to_string(),
                    ))
            })
            .collect()
    }

    #[test]
    fn test_vp_outside_state_warns() {
        let diags = vp_diags(
            "state = { id = 1 provinces = { 7 } history = { victory_points = { 9 10 } } }",
        );
        let hits = vp_warnings(&diags);
        assert_eq!(hits.len(), 1, "one warning for province 9: {:?}", diags);
        assert_eq!(
            hits[0].severity,
            Some(DiagnosticSeverity::WARNING),
            "HOM2001 is a WARNING, not a hint"
        );
    }

    /// State files split `victory_points` into one block per province, so a
    /// foreign province in an EARLY block must still be checked. Assigning
    /// instead of accumulating kept only the last block and silenced the
    /// reference consumer mod's state 91, whose foreign VP is the first block.
    #[test]
    fn test_vp_accumulates_across_repeated_blocks() {
        let mut ctx = TestCtx::new();
        seed_state(&mut ctx, 2, &[9]);
        let diags = vp_diags_with(
            &ctx,
            "state = { id = 1 provinces = { 7 8 } history = { \
             victory_points = { 9 10 } victory_points = { 8 5 } victory_points = { 7 25 } } }",
        );
        let hits = vp_warnings(&diags);
        assert_eq!(hits.len(), 1, "only province 9 is foreign: {:?}", diags);
        assert!(
            hits[0].message.contains('9'),
            "the warning names the foreign province: {}",
            hits[0].message
        );
        assert!(
            hits[0].message.contains("belongs to state 2"),
            "the warning names the owning state: {}",
            hits[0].message
        );
    }

    /// The state under validation is excluded from the owner lookup, so a
    /// registry entry that still lists the province (the file was just
    /// edited) cannot make the warning name the state itself.
    #[test]
    fn test_vp_owner_lookup_excludes_self() {
        let mut ctx = TestCtx::new();
        seed_state(&mut ctx, 1, &[7, 9]);
        let diags = vp_diags_with(
            &ctx,
            "state = { id = 1 provinces = { 7 } history = { victory_points = { 9 10 } } }",
        );
        let hits = vp_warnings(&diags);
        assert_eq!(
            hits.len(),
            1,
            "province 9 is foreign to the buffer: {:?}",
            diags
        );
        assert!(
            !hits[0].message.contains("belongs to"),
            "a stale self entry must not be named: {}",
            hits[0].message
        );
    }

    /// Control: every VP province belongs to the state.
    #[test]
    fn test_vp_inside_state_is_silent() {
        let diags = vp_diags(
            "state = { id = 1 provinces = { 7 8 } history = { \
             victory_points = { 7 10 } victory_points = { 8 5 } } }",
        );
        assert!(vp_warnings(&diags).is_empty(), "unexpected: {:?}", diags);
    }

    /// Control: the second number of each pair is the VP value, never a
    /// province id, so `{ 7 42 }` is clean even though 42 is not a member.
    #[test]
    fn test_vp_value_is_not_treated_as_province() {
        let diags = vp_diags(
            "state = { id = 1 provinces = { 7 } history = { victory_points = { 7 42 } } }",
        );
        assert!(vp_warnings(&diags).is_empty(), "unexpected: {:?}", diags);
    }
}
