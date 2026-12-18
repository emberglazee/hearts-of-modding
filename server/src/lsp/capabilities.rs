//! The server's advertised LSP capabilities.
//!
//! Kept out of `LanguageServer::initialize` so the capability list is one
//! readable table: adding an LSP feature starts here and with its handler
//! module, and a wiring smoke test can compare this list against the
//! `LanguageServer` methods without scrolling through the handshake.

use tower_lsp_server::ls_types::*;

/// Semantic-token legend advertised in `initialize`.
///
/// Order is wire-visible: `semantic_tokens.rs` encodes token types as indices
/// into this list (`SemanticTokenType::KEYWORD` = 0, custom names after the
/// standard ones), so a new entry goes at the END and must match the numeric
/// constants used when tokens are emitted.
fn semantic_token_types() -> Vec<SemanticTokenType> {
    vec![
        SemanticTokenType::KEYWORD,
        SemanticTokenType::VARIABLE,
        SemanticTokenType::STRING,
        SemanticTokenType::NUMBER,
        SemanticTokenType::OPERATOR,
        SemanticTokenType::COMMENT,
        SemanticTokenType::TYPE,
        SemanticTokenType::EVENT,
        SemanticTokenType::FUNCTION,
        SemanticTokenType::ENUM,
        SemanticTokenType::ENUM_MEMBER,
        SemanticTokenType::STRUCT,
        SemanticTokenType::CLASS,
        SemanticTokenType::PROPERTY,
        SemanticTokenType::from("escapeCharacter"),
        SemanticTokenType::from("parameter"),
        SemanticTokenType::from("boolean"),
        SemanticTokenType::from("metaScope"),
    ]
}

/// Every capability the server answers, in one place.
pub(crate) fn server_capabilities() -> ServerCapabilities {
    ServerCapabilities {
        text_document_sync: Some(TextDocumentSyncCapability::Kind(TextDocumentSyncKind::FULL)),
        hover_provider: Some(HoverProviderCapability::Simple(true)),
        definition_provider: Some(OneOf::Left(true)),
        references_provider: Some(OneOf::Left(true)),
        code_action_provider: Some(CodeActionProviderCapability::Simple(true)),
        semantic_tokens_provider: Some(SemanticTokensServerCapabilities::SemanticTokensOptions(
            SemanticTokensOptions {
                range: Some(true),
                full: Some(SemanticTokensFullOptions::Bool(true)),
                legend: SemanticTokensLegend {
                    token_types: semantic_token_types(),
                    token_modifiers: vec![],
                },
                ..Default::default()
            },
        )),
        color_provider: Some(ColorProviderCapability::Simple(true)),
        completion_provider: Some(CompletionOptions {
            resolve_provider: None,
            trigger_characters: Some(vec![
                "=".to_string(),
                "{".to_string(),
                "[".to_string(),
                ".".to_string(),
            ]),
            ..Default::default()
        }),
        document_formatting_provider: Some(OneOf::Left(true)),
        execute_command_provider: Some(ExecuteCommandOptions {
            commands: vec![
                "hoi4/getEventGraph".to_string(),
                "hoi4/getMemoryUsage".to_string(),
                "hoi4/getColorCodes".to_string(),
            ],
            ..Default::default()
        }),
        document_symbol_provider: Some(OneOf::Left(true)),
        document_highlight_provider: Some(OneOf::Left(true)),
        document_link_provider: Some(DocumentLinkOptions {
            resolve_provider: Some(false),
            work_done_progress_options: WorkDoneProgressOptions::default(),
        }),
        signature_help_provider: Some(SignatureHelpOptions {
            trigger_characters: Some(vec!["{".to_string()]),
            retrigger_characters: Some(vec!["=".to_string()]),
            work_done_progress_options: WorkDoneProgressOptions::default(),
        }),
        workspace_symbol_provider: Some(OneOf::Left(true)),
        call_hierarchy_provider: Some(CallHierarchyServerCapability::Simple(true)),
        inlay_hint_provider: Some(OneOf::Left(true)),
        folding_range_provider: Some(FoldingRangeProviderCapability::Simple(true)),
        selection_range_provider: Some(SelectionRangeProviderCapability::Simple(true)),
        rename_provider: Some(OneOf::Right(RenameOptions {
            prepare_provider: Some(true),
            work_done_progress_options: WorkDoneProgressOptions::default(),
        })),
        ..Default::default()
    }
}
