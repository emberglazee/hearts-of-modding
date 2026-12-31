//! Semantic-rule registry: one entry per rule family.
//!
//! `Backend::check_semantic` used to hand-build two independent vectors (an
//! [`AstVisitor`] list and a [`ValidationRule`] list). A family whose checks
//! were split between a rule and a visitor (abilities, provinces, state
//! definitions, events, decisions, ideologies) therefore appeared in both
//! lists with no shared identity, and dropping one half stayed invisible until
//! a test happened to cover that check. [`RuleSpec`] makes the family the
//! unit: one stable id plus optional rule/visitor hooks.
//!
//! Diagnostic codes and path selectors attach to the same entry in the next
//! phase; for now the registry is the single registration point and the
//! snapshot test asserts its contents.

use crate::data::scanner_data::ScannerData;
use crate::rules::ValidationRule;
use crate::rules::visitor::AstVisitor;

/// One semantic rule family.
pub(crate) struct RuleSpec {
    /// Stable family id (the rule module name), used by the registry snapshot
    /// test; Phase 2 selectors consume it in production.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) id: &'static str,
    /// Cross-entry / per-assignment hook (`ValidationRule`).
    pub(crate) rule: Option<Box<dyn ValidationRule>>,
    /// AST walk hook (`AstVisitor`).
    pub(crate) visitor: Option<Box<dyn AstVisitor>>,
}

impl RuleSpec {
    /// A family that only implements the [`ValidationRule`] hooks.
    pub(crate) fn rule(id: &'static str, rule: impl ValidationRule + 'static) -> Self {
        Self {
            id,
            rule: Some(Box::new(rule)),
            visitor: None,
        }
    }

    /// A family that only implements the [`AstVisitor`] hooks.
    pub(crate) fn visitor(id: &'static str, visitor: Box<dyn AstVisitor>) -> Self {
        Self {
            id,
            rule: None,
            visitor: Some(visitor),
        }
    }

    /// Attach a visitor hook to an existing rule family.
    pub(crate) fn with_visitor(mut self, visitor: Box<dyn AstVisitor>) -> Self {
        self.visitor = Some(visitor);
        self
    }
}

/// Build the registry for one document.
///
/// `uri` selects the URI-scoped rules: `StateDefinitionRule::map_visitor`,
/// `IdeologyDefinitionVisitor::visitor`, `StrategicRegionRule::visitor` and
/// `AiAreaRule::visitor` are built against it; `GfxTextureRule` only exists
/// for `.gfx`/`.gui` files.
pub(crate) fn semantic_registry(uri: &str, scanner_data: &ScannerData) -> Vec<RuleSpec> {
    let mut registry = vec![
        RuleSpec::rule("achievements", crate::rules::achievements::AchievementRule),
        RuleSpec::rule("abilities", crate::rules::abilities::AbilityRule)
            .with_visitor(crate::rules::abilities::AbilityRule::visitor()),
        RuleSpec::visitor("aces", crate::rules::aces::AceVisitor::visitor()),
        RuleSpec::visitor("ai_areas", crate::rules::ai_areas::AiAreaRule::visitor(uri)),
        RuleSpec::visitor(
            "buildings",
            crate::rules::buildings::BuildingRule::visitor(),
        ),
        RuleSpec::visitor(
            "characters",
            crate::rules::characters::CharacterRule::visitor(),
        ),
        RuleSpec::rule(
            "country_metadata",
            crate::rules::country_metadata::CountryMetadataRule,
        ),
        RuleSpec::rule("country_tags", crate::rules::country_tags::CountryTagRule),
        RuleSpec::rule("decisions", crate::rules::decisions::DecisionsRule)
            .with_visitor(crate::rules::decisions::DecisionsRule::visitor()),
        RuleSpec::rule("descriptor", crate::rules::descriptor::DescriptorRule),
        RuleSpec::rule("events", crate::rules::events::EventValidationRule)
            .with_visitor(crate::rules::events::EventValidationRule::visitor()),
        RuleSpec::rule("focus_cost", crate::rules::focus_cost::FocusCostRule),
        RuleSpec::rule(
            "focus_search_filters",
            crate::rules::focus_search_filters::FocusSearchFilterRule,
        ),
        RuleSpec::rule("ideas", crate::rules::ideas::IdeaRule),
        RuleSpec::rule("ideologies", crate::rules::ideologies::IdeologyRule)
            .with_visitor(crate::rules::ideologies::IdeologyVisitor::visitor()),
        RuleSpec::visitor(
            "ideology_definitions",
            crate::rules::ideologies::IdeologyDefinitionVisitor::visitor(uri),
        ),
        RuleSpec::rule(
            "leader_role_skills",
            crate::rules::leader_role_skills::LeaderRoleSkillRule,
        ),
        RuleSpec::rule("localization", crate::rules::localization::LocalizationRule),
        RuleSpec::visitor(
            "modifier_usage",
            crate::rules::modifier_usage::ModifierUsageVisitor::visitor(),
        ),
        RuleSpec::visitor(
            "oob_regiments",
            crate::rules::oob_regiments::OobRegimentVisitor::visitor(),
        ),
        RuleSpec::rule("on_actions", crate::rules::on_actions::OnActionsRule),
        RuleSpec::rule(
            "operations",
            crate::rules::operations::OperationDefinitionRule,
        ),
        RuleSpec::visitor(
            "portraits",
            crate::rules::portraits::PortraitRule::visitor(),
        ),
        RuleSpec::rule("provinces", crate::rules::provinces::ProvinceRule)
            .with_visitor(crate::rules::provinces::ProvinceRule::vp_visitor()),
        RuleSpec::rule("sounds", crate::rules::sounds::SoundRule),
        RuleSpec::rule("sprites", crate::rules::sprites::SpriteRule),
        RuleSpec::rule(
            "state_definitions",
            crate::rules::state_definitions::StateDefinitionRule,
        )
        .with_visitor(crate::rules::state_definitions::StateDefinitionRule::map_visitor(uri)),
        RuleSpec::visitor(
            "strategic_regions",
            crate::rules::strategic_regions::StrategicRegionRule::visitor(uri),
        ),
        RuleSpec::rule("terrains", crate::rules::terrains::TerrainRule),
        RuleSpec::rule("traits", crate::rules::traits::TraitRule),
        RuleSpec::rule("v2_scope", crate::rules::v2_scope::V2ScopeRule),
        RuleSpec::rule(
            "variables",
            crate::rules::variables::VariableRuleState::new(
                &scanner_data.variables,
                &scanner_data.arrays,
                &scanner_data.event_targets,
            ),
        ),
    ];
    if let Some(gfx_rule) = gfx_rule_for_uri(uri) {
        registry.push(gfx_rule);
    }
    registry
}

/// `GfxTextureRule` is a `.gfx`/`.gui`-only rule (texture paths live in those
/// files); it reads the `.gfx` file's own path for relative resolution.
fn gfx_rule_for_uri(uri: &str) -> Option<RuleSpec> {
    if !(uri.ends_with(".gfx") || uri.ends_with(".gui")) {
        return None;
    }
    let parsed = uri.parse::<tower_lsp_server::ls_types::Uri>().ok()?;
    let path = parsed.to_file_path()?;
    Some(RuleSpec::rule(
        "gfx_textures",
        crate::rules::gfx_textures::GfxTextureRule::new(&path),
    ))
}

/// Build a one-shot registry from loose rule/visitor vectors.
///
/// For callers that predate `RuleSpec`: `TestCtx::walk` and rule-module tests
/// that pass `rules: Vec<Box<dyn ValidationRule>>` and
/// `visitors: Vec<Box<dyn AstVisitor>>` separately. Both groups keep their
/// relative order; ids are `"rule"`/`"visitor"` placeholders.
#[cfg(test)]
pub(crate) fn registry_from_parts(
    rules: Vec<Box<dyn ValidationRule>>,
    visitors: Vec<Box<dyn AstVisitor>>,
) -> Vec<RuleSpec> {
    let mut registry = Vec::with_capacity(rules.len() + visitors.len());
    for rule in rules {
        registry.push(RuleSpec {
            id: "rule",
            rule: Some(rule),
            visitor: None,
        });
    }
    for visitor in visitors {
        registry.push(RuleSpec {
            id: "visitor",
            rule: None,
            visitor: Some(visitor),
        });
    }
    registry
}
