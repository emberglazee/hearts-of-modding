//! Shared diagnostic-code strings for the non-HOM styling / localization
//! diagnostics: one definition per code, consumed by both the emitters
//! (`validation_engine`, backend styling checks, `rules::gfx_textures`) and the
//! fix providers (`lsp::code_action_handler`). Prevents emitters and
//! code-action matchers from drifting on a string literal.

pub(crate) mod styling {
    pub(crate) const PATH_SEPARATOR: &str = "styling_path_separator";
    pub(crate) const EOF_NEWLINE: &str = "styling_eof_newline";
    pub(crate) const TRAILING: &str = "styling_trailing";
    pub(crate) const INDENT: &str = "styling_indent";
    pub(crate) const ASSIGNMENT_SPACE: &str = "styling_assignment_space";
    pub(crate) const BRACE_SPACE: &str = "styling_brace_space";
    pub(crate) const BRACE_NEWLINE: &str = "styling_brace_newline";
}

/// Duplicate localization key diagnostic code.
pub(crate) const DUPLICATE_LOC_KEY: &str = "duplicate_loc_key";
