use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

macro_rules! config_field {
    ($name:ident, $ty:ty) => {
        paste::paste! {
            pub fn $name(&self) -> std::sync::Arc<$ty> {
                self.[<$name _field>].load_full()
            }
            pub fn [<set_ $name>](&self, value: $ty) {
                self.[<$name _field>].store(std::sync::Arc::new(value));
            }
        }
    };
}

macro_rules! config_field_deref {
    ($name:ident, $ty:ty, $inner:ty) => {
        paste::paste! {
            pub fn $name(&self) -> $inner {
                let arc = self.[<$name _field>].load_full();
                (*arc).clone()
            }
            pub fn [<set_ $name>](&self, value: $ty) {
                self.[<$name _field>].store(std::sync::Arc::new(value));
            }
        }
    };
}

pub(crate) struct Config {
    ignored_loc_regex_field: Arc<arc_swap::ArcSwap<Vec<regex::Regex>>>,
    ignored_files_regex_field: Arc<arc_swap::ArcSwap<Vec<regex::Regex>>>,
    workspace_scan_enabled_field: AtomicBool,
    styling_enabled_field: AtomicBool,
    cosmetic_loc_indent_field: AtomicBool,
    scope_validation_enabled_field: AtomicBool,
    inlay_hint_idea_picture_prefix_field: AtomicBool,
    inlay_hint_localization_previews_field: AtomicBool,
    inlay_hint_missing_localization_field: AtomicBool,
    inlay_hint_constant_values_field: AtomicBool,
    inlay_hint_translation_reference_field: AtomicBool,
    script_formatting_enabled_field: AtomicBool,
    error_log_enabled_field: AtomicBool,
    log_level_field: AtomicU8,
    game_path_field: Arc<arc_swap::ArcSwap<Option<String>>>,
    dependency_mod_paths_field: Arc<arc_swap::ArcSwap<Vec<String>>>,
    mod_registry_path_field: Arc<arc_swap::ArcSwap<Option<String>>>,
}

impl Config {
    pub fn new() -> Self {
        Config {
            ignored_loc_regex_field: Arc::new(arc_swap::ArcSwap::from_pointee(Vec::new())),
            ignored_files_regex_field: Arc::new(arc_swap::ArcSwap::from_pointee(Vec::new())),
            workspace_scan_enabled_field: AtomicBool::new(false),
            styling_enabled_field: AtomicBool::new(true),
            cosmetic_loc_indent_field: AtomicBool::new(false),
            scope_validation_enabled_field: AtomicBool::new(false),
            inlay_hint_idea_picture_prefix_field: AtomicBool::new(true),
            inlay_hint_localization_previews_field: AtomicBool::new(true),
            inlay_hint_missing_localization_field: AtomicBool::new(true),
            inlay_hint_constant_values_field: AtomicBool::new(true),
            inlay_hint_translation_reference_field: AtomicBool::new(true),
            script_formatting_enabled_field: AtomicBool::new(false),
            error_log_enabled_field: AtomicBool::new(true),
            log_level_field: AtomicU8::new(2), // default: INFO
            game_path_field: Arc::new(arc_swap::ArcSwap::from_pointee(None)),
            dependency_mod_paths_field: Arc::new(arc_swap::ArcSwap::from_pointee(Vec::new())),
            mod_registry_path_field: Arc::new(arc_swap::ArcSwap::from_pointee(None)),
        }
    }

    config_field!(ignored_loc_regex, Vec<regex::Regex>);
    config_field!(ignored_files_regex, Vec<regex::Regex>);
    pub fn workspace_scan_enabled(&self) -> bool {
        self.workspace_scan_enabled_field.load(Ordering::Relaxed)
    }

    pub fn set_workspace_scan_enabled(&self, value: bool) {
        self.workspace_scan_enabled_field
            .store(value, Ordering::Relaxed);
    }

    pub fn styling_enabled(&self) -> bool {
        self.styling_enabled_field.load(Ordering::Relaxed)
    }

    pub fn set_styling_enabled(&self, value: bool) {
        self.styling_enabled_field.store(value, Ordering::Relaxed);
    }

    pub fn cosmetic_loc_indent(&self) -> bool {
        self.cosmetic_loc_indent_field.load(Ordering::Relaxed)
    }

    pub fn set_cosmetic_loc_indent(&self, value: bool) {
        self.cosmetic_loc_indent_field
            .store(value, Ordering::Relaxed);
    }

    pub fn scope_validation_enabled(&self) -> bool {
        self.scope_validation_enabled_field.load(Ordering::Relaxed)
    }

    pub fn set_scope_validation_enabled(&self, value: bool) {
        self.scope_validation_enabled_field
            .store(value, Ordering::Relaxed);
    }

    pub fn inlay_hint_idea_picture_prefix(&self) -> bool {
        self.inlay_hint_idea_picture_prefix_field
            .load(Ordering::Relaxed)
    }

    pub fn set_inlay_hint_idea_picture_prefix(&self, value: bool) {
        self.inlay_hint_idea_picture_prefix_field
            .store(value, Ordering::Relaxed);
    }

    pub fn inlay_hint_localization_previews(&self) -> bool {
        self.inlay_hint_localization_previews_field
            .load(Ordering::Relaxed)
    }

    pub fn set_inlay_hint_localization_previews(&self, value: bool) {
        self.inlay_hint_localization_previews_field
            .store(value, Ordering::Relaxed);
    }

    pub fn inlay_hint_missing_localization(&self) -> bool {
        self.inlay_hint_missing_localization_field
            .load(Ordering::Relaxed)
    }

    pub fn set_inlay_hint_missing_localization(&self, value: bool) {
        self.inlay_hint_missing_localization_field
            .store(value, Ordering::Relaxed);
    }

    pub fn inlay_hint_constant_values(&self) -> bool {
        self.inlay_hint_constant_values_field
            .load(Ordering::Relaxed)
    }

    pub fn set_inlay_hint_constant_values(&self, value: bool) {
        self.inlay_hint_constant_values_field
            .store(value, Ordering::Relaxed);
    }

    pub fn inlay_hint_translation_reference(&self) -> bool {
        self.inlay_hint_translation_reference_field
            .load(Ordering::Relaxed)
    }

    pub fn set_inlay_hint_translation_reference(&self, value: bool) {
        self.inlay_hint_translation_reference_field
            .store(value, Ordering::Relaxed);
    }

    pub fn script_formatting_enabled(&self) -> bool {
        self.script_formatting_enabled_field.load(Ordering::Relaxed)
    }

    pub fn set_script_formatting_enabled(&self, value: bool) {
        self.script_formatting_enabled_field
            .store(value, Ordering::Relaxed);
    }

    pub fn error_log_enabled(&self) -> bool {
        self.error_log_enabled_field.load(Ordering::Relaxed)
    }

    pub fn set_error_log_enabled(&self, value: bool) {
        self.error_log_enabled_field.store(value, Ordering::Relaxed);
    }

    pub fn log_level(&self) -> crate::log_level::LogLevel {
        crate::log_level::LogLevel::from_u8(self.log_level_field.load(Ordering::Relaxed))
    }

    pub fn set_log_level(&self, level: crate::log_level::LogLevel) {
        self.log_level_field.store(level.to_u8(), Ordering::Relaxed);
    }

    config_field_deref!(game_path, Option<String>, Option<String>);

    config_field_deref!(dependency_mod_paths, Vec<String>, Vec<String>);

    config_field_deref!(mod_registry_path, Option<String>, Option<String>);
}
