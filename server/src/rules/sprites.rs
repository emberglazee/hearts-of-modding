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
            // An idea picture does not resolve the way its value looks: the
            // engine prepends `GFX_idea_` and never tries the raw name (measured
            // in game on vanilla 1.20.2, 2026-12-14), so `picture = GFX_foo`
            // misses even when a sprite named `GFX_foo` exists. Say so, because
            // the plain message reads like a typo in an otherwise valid name.
            let message = if is_idea_picture && !val.starts_with(IDEA_PICTURE_PREFIX) {
                format!(
                    "Unknown sprite/GFX: '{}' (resolved from '{}'; an idea picture is loaded as GFX_idea_<value>, and the raw name is never tried)",
                    lookup_key, val
                )
            } else {
                format!(
                    "Unknown sprite/GFX: '{}' (resolved from '{}')",
                    lookup_key, val
                )
            };
            diags.push(Diagnostic {
                range: ctx.range(&ass.value.range),
                severity: Some(DiagnosticSeverity::WARNING),
                message,
                code: Some(NumberOrString::String(
                    crate::validation::advanced_validation::UNKNOWN_SPRITE.to_string(),
                )),
                source: Some("Hearts of Modding".to_string()),
                ..Default::default()
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::parser::parser;
    use crate::rules::visitor::{AstVisitor, walk_script};
    use crate::scope::scope::Scope as TestScope;
    use crate::utils::lsp_convert::RangeMapper;

    fn run(source: &str, uri: &str, initial: TestScope, sprites: &[&str]) -> Vec<Diagnostic> {
        let (script, _) = parser::parse_script(source);
        let test_ctx = crate::test_support::TestCtx::new().with_sprites(sprites);
        let range_mapper = RangeMapper::new(&script.source);
        let ctx = test_ctx.build_context(uri, &script.source, &range_mapper);

        let rules: Vec<Box<dyn ValidationRule>> = vec![Box::new(SpriteRule)];
        let visitors: Vec<Box<dyn AstVisitor>> = Vec::new();
        let mut diags = Vec::new();
        let mut registry = crate::rules::registry::registry_from_parts(rules, visitors);
        walk_script(
            &script.entries,
            &mut registry,
            &ctx,
            &mut diags,
            initial,
            false,
        );
        diags
    }

    fn sprite_diags(
        source: &str,
        uri: &str,
        initial: TestScope,
        sprites: &[&str],
    ) -> Vec<Diagnostic> {
        run(source, uri, initial, sprites)
            .into_iter()
            .filter(|d| {
                d.code
                    == Some(NumberOrString::String(
                        crate::validation::advanced_validation::UNKNOWN_SPRITE.to_string(),
                    ))
            })
            .collect()
    }

    #[test]
    fn test_idea_picture_miss_explains_the_prefix_rule() {
        // `picture = GFX_foo` looks like a full sprite name, and a sprite of
        // that name can even exist; the engine still looks for
        // `GFX_idea_GFX_foo`. The message has to carry that, or the warning
        // reads as a typo in a name that is spelled correctly.
        let src = "\
ideas = {
\tcountry = {
\t\tTAG_idea = {
\t\t\tpicture = GFX_foo
\t\t}
\t}
}
";
        let diags = sprite_diags(
            src,
            "/mod/common/ideas/a.txt",
            TestScope::Idea,
            &["GFX_foo"],
        );
        assert_eq!(diags.len(), 1, "one miss: {diags:#?}");
        assert!(
            diags[0].message.contains("GFX_idea_GFX_foo"),
            "message names the looked-up sprite: {}",
            diags[0].message
        );
        assert!(
            diags[0].message.contains("raw name is never tried"),
            "message explains the rule: {}",
            diags[0].message
        );
    }

    #[test]
    fn test_idea_picture_with_full_prefix_keeps_plain_message() {
        // A value that already carries `GFX_idea_` IS tried literally, so the
        // prefix explanation would be wrong there.
        let src = "\
ideas = {
\tcountry = {
\t\tTAG_idea = {
\t\t\tpicture = GFX_idea_missing
\t\t}
\t}
}
";
        let diags = sprite_diags(src, "/mod/common/ideas/a.txt", TestScope::Idea, &[]);
        assert_eq!(diags.len(), 1);
        assert!(
            !diags[0].message.contains("raw name is never tried"),
            "no prefix clause for an already-prefixed value: {}",
            diags[0].message
        );
    }

    #[test]
    fn test_non_idea_picture_keeps_plain_message() {
        // Decision `icon` resolves the literal sprite name; the idea-picture
        // explanation must not leak into it.
        let src = "\
my_cat = {
\tmy_decision = {
\t\ticon = GFX_missing_icon
\t}
}
";
        let diags = sprite_diags(src, "/mod/common/decisions/a.txt", TestScope::Global, &[]);
        assert_eq!(diags.len(), 1, "one miss: {diags:#?}");
        assert!(
            !diags[0].message.contains("raw name is never tried"),
            "non-idea picture keeps the plain message: {}",
            diags[0].message
        );
    }
}
