//! `common/on_actions/*.txt` shape validation (HOM6007).
//!
//! The engine reads every file in `common/on_actions/` as an `on_actions`
//! document, and each hook body must be a wrapper block:
//!
//! ```pdx
//! on_actions = {
//!     on_daily = {
//!         effect = { … }          // or random_events = { … }
//!     }
//! }
//! ```
//!
//! A bare effect written directly under the hook is rejected — measured on
//! vanilla 1.20.2 (2026-12-14) with an `if` under `on_daily`:
//! `Error: "Unexpected token: if, near line: 7" in file: "…/probe_on_actions.txt"`.
//! The engine drops the WHOLE file, so every hook in it silently stops firing
//! while the game loads normally and the mod still lists as active.
//!
//! Corpus shape (vanilla + a total conversion, 443 hook blocks over 145 hook
//! names): 753 `effect` children and 13 `random_events` children, nothing else.
//! The rule therefore accepts exactly those two keys and reports anything else
//! as an ERROR, the same severity as the other engine-rejected constructs
//! (HOM5006/HOM5007).

use crate::parser::ast;
use crate::rules::{ValidationContext, ValidationRule};
use tower_lsp_server::ls_types::{Diagnostic, DiagnosticSeverity, NumberOrString};

pub(crate) struct OnActionsRule;

impl ValidationRule for OnActionsRule {
    fn check_block(
        &self,
        entries: &[ast::Entry],
        ctx: &ValidationContext,
        diags: &mut Vec<Diagnostic>,
    ) {
        if !is_on_actions_file(ctx.uri) {
            return;
        }

        let mut saw_wrapper = false;
        for entry in entries {
            let ast::Entry::Assignment(ass) = entry else {
                continue;
            };
            if !ass.key_text(ctx.source).eq_ignore_ascii_case("on_actions") {
                continue;
            }
            saw_wrapper = true;
            let ast::Value::Block(hooks) = &ass.value.value else {
                continue;
            };
            for hook in hooks {
                let ast::Entry::Assignment(hook_ass) = hook else {
                    continue;
                };
                let ast::Value::Block(body) = &hook_ass.value.value else {
                    continue;
                };
                for child in body {
                    let ast::Entry::Assignment(child_ass) = child else {
                        continue;
                    };
                    let key = child_ass.key_text(ctx.source);
                    if key.eq_ignore_ascii_case("effect")
                        || key.eq_ignore_ascii_case("random_events")
                    {
                        continue;
                    }
                    diags.push(Diagnostic {
                        range: ctx.range(&child_ass.key_range),
                        severity: Some(DiagnosticSeverity::ERROR),
                        message: format!(
                            "'{}' is not a valid child of an on_action hook. The engine expects \
                             `effect = {{ … }}` (or `random_events = {{ … }}`); a bare effect here \
                             logs \"Unexpected token: {}\" and drops the whole file.",
                            key, key
                        ),
                        code: Some(NumberOrString::String(
                            crate::validation::advanced_validation::ON_ACTION_HOOK_NOT_WRAPPED
                                .to_string(),
                        )),
                        source: Some("Hearts of Modding".to_string()),
                        ..Default::default()
                    });
                }
            }
        }

        // A file in this directory with no `on_actions = { }` wrapper is dropped
        // the same way: the engine logs `Unexpected token: <hook>` for the first
        // top-level key. Report once, on that key, instead of on every line.
        if !saw_wrapper {
            if let Some(ast::Entry::Assignment(ass)) = entries
                .iter()
                .find(|e| matches!(e, ast::Entry::Assignment(_)))
            {
                diags.push(Diagnostic {
                    range: ctx.range(&ass.key_range),
                    severity: Some(DiagnosticSeverity::ERROR),
                    message: "An on_actions file needs the `on_actions = { … }` wrapper. \
                              Without it the engine logs \"Unexpected token: <hook>\" and drops \
                              the whole file."
                        .to_string(),
                    code: Some(NumberOrString::String(
                        crate::validation::advanced_validation::ON_ACTION_HOOK_NOT_WRAPPED
                            .to_string(),
                    )),
                    source: Some("Hearts of Modding".to_string()),
                    ..Default::default()
                });
            }
        }
    }
}

/// True for a document under `common/on_actions/`.
///
/// The URI may be a `file://` URI or a plain path, on either separator; the
/// engine's directory rule is what matters, not the document's scheme.
fn is_on_actions_file(uri: &str) -> bool {
    uri.to_ascii_lowercase()
        .replace('\\', "/")
        .contains("/common/on_actions/")
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::parser::parser;
    use crate::utils::lsp_convert::RangeMapper;

    fn diags_for(source: &str, uri: &str) -> Vec<Diagnostic> {
        let (script, _) = parser::parse_script(source);
        let test_ctx = crate::test_support::TestCtx::new();
        let range_mapper = RangeMapper::new(&script.source);
        let ctx = test_ctx.build_context(uri, &script.source, &range_mapper);
        let mut diags = Vec::new();
        OnActionsRule.check_block(&script.entries, &ctx, &mut diags);
        diags
    }

    fn h6007(diags: &[Diagnostic]) -> usize {
        diags
            .iter()
            .filter(|d| {
                d.code
                    == Some(NumberOrString::String(
                        crate::validation::advanced_validation::ON_ACTION_HOOK_NOT_WRAPPED
                            .to_string(),
                    ))
            })
            .count()
    }

    const URI: &str = "/mod/common/on_actions/probe.txt";

    #[test]
    fn test_bare_effect_under_hook_fires() {
        // The exact shape that cost a probe run: an `if` written straight into
        // the hook instead of inside `effect = { }`.
        let src = "\
on_actions = {
\ton_daily = {
\t\tif = {
\t\t\tlimit = { has_war = yes }
\t\t\tadd_political_power = 10
\t\t}
\t}
}
";
        let diags = diags_for(src, URI);
        assert_eq!(h6007(&diags), 1, "one bare hook child: {diags:#?}");
        assert_eq!(diags[0].severity, Some(DiagnosticSeverity::ERROR));
        assert!(
            diags[0].message.contains("'if'"),
            "message names the key: {}",
            diags[0].message
        );
    }

    #[test]
    fn test_bare_effect_at_hook_level_fires() {
        let src = "\
on_actions = {
\ton_startup = {
\t\tadd_ideas = my_spirit
\t}
}
";
        assert_eq!(h6007(&diags_for(src, URI)), 1);
    }

    #[test]
    fn test_wrapped_effect_is_silent() {
        let src = "\
on_actions = {
\ton_daily = {
\t\teffect = {
\t\t\tif = {
\t\t\t\tlimit = { has_war = yes }
\t\t\t\tadd_political_power = 10
\t\t\t}
\t\t}
\t}
}
";
        assert_eq!(h6007(&diags_for(src, URI)), 0);
    }

    #[test]
    fn test_random_events_is_silent() {
        let src = "\
on_actions = {
\ton_startup = {
\t\trandom_events = {
\t\t\t50 = my_event.1
\t\t}
\t}
}
";
        assert_eq!(h6007(&diags_for(src, URI)), 0);
    }

    #[test]
    fn test_effect_wrapper_wins_over_extra_siblings() {
        // A hook carrying both legal wrappers is fine; only the bare sibling is
        // reported, so a file with one mistake gets one diagnostic.
        let src = "\
on_actions = {
\ton_daily = {
\t\teffect = { add_political_power = 1 }
\t\trandom_events = { 10 = my_event.1 }
\t}
}
";
        assert_eq!(h6007(&diags_for(src, URI)), 0);
    }

    #[test]
    fn test_missing_wrapper_fires_once() {
        let src = "\
on_daily = {
\teffect = { add_political_power = 1 }
}
";
        let diags = diags_for(src, URI);
        assert_eq!(h6007(&diags), 1, "one diagnostic for the dropped file");
    }

    #[test]
    fn test_other_files_are_never_checked() {
        // Control: the same bare effect in a non-on_actions document is not this
        // rule's business (the engine would reject it as an unknown key, but
        // that is a different construct and a different diagnostic).
        let src = "\
on_actions = {
\ton_daily = {
\t\tif = { always = yes }
\t}
}
";
        assert_eq!(h6007(&diags_for(src, "/mod/common/decisions/x.txt")), 0);
    }

    #[test]
    fn test_comment_only_file_is_silent() {
        assert_eq!(
            h6007(&diags_for("# nothing here yet\n", URI)),
            0,
            "a stub file must not be reported"
        );
    }
}
