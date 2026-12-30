use crate::setting_bool;
use cfml_core::LineIndex;
use cfml_core::lexer::TokenCategory;
use cfml_core::syntax::{
    FoldKind as CoreFoldKind, OutlineKind, build_folds, build_highlights, build_injections,
    build_outline,
};
use openidea_plugin::language_features::{Document as LfDoc, Injection, Injections};
use openidea_plugin::semantic_tokens::{
    Document as SemDoc, SemanticToken, SemanticTokens, TokenKind,
};
use openidea_plugin::syntax::{
    Fold, FoldKind, Highlight, Symbol, SymbolKind, SyntaxProvider, Token,
};
use openidea_plugin::{Position, Range};

fn map_highlight(cat: TokenCategory) -> Highlight {
    match cat {
        TokenCategory::Keyword => Highlight::Keyword,
        TokenCategory::String => Highlight::String,
        TokenCategory::StringSpecial => Highlight::StringSpecial,
        TokenCategory::Number => Highlight::Number,
        TokenCategory::Atom => Highlight::Atom,
        TokenCategory::Comment => Highlight::Comment,
        TokenCategory::DocComment => Highlight::DocComment,
        TokenCategory::Function => Highlight::Function,
        TokenCategory::FunctionCall => Highlight::FunctionCall,
        TokenCategory::Builtin => Highlight::Builtin,
        TokenCategory::Type => Highlight::Type,
        TokenCategory::Variable => Highlight::Variable,
        TokenCategory::SelfVariable => Highlight::SelfVariable,
        TokenCategory::Property => Highlight::Property,
        TokenCategory::Attribute => Highlight::Attribute,
        TokenCategory::Tag => Highlight::Tag,
        TokenCategory::Macro => Highlight::Macro,
        TokenCategory::Operator => Highlight::Operator,
        TokenCategory::Punctuation => Highlight::Punctuation,
    }
}

fn map_symbol_kind(kind: OutlineKind) -> SymbolKind {
    match kind {
        OutlineKind::Class => SymbolKind::Class,
        OutlineKind::Interface => SymbolKind::Interface,
        OutlineKind::Property => SymbolKind::Property,
        OutlineKind::Method => SymbolKind::Method,
        OutlineKind::Function => SymbolKind::Function,
        OutlineKind::Variable => SymbolKind::Variable,
    }
}

impl SyntaxProvider for crate::CfmlPlugin {
    fn highlights(&mut self, language: &str, text: &str) -> Vec<Token> {
        let (lex_res, _) = self.scan("<syntax>", language, 0, text);
        build_highlights(lex_res)
            .into_iter()
            .map(|h| Token {
                range: h.range,
                kind: map_highlight(h.category),
            })
            .collect()
    }

    fn outline(&mut self, language: &str, text: &str) -> Vec<Symbol> {
        let show_implicit = setting_bool("showImplicitFunctions", true);
        let (_, parsed) = self.scan("<syntax>", language, 0, text);
        build_outline("Component", parsed, show_implicit)
            .into_iter()
            .map(|s| Symbol {
                name: s.name,
                detail: s.detail,
                kind: map_symbol_kind(s.kind),
                range: s.range,
                name_range: s.name_range,
                parent: s.parent,
            })
            .collect()
    }

    fn folding(&mut self, language: &str, text: &str) -> Vec<Fold> {
        let (lex_res, _) = self.scan("<syntax>", language, 0, text);
        build_folds(text, lex_res)
            .into_iter()
            .map(|f| Fold {
                start_line: f.start_line,
                end_line: f.end_line,
                kind: match f.kind {
                    CoreFoldKind::Region => FoldKind::Region,
                    CoreFoldKind::Comment => FoldKind::Comment,
                },
            })
            .collect()
    }
}

impl Injections for crate::CfmlPlugin {
    fn injections(&mut self, doc: &LfDoc) -> Vec<Injection> {
        let lines = LineIndex::new(&doc.text);
        let (lex_res, _) = self.scan(&doc.path, &doc.language, doc.version, &doc.text);
        // SQL is left out on purpose: since openidea 0.1.64 the host draws an injected
        // region with its own grammar at the *highest* decoration precedence, above
        // `doc_highlights`. The SQL grammar tags identifiers as `tags.name`, which the
        // theme does not colour, so every column and table we colour as `variable`/`type`
        // came out grey. Our lexer already knows the whole picture — `#…#` CFML
        // interpolation inside the statement, `queryExecute`, `&`-concatenated strings —
        // so the region is highlighted from `highlights` instead, as it was before.
        build_injections(&doc.text, lex_res)
            .into_iter()
            .filter(|i| i.language != "sql")
            .take(1000)
            .map(|inj| {
                let s = lines.pos_at(&doc.text, inj.start);
                let e = lines.pos_at(&doc.text, inj.end);
                Injection {
                    range: Range::new(Position::new(s.line, s.character), Position::new(e.line, e.character)),
                    language: inj.language.into(),
                }
            })
            .collect()
    }
}

impl SemanticTokens for crate::CfmlPlugin {
    fn semantic_tokens(&mut self, doc: &SemDoc) -> Vec<SemanticToken> {
        if !setting_bool("semanticHighlighting", true) {
            return Vec::new();
        }
        let lines = LineIndex::new(&doc.text);
        let (lex_res, _) = self.scan(&doc.path, &doc.language, doc.version, &doc.text);
        lex_res
            .tokens
            .iter()
            .filter_map(|t| {
                let kind = match t.category {
                    TokenCategory::SelfVariable => TokenKind::Keyword,
                    TokenCategory::Builtin => TokenKind::Function,
                    TokenCategory::Function => TokenKind::Function,
                    TokenCategory::Type => TokenKind::Type,
                    TokenCategory::Macro => TokenKind::Macro,
                    _ => return None,
                };
                let sp = lines.span_at(&doc.text, t.start, t.end);
                Some(SemanticToken::new(
                    Range::new(
                        Position::new(sp.start.line, sp.start.character),
                        Position::new(sp.end.line, sp.end.character),
                    ),
                    kind,
                ))
            })
            .collect()
    }
}
