use crate::parser::ast;
use crate::rules::{ParentContext, ValidationContext, ValidationRule};
use crate::scope::scope::{Scope, ScopeStack};
use tower_lsp_server::ls_types::{Diagnostic, DiagnosticSeverity, NumberOrString};

/// Validates triggers, effects, and modifiers against V2 data.
///
/// This rule is the V2-powered replacement for hardcoded validation.
/// It implements HOM004 (scope mismatch).
///
/// HOM004: Scope mismatch — entity used outside its allowed scopes
pub(crate) struct V2ScopeRule;

impl V2ScopeRule {
    /// Check if a key is a known event target
    fn is_event_target(key: &str, ctx: &ValidationContext) -> bool {
        let lower = key.to_ascii_lowercase();
        ctx.event_targets.get(&*lower).is_some() || ctx.event_targets.get(key).is_some()
    }
}

impl ValidationRule for V2ScopeRule {
    fn check_assignment(
        &self,
        ass: &ast::Assignment,
        ctx: &ValidationContext,
        scope: &ScopeStack,
        _pushed_scope: bool,
        parent: ParentContext<'_>,
        diags: &mut Vec<Diagnostic>,
    ) {
        let key = ass.key_text(ctx.source);
        let raw_scope = scope.current();
        let current_scope = raw_scope.effective_scope();

        // Skip empty keys and structural keywords
        if key.is_empty() || key.starts_with('#') {
            return;
        }

        // Can't validate if the scope is Unknown (unresolved event target,
        // mio: reference, unknown scope keyword, etc.)
        if raw_scope == Scope::Unknown {
            return;
        }

        // Event definition blocks. `unit_leader_event = { id = ... }` in
        // events/*.txt DEFINES an event; the same identifier is also a
        // fire-an-event effect whose scope is the leader. Validating the
        // definition key against the file scope is meaningless — there is no
        // usage here. (`country_event`/`news_event` happen to be Global-flagged
        // and slip through today; unit_leader_event and operative_leader_event
        // do not.)
        // The walker checks the key after pushing the block's own scope, so a
        // depth-1 definition sits at len 2 (file marker + definition).
        if scope.len() <= 2
            && ctx.uri.contains("/events/")
            && matches!(
                key,
                "country_event"
                    | "news_event"
                    | "state_event"
                    | "unit_leader_event"
                    | "operative_leader_event"
            )
        {
            return;
        }

        // `gain_xp = { ... }` in a unit-leader trait is the trait's XP gate —
        // a division trigger block — not the Character-scope `gain_xp` effect
        // of the same name. The block itself pushes Unit (scope.rs), so the key
        // would otherwise be checked against the scope it just pushed.
        if ctx.uri.contains("/common/unit_leader/") && key == "gain_xp" {
            return;
        }

        // AI strategy/focus/plan files: `area` (strategic area name) and
        // `region`/`states` appear as data properties colliding with trigger
        // names; suppress HOM004 for these keys in those definition files.
        if (ctx.uri.contains("/common/ai_strategy/")
            || ctx.uri.contains("/common/ai_strategy_plans/")
            || ctx.uri.contains("/common/ai_focuses/"))
            && matches!(key, "area" | "states" | "region")
        {
            return;
        }

        // Depth-1 block keys in doctrine track files NAME a track: `armor = {
        // ... }` is the armoured-doctrine track and `operations = { ... }` the
        // operations track. Those identifiers collide with trigger/modifier
        // names (`armor` is a Unit trigger), but they are definitions, not
        // usages, so there is no scope to check them against.
        if scope.len() == 1 && ctx.uri.contains("/common/doctrines/") {
            return;
        }

        // Skip idea structure keys (cost, level, picture, etc.) when in Idea scope
        // — these are idea properties, not trigger/effect/modifier usages
        if current_scope == Scope::Idea && crate::rules::visitor::is_idea_structure_key(key) {
            return;
        }

        // Skip known event targets — they define scope transitions
        // dynamically and shouldn't be flagged as scope mismatches
        if Self::is_event_target(key, ctx) {
            return;
        }

        // Check V2 trigger/effect/modifier data
        let entity = crate::TRIGGERS
            .get(key)
            .or_else(|| crate::EFFECTS.get(key))
            .or_else(|| crate::MODIFIERS.get(key));

        if let Some(entity) = entity {
            // Combatant is a combined Country+Unit scope (combat tactics): accept
            // the key if it is valid in either constituent scope.
            let allows_in_current = if raw_scope == Scope::Combatant {
                entity.scopes.allows(&Scope::Country) || entity.scopes.allows(&Scope::Unit)
            } else {
                entity.scopes.allows(&current_scope)
            };
            // Skip keys with pushes_scope — these are structural scope-pushers
            // (e.g. controller, any_country, all_state) not real triggers.
            // The V2ScopeRule should only validate actual trigger/effect usage.
            if entity.pushes_scope.is_some() {
                return;
            }

            // Skip keys that are recognized by Scope::from_str as structural
            // keywords (e.g. state, unit, character, country). These keywords
            // have their own scope semantics and shouldn't be double-checked
            // as triggers — they can appear as both scope-pushers and value
            // parameters in various contexts.
            if Scope::from_str(key) != Scope::Unknown {
                return;
            }

            // Stop-gap for state-scoped triggers the scope model still resolves
            // as Country in contexts outside array loops: `on_state_control_changed`
            // and `on_nuke_drop` meta-scopes (FROM.FROM / FROM are a state),
            // `on_map_area` target_trigger, `any_state_in` / `any_state_of`
            // iterators, inline collection `operators` limits in faction goals,
            // and a few data-driven blocks. Array loops themselves now push
            // their array's element scope (`resolve_block_entry_scope`), but
            // removing this allowance before those families are modelled reports
            // valid vanilla content across the corpus.
            if key == "is_fully_controlled_by" && current_scope == Scope::Country {
                return;
            }
            if matches!(
                key,
                "is_controlled_by" | "is_owned_by" | "is_owned_and_controlled_by" | "is_core_of"
            ) && current_scope == Scope::Country
            {
                return;
            }

            // Scope mismatch check (HOM004)
            if !ctx.scope_validation_enabled {
                return;
            }
            if allows_in_current {
                return;
            }

            // Check if scope is Unknown (we can't validate)
            if current_scope == Scope::Unknown {
                return;
            }

            // Scope mismatch — entity not allowed in this scope
            let scope_names: Vec<&str> = entity.scopes.usage.iter().map(|s| s.as_str()).collect();

            // Don't emit for Global-flagged entities — they're always valid
            if entity.scopes.usage.contains(&Scope::Global) {
                return;
            }

            // ModifierBag scope (unit_modifiers etc.) skips strict scope checks.
            // The engine reads these blocks as a flat modifier bag and routes
            // entries per-key — asking "what scope is it" is a category error.
            // CharacterCondition blocks (character `allowed`/`available`/
            // `visible`) are likewise polymorphic: vanilla mixes country and
            // character triggers in them, so no single scope fits.
            if raw_scope == Scope::ModifierBag
                || raw_scope == Scope::CharacterCondition
                || raw_scope == Scope::Polymorphic
            {
                return;
            }

            // ScriptedEffect / ScriptedTrigger scopes are polymorphic —
            // the top-level definition body runs in the caller's scope.
            // Skip HOM004 at the structural level; explicit iterators
            // (every_state, every_country, etc.) still push correct scopes.
            if raw_scope == Scope::ScriptedEffect
                || raw_scope == Scope::ScriptedTrigger
                || raw_scope == Scope::ScriptedLocalisation
            {
                return;
            }

            // A key the enclosing block documents as a PARAMETER is parsed
            // positionally by the engine against that block's schema — it is
            // not a nested invocation, so its own scope contract does not
            // apply. `promote_leader = yes` inside `add_country_leader_role`
            // is the canonical collision (the same key also names a
            // Character-scope effect, "promotes general to field marshal"),
            // and `skill` inside `create_corps_commander` / `create_field_marshal`
            // / `create_navy_leader` is the same shape. Both are vanilla
            // patterns; flagging them was a false positive on ~80 lines of
            // Hearts of Minecraft alone.
            //
            // Checked here — after every other skip, immediately before
            // emitting — because it costs a parameter-table lookup and only
            // matters when a mismatch would actually be reported. Resolution
            // goes through the same anchored helper semantic tokens and hover
            // use, so HOM004 cannot drift from what the editor shows.
            if crate::data::hoi4_data::lookup_parameter_with_anchor(
                parent.key,
                parent.param_anchor,
                key,
            )
            .is_some()
            {
                return;
            }

            diags.push(Diagnostic {
                range: ctx.range(&ass.key_range),
                severity: Some(DiagnosticSeverity::WARNING),
                message: format!(
                    "'{}' is not valid in {} scope. Expected scopes: {}",
                    key,
                    current_scope.as_str(),
                    scope_names.join(", "),
                ),
                code: Some(NumberOrString::String(
                    crate::validation::advanced_validation::SCOPE_MISMATCH.to_string(),
                )),
                source: Some("Hearts of Modding".to_string()),
                ..Default::default()
            });
        }
    }
}
