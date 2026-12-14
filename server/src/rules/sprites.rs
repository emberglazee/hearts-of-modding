use crate::parser::ast;
use crate::rules::{ParentContext, ValidationContext, ValidationRule};
use crate::scope::scope::{Scope, ScopeStack};
use tower_lsp_server::ls_types::{Diagnostic, DiagnosticSeverity, NumberOrString};

/// Prefix the engine inserts in front of an idea `picture` value.
pub(crate) const IDEA_PICTURE_PREFIX: &str = "GFX_idea_";

/// The sprite name an idea `picture` value resolves to.
///
/// `picture = <name>` inside an idea means the sprite `GFX_idea_<name>`; a
/// value that already carries the prefix is used as-is (vanilla ships both
/// forms: 145 `picture = GFX_idea_…` against ~6.2k bare names). This is the
/// single definition of the rule: the validator, the semantic highlighter and
/// the inlay hint all call it, so a later correction lands once.
pub(crate) fn idea_picture_sprite_name(value: &str) -> String {
    if value.starts_with(IDEA_PICTURE_PREFIX) {
        value.to_string()
    } else {
        format!("{IDEA_PICTURE_PREFIX}{value}")
    }
}

/// Validates sprite/GFX references in `sprite`, `icon`, `sprite_name`,
/// and `picture` assignments.
///
/// Country idea `picture` resolution: `picture = name` resolves to
/// `GFX_idea_name` — the rule handles the default sprite lookup.
pub(crate) struct SpriteRule;

impl ValidationRule for SpriteRule {
    fn check_assignment(
        &self,
        ass: &ast::Assignment,
        ctx: &ValidationContext,
        scope: &ScopeStack,
        _pushed_scope: bool,
        _parent: ParentContext<'_>,
        diags: &mut Vec<Diagnostic>,
    ) {
        let key_lower = ass.key_text(ctx.source).to_ascii_lowercase();
        if key_lower != "sprite"
            && key_lower != "icon"
            && key_lower != "sprite_name"
            && key_lower != "picture"
        {
            return;
        }

        let Some(val) = ass.value.value.as_str(ctx.source) else {
            return;
        };

        // Dynamic sprite names (e.g. GFX_bop_FIN_[GetLeaderBopIcon]_foo) cannot
        // be resolved statically — skip them.
        if val.contains('[') || val.contains(']') {
            return;
        }

        let mut lookup_key = val.to_string();

        // Country idea "picture" field resolution
        let is_idea_picture = key_lower == "picture" && scope.current() == Scope::Idea;
        if is_idea_picture {
            lookup_key = idea_picture_sprite_name(val);
        }

        let exists = ctx.sprites.contains_key(lookup_key.as_str())
            || (is_idea_picture
                && ctx
                    .sprites
                    .iter()
                    .any(|e| e.key().starts_with(&format!("{}_", lookup_key))));

        if !exists && (lookup_key.starts_with("GFX_") || is_idea_picture) {
            diags.push(Diagnostic {
                range: ctx.range(&ass.value.range),
                severity: Some(DiagnosticSeverity::WARNING),
                message: format!(
                    "Unknown sprite/GFX: '{}' (resolved from '{}')",
                    lookup_key, val
                ),
                code: Some(NumberOrString::String(
                    crate::validation::advanced_validation::UNKNOWN_SPRITE.to_string(),
                )),
                source: Some("Hearts of Modding".to_string()),
                ..Default::default()
            });
        }
    }
}
