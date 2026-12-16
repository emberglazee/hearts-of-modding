use crate::rules::ideologies::{IdeologyRule, IdeologyVisitor};
use crate::scope::scope::Scope;
use tower_lsp_server::ls_types::{Diagnostic, NumberOrString};

const IDEOLOGY_SEED: &str = r#"ideologies = {
	democratic = {
		types = {
			liberalism = {
			}
			conservatism = {
			}
		}
	}
	communism = {
		types = {
			marxism = {
			}
			stalinism = {
			}
		}
	}
	fascism = {
		types = {
			nazism = {
			}
		}
	}
	neutrality = {
		types = {
			despotism = {
			}
		}
	}
}"#;

/// Run the ruling-party visitor (plus the untouched `IdeologyRule`, to lock
/// its behaviour) over `input` with the seed ideologies above.
fn run_visitor(input: &str) -> Vec<Diagnostic> {
    let ctx = crate::test_support::TestCtx::new()
        .with_file("/mod/common/ideologies/00_test.txt", IDEOLOGY_SEED);
    ctx.walk(
        input,
        "/mod/common/national_focus/test.txt",
        Scope::Country,
        vec![Box::new(IdeologyRule)],
        vec![IdeologyVisitor::visitor()],
    )
}

fn ruling_party_diags(diags: &[Diagnostic]) -> Vec<&Diagnostic> {
    diags
        .iter()
        .filter(|d| matches!(&d.code, Some(NumberOrString::String(c)) if c == "HOM3023"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parent_group_is_silent() {
        for group in ["democratic", "communism"] {
            let diags = run_visitor(&format!("set_politics = {{ ruling_party = {} }}", group));
            assert!(
                ruling_party_diags(&diags).is_empty(),
                "Expected zero HOM3023 for parent group '{}', got {:#?}",
                group,
                diags,
            );
        }
    }

    #[test]
    fn sub_ideology_is_flagged_with_parent() {
        let diags = run_visitor("set_politics = { ruling_party = stalinism }");
        let hits = ruling_party_diags(&diags);
        assert_eq!(
            hits.len(),
            1,
            "Expected one HOM3023 for sub-ideology, got {:#?}",
            diags,
        );
        assert!(
            hits[0].message.contains("sub-ideology") && hits[0].message.contains("communism"),
            "Message should name the sub-ideology and its parent group, got: {}",
            hits[0].message,
        );
        assert_eq!(
            hits[0].data,
            Some(serde_json::Value::String("communism".to_string())),
            "Sub-ideology diag must carry the parent group in `data` for the quick-fix, got: {:?}",
            hits[0].data,
        );
    }

    #[test]
    fn unknown_token_is_flagged() {
        let diags = run_visitor("set_politics = { ruling_party = blorgism }");
        let hits = ruling_party_diags(&diags);
        assert_eq!(
            hits.len(),
            1,
            "Expected one HOM3023 for unknown token, got {:#?}",
            diags,
        );
        assert!(
            hits[0].message.contains("Unknown ideology group"),
            "Unexpected message: {}",
            hits[0].message,
        );
        assert!(
            hits[0].data.is_none(),
            "Unknown-token diag must carry no `data` (no quick-fix target), got: {:?}",
            hits[0].data,
        );
    }

    #[test]
    fn dynamic_refs_are_silent() {
        for val in ["ROOT", "FROM", "var:my_ideology", "GER"] {
            let diags = run_visitor(&format!("set_politics = {{ ruling_party = {} }}", val));
            assert!(
                ruling_party_diags(&diags).is_empty(),
                "Expected zero HOM3023 for dynamic ref '{}', got {:#?}",
                val,
                diags,
            );
        }
    }

    #[test]
    fn ruling_party_outside_set_politics_is_ignored() {
        // start_civil_war's ruling_party is the revolt leader tag, not an ideology.
        let diags = run_visitor("start_civil_war = { ideology = communism ruling_party = SIA }");
        assert!(
            ruling_party_diags(&diags).is_empty(),
            "Expected zero HOM3023 outside set_politics, got {:#?}",
            diags,
        );
    }

    #[test]
    fn matching_is_case_insensitive() {
        let diags = run_visitor("set_politics = { ruling_party = Democratic }");
        assert!(
            ruling_party_diags(&diags).is_empty(),
            "Parent group with different casing should pass, got {:#?}",
            diags,
        );
        let diags = run_visitor("set_politics = { ruling_party = Stalinism }");
        assert_eq!(
            ruling_party_diags(&diags).len(),
            1,
            "Sub-ideology with different casing should still flag, got {:#?}",
            diags,
        );
    }

    #[test]
    fn plain_ideology_key_still_accepts_subs() {
        // Locks IdeologyRule behaviour: sub-ideologies remain valid for
        // ideology/has_ideology keys — only the group-only slots are strict.
        let diags = run_visitor("ideology = stalinism");
        let unknown: Vec<_> = diags
            .iter()
            .filter(|d| matches!(&d.code, Some(NumberOrString::String(c)) if c == "HOM002d"))
            .collect();
        assert!(
            unknown.is_empty(),
            "ideology = <sub> must stay silent, got {:#?}",
            diags,
        );
    }

    #[test]
    fn set_popularities_keys_are_group_only() {
        let diags = run_visitor("set_popularities = { democratic = 50 neutrality = 50 }");
        assert!(
            ruling_party_diags(&diags).is_empty(),
            "Group keys must pass, got {:#?}",
            diags,
        );
        let diags = run_visitor("set_popularities = { stalinism = 50 }");
        let hits = ruling_party_diags(&diags);
        assert_eq!(hits.len(), 1, "Sub key must flag, got {:#?}", diags);
        assert!(
            hits[0].message.contains("set_popularities"),
            "Unexpected message: {}",
            hits[0].message,
        );
    }

    #[test]
    fn add_popularity_ideology_is_group_only() {
        let diags = run_visitor("add_popularity = { ideology = fascism popularity = 0.1 }");
        assert!(
            ruling_party_diags(&diags).is_empty(),
            "Group must pass, got {:#?}",
            diags,
        );
        let diags = run_visitor("add_popularity = { ideology = ROOT popularity = 0.1 }");
        assert!(
            ruling_party_diags(&diags).is_empty(),
            "Dynamic ref must pass, got {:#?}",
            diags,
        );
        let diags = run_visitor("add_popularity = { ideology = liberalism popularity = 0.1 }");
        assert_eq!(
            ruling_party_diags(&diags).len(),
            1,
            "Sub-ideology must flag, got {:#?}",
            diags,
        );
    }

    #[test]
    fn government_triggers_are_group_only() {
        for trig in ["has_government", "has_ideology_group"] {
            let diags = run_visitor(&format!("{} = democratic", trig));
            assert!(
                ruling_party_diags(&diags).is_empty(),
                "{} with group must pass, got {:#?}",
                trig,
                diags,
            );
            let diags = run_visitor(&format!("{} = GER", trig));
            assert!(
                ruling_party_diags(&diags).is_empty(),
                "{} with tag must pass, got {:#?}",
                trig,
                diags,
            );
            let diags = run_visitor(&format!("{} = marxism", trig));
            assert_eq!(
                ruling_party_diags(&diags).len(),
                1,
                "{} with sub-ideology must flag, got {:#?}",
                trig,
                diags,
            );
        }
    }

    #[test]
    fn civil_war_ideology_still_accepts_subs() {
        // start_civil_war.ideology takes sub-ideologies in vanilla — out of scope.
        let diags = run_visitor("start_civil_war = { ideology = stalinism }");
        assert!(
            ruling_party_diags(&diags).is_empty(),
            "start_civil_war subs must stay silent, got {:#?}",
            diags,
        );
    }
}

const IDEOLOGY_DEFINITION_FIXTURE: &str = r#"ideologies = {
    villagism = {
        types = {
            conservatism = { color = { 0 0 205 } }
            elitist_villagism = {
                can_be_randomly_selected = no
                color = { 25 25 112 }
            }
        }
        color = { 0 0 255 }
        rules = {
            can_create_collaboration_government = yes
            can_declare_war_on_same_ideology = yes
            can_force_government = yes
            can_send_volunteers = yes
            can_puppet = yes
            can_lower_tension = yes
            can_only_justify_war_on_threat_country = no
            can_guarantee_other_ideologies = yes
        }
        modifiers = {
            generate_wargoal_tension = 0.80
            hidden_modifier = { join_faction_tension = -0.1 }
        }
        faction_modifiers = {
            faction_trade_opinion_factor = 0.50
        }
        ai_democratic = yes
        war_impact_on_world_tension = 0.25
    }
}"#;

#[cfg(test)]
mod definition_tests {
    use super::*;
    use crate::rules::ideologies::IdeologyDefinitionVisitor;
    use crate::rules::v2_scope::V2ScopeRule;
    use crate::test_support::TestCtx;
    use crate::validation::advanced_validation::{
        INVALID_IDEOLOGY_VALUE, UNKNOWN_IDEOLOGY_MODIFIER, UNKNOWN_IDEOLOGY_RULE,
        UNKNOWN_SUB_IDEOLOGY_KEY,
    };

    const IDEOLOGY_URI: &str = "/mod/common/ideologies/00_test.txt";

    fn run_definition_visitor(input: &str) -> Vec<Diagnostic> {
        TestCtx::new().walk(
            input,
            IDEOLOGY_URI,
            Scope::Global,
            vec![],
            vec![IdeologyDefinitionVisitor::visitor(IDEOLOGY_URI)],
        )
    }

    fn code_count(diags: &[Diagnostic], code: &str) -> usize {
        diags
            .iter()
            .filter(|d| matches!(&d.code, Some(NumberOrString::String(c)) if c == code))
            .count()
    }

    #[test]
    fn scanner_captures_rules_modifiers_and_sub_ideology_details() {
        let (script, _) = crate::parser::parser::parse_script(IDEOLOGY_DEFINITION_FIXTURE);
        let mut map = std::collections::HashMap::new();
        crate::scanner::ideology_scanner::find_ideologies_in_entries(
            &script.entries,
            &script.source,
            IDEOLOGY_URI,
            &mut map,
        );
        let ideology = map.get("villagism").expect("villagism parsed");
        assert_eq!(
            ideology.sub_ideologies,
            vec!["conservatism", "elitist_villagism"]
        );
        let details = ideology
            .sub_ideology_details
            .get("elitist_villagism")
            .expect("sub-ideology details");
        assert_eq!(details.color, Some([25, 25, 112]));
        assert_eq!(details.can_be_randomly_selected, Some(false));
        assert_eq!(ideology.rules.len(), 8);
        let puppet = ideology
            .rules
            .iter()
            .find(|r| r.name == "can_puppet")
            .expect("can_puppet rule");
        assert_eq!(puppet.value.as_deref(), Some("yes"));
        let hidden = ideology
            .modifiers
            .iter()
            .find(|m| m.name == "hidden_modifier")
            .expect("hidden_modifier");
        assert_eq!(hidden.children.len(), 1);
        assert_eq!(hidden.children[0].name, "join_faction_tension");
        assert_eq!(hidden.children[0].value.as_deref(), Some("-0.1"));
        assert_eq!(ideology.faction_modifiers.len(), 1);
        assert_eq!(
            ideology.faction_modifiers[0].name,
            "faction_trade_opinion_factor"
        );
        assert!(
            ideology
                .fields
                .iter()
                .any(|f| f.name == "ai_democratic" && f.value.as_deref() == Some("yes"))
        );
        assert!(
            ideology
                .fields
                .iter()
                .any(|f| f.name == "color" && f.value.is_none())
        );
    }

    #[test]
    fn definition_fixture_is_clean() {
        let diags = run_definition_visitor(IDEOLOGY_DEFINITION_FIXTURE);
        assert!(diags.is_empty(), "fixture should be clean, got {diags:#?}");
    }

    #[test]
    fn unknown_rule_is_flagged() {
        let diags = run_definition_visitor(
            "ideologies = { x = { rules = { can_force_goverment = yes } } }",
        );
        assert_eq!(code_count(&diags, UNKNOWN_IDEOLOGY_RULE), 1, "{diags:#?}");
        assert!(diags[0].message.contains("can_force_goverment"));
    }

    #[test]
    fn unknown_modifier_is_flagged_including_nested_blocks() {
        let diags = run_definition_visitor(
            "ideologies = { x = { modifiers = { stability_factr = 0.1 hidden_modifier = { not_a_modifier = 1 } } } }",
        );
        assert_eq!(
            code_count(&diags, UNKNOWN_IDEOLOGY_MODIFIER),
            2,
            "{diags:#?}"
        );
    }

    #[test]
    fn unknown_sub_ideology_key_is_flagged() {
        let diags = run_definition_visitor(
            "ideologies = { x = { types = { conservatism = { can_be_random = no } } } }",
        );
        assert_eq!(
            code_count(&diags, UNKNOWN_SUB_IDEOLOGY_KEY),
            1,
            "{diags:#?}"
        );
    }

    #[test]
    fn invalid_rule_and_modifier_values_are_flagged() {
        let diags = run_definition_visitor(
            "ideologies = { x = { rules = { can_force_government = maybe } modifiers = { stability_factor = high } } }",
        );
        assert_eq!(code_count(&diags, INVALID_IDEOLOGY_VALUE), 2, "{diags:#?}");
    }

    #[test]
    fn known_names_are_case_insensitive() {
        let diags = run_definition_visitor(
            "ideologies = { x = { rules = { CAN_FORCE_GOVERNMENT = yes } modifiers = { Stability_Factor = 0.1 } } }",
        );
        assert!(diags.is_empty(), "{diags:#?}");
    }

    #[test]
    fn other_files_are_ignored() {
        let diags = TestCtx::new().walk(
            "ideologies = { x = { rules = { not_a_rule = yes } } }",
            "/mod/common/ideas/zz_test.txt",
            Scope::Global,
            vec![],
            vec![IdeologyDefinitionVisitor::visitor(
                "/mod/common/ideas/zz_test.txt",
            )],
        );
        assert!(diags.is_empty(), "{diags:#?}");
    }

    #[test]
    fn ideology_uri_gate_normalizes_case_and_backslashes() {
        assert!(crate::data::ideology_schema::is_ideology_uri(
            "/mod/Common/Ideologies/00_test.txt"
        ));
        assert!(crate::data::ideology_schema::is_ideology_uri(
            r"C:\mod\common\ideologies\00_test.txt"
        ));
        assert!(!crate::data::ideology_schema::is_ideology_uri(
            "/mod/common/ideas/00_test.txt"
        ));

        let uri = "/mod/Common/Ideologies/00_test.txt";
        let diags = TestCtx::new().walk(
            "ideologies = { x = { rules = { not_a_rule = yes } } }",
            uri,
            Scope::Global,
            vec![],
            vec![IdeologyDefinitionVisitor::visitor(uri)],
        );
        assert_eq!(code_count(&diags, UNKNOWN_IDEOLOGY_RULE), 1, "{diags:#?}");
    }

    #[test]
    fn non_ideology_rules_block_keeps_scope_validation() {
        let ctx = TestCtx::new().with_scope_validation(true);
        let input = "some_block = { rules = { can_guarantee_other_ideologies = yes } }";
        let diags = ctx.walk(
            input,
            "/mod/common/ideas/zz_test.txt",
            Scope::Global,
            vec![Box::new(V2ScopeRule)],
            vec![],
        );
        assert!(
            diags
                .iter()
                .any(|d| d.code == Some(NumberOrString::String("HOM004".to_string()))),
            "non-ideology rules block should keep scope validation: {diags:#?}"
        );
    }

    #[test]
    fn rules_block_is_a_modifier_bag_for_scope_checks() {
        let ctx = TestCtx::new().with_scope_validation(true);
        let in_rules =
            "ideologies = { democratic = { rules = { can_guarantee_other_ideologies = yes } } }";
        let diags = ctx.walk(
            in_rules,
            IDEOLOGY_URI,
            Scope::Global,
            vec![Box::new(V2ScopeRule)],
            vec![],
        );
        assert!(
            diags.is_empty(),
            "rules block should be a modifier bag: {diags:#?}"
        );

        // Transparency control: the same key outside `rules` still flags.
        let ctx = TestCtx::new().with_scope_validation(true);
        let outside = "ideologies = { democratic = { can_guarantee_other_ideologies = yes } }";
        let diags = ctx.walk(
            outside,
            IDEOLOGY_URI,
            Scope::Global,
            vec![Box::new(V2ScopeRule)],
            vec![],
        );
        assert!(
            diags
                .iter()
                .any(|d| d.code == Some(NumberOrString::String("HOM004".to_string()))),
            "control should still flag HOM004: {diags:#?}"
        );
    }

    #[test]
    fn static_keywords_cover_ideology_vocabulary() {
        let keywords = crate::backend::build_static_semantic_keywords();
        for key in [
            "can_puppet",
            "can_send_volunteers",
            "can_lower_tension",
            "can_only_justify_war_on_threat_country",
            "can_be_randomly_selected",
            "hidden_modifier",
            "ai_democratic",
            "ai_communist",
            "ai_fascist",
            "ai_neutral",
            "ai_ideology_wanted_units_factor",
            "ai_give_core_state_control_threshold",
        ] {
            assert!(keywords.contains(key), "missing static keyword {key}");
        }
    }

    #[test]
    fn ideology_definition_schema_documents_group_fields() {
        let def = crate::data::hoi4_data::lookup_definition("ideology").expect("ideology schema");
        for key in [
            "types",
            "rules",
            "modifiers",
            "faction_modifiers",
            "color",
            "ai_democratic",
        ] {
            assert!(def.parameters.contains_key(key), "schema missing {key}");
        }
    }
}
