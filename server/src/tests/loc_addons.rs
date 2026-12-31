#[cfg(test)]
mod loc_addons_tests {
    use crate::data::interner::InternedStr;
    use crate::data::layered_value::LayeredValue;
    use crate::parser::ast::Range;
    use crate::parser::loc_parser::{self, LocDiagnostic, LocEntry};
    use dashmap::DashMap;
    use std::collections::HashSet;

    fn entry(value: &str) -> LocEntry {
        LocEntry {
            key: InternedStr::from("test"),
            value: value.to_string(),
            range: Range {
                start_line: 0,
                start_col: 0,
                end_line: 0,
                end_col: value.len() as u32,
            },
            path: InternedStr::from("test.yml"),
            value_start_col: 10,
            version: None,
            version_range: None,
        }
    }

    fn codes(diags: &[LocDiagnostic]) -> Vec<String> {
        diags.iter().filter_map(|d| d.code.clone()).collect()
    }

    fn validate_string(value: &str) -> Vec<LocDiagnostic> {
        let targets: DashMap<InternedStr, Vec<crate::scanner::variable_scanner::EventTarget>> =
            DashMap::new();
        let scripted_locs: DashMap<
            InternedStr,
            LayeredValue<crate::scanner::scripted_loc_scanner::ScriptedLoc>,
        > = DashMap::new();
        let color_codes: HashSet<String> = HashSet::new();
        let country_tags: HashSet<String> = HashSet::new();
        let characters: DashMap<
            InternedStr,
            LayeredValue<crate::scanner::character_scanner::Character>,
        > = DashMap::new();
        loc_parser::validate_loc_string(
            &entry(value),
            &targets,
            &scripted_locs,
            &color_codes,
            &country_tags,
            &characters,
        )
    }

    #[test]
    fn unbalanced_dollar_is_flagged() {
        let diags = validate_string("You receive $AMOUNT weapons.");
        assert!(codes(&diags).iter().any(|c| c == "unbalanced_placeholder"));
        let ok = validate_string("You receive $AMOUNT$ weapons.");
        assert!(!codes(&ok).iter().any(|c| c == "unbalanced_placeholder"));
    }

    #[test]
    fn placeholder_value_is_flagged() {
        assert!(
            codes(&validate_string("TODO"))
                .iter()
                .any(|c| c == "placeholder_loc_value")
        );
        assert!(
            !codes(&validate_string("To do list"))
                .iter()
                .any(|c| c == "placeholder_loc_value")
        );
    }

    #[test]
    fn spelling_hint_fires_once_per_word() {
        let diags = loc_parser::validate_loc_spelling(&entry("You recieve and recieve it."));
        assert_eq!(
            codes(&diags)
                .iter()
                .filter(|c| *c == "loc_spelling")
                .count(),
            1
        );
        assert!(diags[0].message.contains("receive"));
        assert!(loc_parser::validate_loc_spelling(&entry("You receive it.")).is_empty());
        // All-caps acronyms are skipped; place-name words like `nad` were
        // removed from the table after vanilla showed them in `Ústí nad Labem`.
        assert!(loc_parser::validate_loc_spelling(&entry("ADN and NEN")).is_empty());
        assert!(loc_parser::validate_loc_spelling(&entry("Ústí nad Labem")).is_empty());
    }

    #[test]
    fn language_folder_and_filename_must_agree() {
        let bad = loc_parser::validate_loc_file_name("/mod/localisation/english/old_l_french.yml");
        assert_eq!(codes(&bad), vec!["language_folder_mismatch"]);
        assert!(
            loc_parser::validate_loc_file_name("/mod/localisation/english/keys_l_english.yml")
                .is_empty()
        );
        assert!(
            loc_parser::validate_loc_file_name("/mod/localisation/english/readme.txt").is_empty()
        );
        assert!(loc_parser::validate_loc_file_name("/mod/common/ideas/foo.yml").is_empty());
    }
}
