//! Static schema for the intelligence-operations family:
//! `common/operations/*.txt`, `common/operation_phases/*.txt` and
//! `common/operation_tokens/*.txt`.
//!
//! The engine ships no machine-readable operation schema; the key set below is
//! the union of `common/operations/_documentation.md`, the community schema in
//! `references/cwtools-hoi4-config/Config/common/operations.cwt`, and every
//! top-level key used by the 39 vanilla operations. Validation, semantic
//! keywords and completion read this one table, so they cannot drift.

/// Expected value shape for an operation-definition key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OperationFieldKind {
    /// Numeric scalar (`days = 35`, `priority = 10`, ...).
    Int,
    /// Numeric scalar accepting fractions (`risk_chance = 0.1`).
    Float,
    /// `yes` / `no` boolean.
    Bool,
    /// Scalar restricted to the given identifiers (case-insensitive).
    Enum(&'static [&'static str]),
    /// Sprite name. Value checks belong to `SpriteRule` (which covers `icon`).
    Sprite,
    /// Localisation key. Value checks belong to `LocalizationRule`.
    Loc,
    /// Opaque block: trigger/effect/modifier/weight/equipment/targets body.
    Block,
    /// `phases = { <phase id> = { base = N modifier = { ... } } }` block.
    PhasesBlock,
    /// Block of bare operation-token names (`awarded_tokens`, `required_tokens`).
    TokenList,
}

/// Target-selector values accepted by `target_type`.
pub(crate) const TARGET_TYPES: &[&str] = &["province", "strategic_region"];

/// Every documented and measured top-level operation key.
///
/// `(key, value kind, description)`. `_documentation.md`,
/// `operations.cwt` and vanilla `common/operations/*.txt` were merged; keys
/// present in only one of the three (e.g. `danger_level` absent from vanilla,
/// `selection_target_state` absent from `_documentation.md`) are all listed.
pub(crate) const OPERATION_KEYS: &[(&str, OperationFieldKind, &str)] = &[
    (
        "icon",
        OperationFieldKind::Sprite,
        "Operation icon sprite shown in the intelligence agency window.",
    ),
    (
        "map_icon",
        OperationFieldKind::Sprite,
        "Map icon sprite shown when the operation targets a province or strategic region.",
    ),
    (
        "name",
        OperationFieldKind::Loc,
        "Localisation key for the operation's display name.",
    ),
    (
        "desc",
        OperationFieldKind::Loc,
        "Localisation key for the operation's description.",
    ),
    (
        "priority",
        OperationFieldKind::Int,
        "Sort priority in the operation list; higher numbers appear earlier.",
    ),
    (
        "days",
        OperationFieldKind::Int,
        "Duration of the operation in days.",
    ),
    (
        "danger_level",
        OperationFieldKind::Int,
        "Danger level the target country perceives once the operation is initiated (default 0).",
    ),
    (
        "operatives",
        OperationFieldKind::Int,
        "Number of operatives that must be assigned to start the operation.",
    ),
    (
        "is_captured_cipher",
        OperationFieldKind::Bool,
        "Marks an operation that captures a cipher.",
    ),
    (
        "network_strength",
        OperationFieldKind::Int,
        "Minimum intel network strength required in the target country (0-100).",
    ),
    (
        "prevent_captured_operative_to_die",
        OperationFieldKind::Bool,
        "Prevents a captured operative from dying when the operation completes.",
    ),
    (
        "is_staged_coup",
        OperationFieldKind::Bool,
        "Marks a staged coup operation.",
    ),
    (
        "time_multiplier",
        OperationFieldKind::Float,
        "Multiplier for the operation duration.",
    ),
    (
        "cost_multiplier",
        OperationFieldKind::Float,
        "Multiplier for the operation cost.",
    ),
    (
        "experience",
        OperationFieldKind::Float,
        "Experience awarded to operatives by the operation.",
    ),
    (
        "scale_cost_independent_of_target",
        OperationFieldKind::Bool,
        "Use a fixed cost scale instead of scaling with the target.",
    ),
    (
        "phases",
        OperationFieldKind::PhasesBlock,
        "One stage of the operation: each child names a phase from common/operation_phases and gives its `base` chance and trigger `modifier` blocks. May be repeated.",
    ),
    (
        "ai_will_do",
        OperationFieldKind::Block,
        "AI weight block deciding whether the AI plans this operation.",
    ),
    (
        "allowed",
        OperationFieldKind::Block,
        "Trigger deciding whether the operation is shown to the player (ROOT scope).",
    ),
    (
        "available",
        OperationFieldKind::Block,
        "Trigger deciding whether the operation can be launched (ROOT and FROM scope).",
    ),
    (
        "visible",
        OperationFieldKind::Block,
        "Trigger deciding whether the operation is visible (ROOT and FROM scope).",
    ),
    (
        "risk_chance",
        OperationFieldKind::Float,
        "Base chance of failure (0-1).",
    ),
    (
        "risk_modifiers",
        OperationFieldKind::Block,
        "Trait or modifier names that modify the risk chance.",
    ),
    (
        "awarded_tokens",
        OperationFieldKind::TokenList,
        "Operation tokens this operation can award on success (display only).",
    ),
    (
        "cost_modifiers",
        OperationFieldKind::Block,
        "Trait or modifier names that modify the operation cost.",
    ),
    (
        "operation_target",
        OperationFieldKind::Block,
        "Block with a `targets` list of countries the operation may target; omitted means all countries.",
    ),
    (
        "selection_target",
        OperationFieldKind::Block,
        "Block with a `targets` list of countries whose provinces or strategic regions can be selected.",
    ),
    (
        "selection_target_state",
        OperationFieldKind::Block,
        "State-scope trigger selecting which target states can be picked.",
    ),
    (
        "target_type",
        OperationFieldKind::Enum(TARGET_TYPES),
        "What the selection target picks: `province` or `strategic_region` (default `province`).",
    ),
    (
        "equipment",
        OperationFieldKind::Block,
        "Base equipment cost; keys are equipment types or `civilian_factories`.",
    ),
    (
        "required_tokens",
        OperationFieldKind::TokenList,
        "Operation tokens required against the target country to launch the operation.",
    ),
    (
        "target_weight",
        OperationFieldKind::Block,
        "AI target-weight block.",
    ),
    (
        "requirements",
        OperationFieldKind::Block,
        "Trigger for requirements other than equipment; checked while the operation runs.",
    ),
    (
        "return_on_complete",
        OperationFieldKind::Bool,
        "Refund the equipment cost when the operation completes.",
    ),
    (
        "on_start",
        OperationFieldKind::Block,
        "Effect executed when the operation starts (SCOPE_OPERATION).",
    ),
    (
        "outcome_potential",
        OperationFieldKind::Block,
        "Display-only effect that generates the potential-reward tooltip (SCOPE_OPERATION).",
    ),
    (
        "outcome_extra_chance",
        OperationFieldKind::Float,
        "Chance for the `outcome_extra_execute` outcome (0-1).",
    ),
    (
        "outcome_modifiers",
        OperationFieldKind::Block,
        "Trait or modifier names that modify the outcome chance.",
    ),
    (
        "outcome_execute",
        OperationFieldKind::Block,
        "Effect executed on success, once per operation (SCOPE_OPERATION).",
    ),
    (
        "outcome_extra_execute",
        OperationFieldKind::Block,
        "Alternate success effect selected by outcome_extra_chance (SCOPE_OPERATION).",
    ),
    (
        "will_lead_to_war_with",
        OperationFieldKind::Bool,
        "Warns the AI about an upcoming war with the target of the operation.",
    ),
];

/// Keys every operation must declare.
///
/// `_documentation.md` states the first three as hard requirements and every
/// one of the 39 vanilla operations carries all four; `icon`/`map_icon`/`name`/
/// `desc` are also universal in vanilla but left out to avoid flagging a
/// placeholder mod operation whose icons are not written yet.
pub(crate) const REQUIRED_OPERATION_KEYS: &[&str] =
    &["days", "operatives", "network_strength", "phases"];

/// Keys accepted inside one `<phase id> = { ... }` entry of a `phases` block.
pub(crate) const PHASE_ENTRY_KEYS: &[(&str, OperationFieldKind, &str)] = &[
    (
        "base",
        OperationFieldKind::Float,
        "Base chance weight for this phase.",
    ),
    (
        "modifier",
        OperationFieldKind::Block,
        "Modifier block with factor/add and triggers adjusting the phase chance.",
    ),
];

/// Bounds for numeric operation keys whose documented range is narrower than
/// all numbers. Keys not listed here are checked for numericity only.
pub(crate) fn numeric_bounds(key: &str) -> Option<(f64, f64)> {
    if key.eq_ignore_ascii_case("network_strength") {
        Some((0.0, 100.0))
    } else if key.eq_ignore_ascii_case("risk_chance")
        || key.eq_ignore_ascii_case("outcome_extra_chance")
    {
        Some((0.0, 1.0))
    } else {
        None
    }
}

/// Value kind of a top-level operation key, matched case-insensitively.
pub(crate) fn operation_key(key: &str) -> Option<OperationFieldKind> {
    OPERATION_KEYS
        .iter()
        .find(|(k, _, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, kind, _)| *kind)
}

/// Value kind of a phase-entry key, matched case-insensitively.
pub(crate) fn phase_entry_key(key: &str) -> Option<OperationFieldKind> {
    PHASE_ENTRY_KEYS
        .iter()
        .find(|(k, _, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, kind, _)| *kind)
}

/// True when a document URI points under `common/operations/`, accepting
/// either slash style and any letter case.
pub(crate) fn is_operations_uri(uri: &str) -> bool {
    uri.replace('\\', "/")
        .to_ascii_lowercase()
        .contains("/common/operations/")
}
