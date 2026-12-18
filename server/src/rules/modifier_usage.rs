//! Flags modifiers the HOI4 engine rejects in country modifier blocks.
//!
//! ## What the engine actually checks (Ghidra RE of hoi4 v1.20.2.1)
//!
//! * The warning string has a single xref at `0x00e5e94a` inside
//!   `FUN_00e5e7e0` (file offset `0xd5e7e0`), the country modifier
//!   recalculation entry point (`CalcMod for <country>` debug text). It takes
//!   `(CCountry* this, uint32 mask)`.
//! * The check sits in the `mask & 0x2` branch (`test esi, 2`): after
//!   `FUN_00e52280` rebuilds the country's modifier aggregate at
//!   `this + 0x5b0` (profiler scope `country.calc_modifier`), it looks up
//!   modifier id `0x236` (`supply_factor`) in that aggregate
//!   (`GetModifierValue(this + 0x5b0, 0x236)`), and logs the warning when the
//!   value is non-zero.
//! * The check is on the aggregate, not on a source. The rebuild collects idea
//!   modifiers (`MODIFIER_POLITICS_PREFIX`), decision timer modifiers
//!   (`MODIFIER_DECISION_PREFIX`), mission modifiers
//!   (`MODIFIER_MISSION_PREFIX`) and the other country-modifier contributors
//!   into the same `+0x5b0` container; the text after the colon in the log is
//!   that container's source breakdown for the modifier.
//! * It only fires when a full country-modifier recalculation runs (mask bit
//!   1; the `0xfffffff` callers) while the aggregate holds `supply_factor`.
//!   State-scope modifier pools never pass through this check, which is why
//!   weather static modifiers and state dynamic modifiers keep `supply_factor`
//!   legitimately.
//!
//! Scope is taken from the block structure rather than the scope stack: every
//! modifier container resolves to `Scope::ModifierBag`, so the stack cannot
//! tell a country modifier block from any other modifier bag.
//!
//! Deliberately NOT flagged:
//! * `common/dynamic_modifiers/` and `common/modifiers/` — a definition's
//!   target scope is decided by the `add_dynamic_modifier` call or the engine,
//!   and vanilla legitimately uses `supply_factor` in state dynamic modifiers
//!   and weather static modifiers.
//! * `common/unit_leader/` — those modifier bags resolve on the leader/unit,
//!   not the country.

use crate::parser::ast;
use crate::rules::ValidationContext;
use crate::rules::visitor::AstVisitor;
use crate::scope::scope::ScopeStack;
use tower_lsp_server::ls_types::{Diagnostic, DiagnosticSeverity, NumberOrString};

/// One modifier the engine rejects in a country modifier block, with the
/// replacement its log line names.
pub(crate) struct MisusedCountryModifier {
    pub key: &'static str,
    pub replacement: &'static str,
}

/// Engine-verified table (v1.20.2.1). The binary carries exactly one such
/// message: `Incorrect usage of `supply_factor` modifier (use
/// `supply_consumption_factor` instead)`.
pub(crate) const MISUSED_COUNTRY_MODIFIERS: &[MisusedCountryModifier] = &[MisusedCountryModifier {
    key: "supply_factor",
    replacement: "supply_consumption_factor",
}];

pub(crate) struct ModifierUsageVisitor {
    /// Lowercased keys of the block-valued assignments enclosing the current
    /// node, outermost first.
    blocks: Vec<String>,
}

impl ModifierUsageVisitor {
    pub(crate) fn visitor() -> Box<dyn AstVisitor> {
        Box::new(Self { blocks: Vec::new() })
    }
}

fn is_block_value(value: &ast::Value) -> bool {
    matches!(value, ast::Value::Block(_) | ast::Value::TaggedBlock(..))
}

/// Matches the modifier-bag naming family the scope resolver routes to
/// `Scope::ModifierBag` (`modifier`, `modifiers`, `targeted_modifier`,
/// `hidden_modifier`, `faction_modifiers`, ...).
fn is_modifier_container(key: &str) -> bool {
    key == "modifier"
        || key == "modifiers"
        || key.ends_with("_modifier")
        || key.ends_with("_modifiers")
}

/// When the enclosing block path is a country modifier context, returns a
/// phrase naming the block for the diagnostic message.
///
/// Shapes verified across the vanilla and reference-mod corpora:
/// * ideas: `ideas = { <category> = { <idea> = { modifier = { ... } } } }`
/// * decisions: `<category> = { <decision> = { modifier = { ... } } }`
/// * country leader traits: `leader_traits = { <trait> = { ... } }` with the
///   modifier keys directly in the trait body or in a nested
///   `hidden_modifier` / `targeted_modifier` container
/// * ideologies: `ideologies = { <ideology> = { modifiers = { ... } } }`
fn country_modifier_source(uri: &str, blocks: &[String]) -> Option<&'static str> {
    let path = uri.replace('\\', "/").to_ascii_lowercase();

    if path.contains("/common/ideas/") {
        if blocks.len() == 4 && blocks[0] == "ideas" && is_modifier_container(&blocks[3]) {
            return Some("an idea modifier");
        }
        return None;
    }

    if path.contains("/common/decisions/") {
        if blocks.len() == 3 && is_modifier_container(&blocks[2]) {
            return Some("a decision modifier");
        }
        return None;
    }

    if path.contains("/common/country_leader/") {
        if blocks.first().map(String::as_str) == Some("leader_traits")
            && blocks.len() >= 2
            && blocks[2..].iter().all(|key| is_modifier_container(key))
        {
            return Some("a country leader trait");
        }
        return None;
    }

    if crate::data::ideology_schema::is_ideology_uri(uri) {
        if blocks.len() >= 3
            && blocks[0] == "ideologies"
            && blocks[2..].iter().all(|key| is_modifier_container(key))
        {
            return Some("an ideology modifier");
        }
        return None;
    }

    None
}

/// Collect the key ranges of every country-modifier `supply_factor`
/// assignment the HOM3033 rule flags in `script` — the file-level quick fix
/// mirrors the visitor's block-path logic so it never rewrites a legal
/// state-scope usage.
pub(crate) fn collect_supply_factor_ranges(
    uri: &str,
    entries: &[ast::Entry],
    source: &str,
) -> Vec<ast::Range> {
    fn walk(
        uri: &str,
        entries: &[ast::Entry],
        source: &str,
        blocks: &mut Vec<String>,
        out: &mut Vec<ast::Range>,
    ) {
        for entry in entries {
            match entry {
                ast::Entry::Assignment(ass) => {
                    let key = ass.key_text(source);
                    let key_lower = key.to_ascii_lowercase();
                    if MISUSED_COUNTRY_MODIFIERS
                        .iter()
                        .any(|rule| rule.key == key_lower)
                        && country_modifier_source(uri, blocks).is_some()
                    {
                        out.push(ass.key_range.clone());
                    }
                    if is_block_value(&ass.value.value) {
                        blocks.push(key_lower);
                        if let ast::Value::Block(inner) | ast::Value::TaggedBlock(_, inner, _) =
                            &ass.value.value
                        {
                            walk(uri, inner, source, blocks, out);
                        }
                        blocks.pop();
                    }
                }
                ast::Entry::Value(val) => {
                    if let ast::Value::Block(inner) | ast::Value::TaggedBlock(_, inner, _) =
                        &val.value
                    {
                        walk(uri, inner, source, blocks, out);
                    }
                }
                ast::Entry::Comment(..) => {}
            }
        }
    }

    let mut blocks = Vec::new();
    let mut out = Vec::new();
    walk(uri, entries, source, &mut blocks, &mut out);
    out
}

impl AstVisitor for ModifierUsageVisitor {
    fn enter_assignment(
        &mut self,
        ass: &ast::Assignment,
        ctx: &ValidationContext,
        _scope: &ScopeStack,
        diags: &mut Vec<Diagnostic>,
    ) {
        let key = ass.key_text(ctx.source);
        let key_lower = key.to_ascii_lowercase();

        if let Some(rule) = MISUSED_COUNTRY_MODIFIERS
            .iter()
            .find(|rule| rule.key == key_lower)
        {
            if let Some(source) = country_modifier_source(ctx.uri, &self.blocks) {
                diags.push(Diagnostic {
                    range: ctx.range(&ass.key_range),
                    severity: Some(DiagnosticSeverity::WARNING),
                    message: format!(
                        "`{}` is a no-op in {}: use `{}` instead and invert the value.",
                        rule.key, source, rule.replacement
                    ),
                    code: Some(NumberOrString::String(
                        crate::validation::advanced_validation::INCORRECT_MODIFIER_USAGE
                            .to_string(),
                    )),
                    source: Some("Hearts of Modding".to_string()),
                    ..Default::default()
                });
            }
        }

        if is_block_value(&ass.value.value) {
            self.blocks.push(key_lower);
        }
    }

    fn exit_assignment(
        &mut self,
        ass: &ast::Assignment,
        _ctx: &ValidationContext,
        _scope: &ScopeStack,
        _diags: &mut Vec<Diagnostic>,
    ) {
        if is_block_value(&ass.value.value) {
            self.blocks.pop();
        }
    }
}
