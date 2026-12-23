use crate::{configured_completion_opts, configured_engine, setting_bool, setting_str};
use cfml_core::features::{
    self, CfcCompletionKind, path_to_cfc_package,
};
use cfml_core::syntax::{FoldKind, OutlineKind, build_folds, build_outline};
use cfml_core::{LineIndex, TextPos, TextSpan, is_cfc_path};
use openidea_plugin::diagnostics::DiagnosticsProvider;
use openidea_plugin::hover::{Hover, HoverProvider};
use openidea_plugin::inlay_hints::{InlayHint, InlayHints, InlayKind};
use openidea_plugin::language_features::{
    ColorInfo, Document as LfDoc, DocumentLink, DocumentSymbol, FormatOptions, FoldRange,
    LanguageFeatures, Parameter, ParameterLabel, Signature, SignatureHelp,
};
use openidea_plugin::providers::{CodeAction, CompletionItem, CompletionKind, Document, Providers};
use openidea_plugin::{Diagnostic, Error, Location, Position, Range, Severity, TextEdit, host};

pub(crate) fn to_range(s: TextSpan) -> Range {
    Range::new(
        Position::new(s.start.line, s.start.character),
        Position::new(s.end.line, s.end.character),
    )
}

fn to_pos(p: Position) -> TextPos {
    TextPos::new(p.line, p.character)
}

fn map_completion_kind(k: CfcCompletionKind) -> CompletionKind {
    match k {
        CfcCompletionKind::Function => CompletionKind::Function,
        CfcCompletionKind::Method => CompletionKind::Method,
        CfcCompletionKind::Variable => CompletionKind::Variable,
        CfcCompletionKind::Property => CompletionKind::Property,
        CfcCompletionKind::Class => CompletionKind::Class,
        CfcCompletionKind::Keyword => CompletionKind::Keyword,
        CfcCompletionKind::Snippet => CompletionKind::Snippet,
        CfcCompletionKind::Value => CompletionKind::Value,
        CfcCompletionKind::Field => CompletionKind::Field,
        CfcCompletionKind::Module => CompletionKind::Module,
    }
}

fn resolve_relative_file(doc_path: &str, rel: &str) -> Option<String> {
    let project = host::project_of(doc_path)?;
    let root_owned = project.root().ok()?;
    let root = root_owned.trim_end_matches(['/', '\\']);
    let dir = doc_path
        .rsplit_once(['/', '\\'])
        .map(|(d, _)| d)
        .unwrap_or(root);
    let clean_rel = rel.trim_start_matches('/');
    let candidate = format!("{dir}/{clean_rel}");
    let rel_to_root = candidate
        .strip_prefix(root)
        .unwrap_or(&candidate)
        .trim_start_matches('/');
    if project.exists(rel_to_root).unwrap_or(false) {
        Some(format!("{root}/{rel_to_root}"))
    } else if project.exists(clean_rel).unwrap_or(false) {
        Some(format!("{root}/{clean_rel}"))
    } else {
        None
    }
}

impl Providers for crate::CfmlPlugin {
    fn completion(
        &mut self,
        doc: &Document,
        at: Position,
        _trigger: Option<&str>,
    ) -> Vec<CompletionItem> {
        let opts = configured_completion_opts();
        let cfcs = self.ensure_workspace_indexed(Some(&doc.path));
        let files = self.project_files_for(&doc.path);
        let (lex_res, parsed) = self.scan(&doc.path, &doc.language, doc.version, &doc.text);
        features::complete(
            &doc.text,
            lex_res,
            parsed,
            to_pos(at),
            &opts,
            &cfcs,
            &files,
        )
        .into_iter()
        .map(|c| {
            let mut item = CompletionItem::new(&c.label, map_completion_kind(c.kind));
            item.detail = c.detail;
            item.insert_text = c.insert_text;
            item.snippet = c.snippet;
            item.documentation = c.documentation;
            item.sort_text = c.sort_text;
            item
        })
        .collect()
    }

    fn definition(&mut self, doc: &Document, at: Position) -> Vec<Location> {
        let cfcs = self.ensure_workspace_indexed(Some(&doc.path));
        let (_, parsed) = self.scan(&doc.path, &doc.language, doc.version, &doc.text);
        features::find_definition(&doc.path, &doc.text, parsed, to_pos(at), &cfcs, |rel| {
            resolve_relative_file(&doc.path, rel)
        })
        .into_iter()
        .map(|d| Location {
            path: d.path,
            range: to_range(d.span),
        })
        .collect()
    }

    fn code_actions(&mut self, doc: &Document, selection: Range) -> Vec<CodeAction> {
        let mut actions = Vec::new();
        let (lex_res, parsed) = self.scan(&doc.path, &doc.language, doc.version, &doc.text);

        if let Some((title, span, block)) =
            features::build_docblock_for_line(&doc.text, lex_res, parsed, selection.start.line)
        {
            actions.push(CodeAction {
                title,
                kind: Some("refactor.rewrite".into()),
                preferred: true,
                edits: vec![(
                    doc.path.clone(),
                    vec![TextEdit {
                        range: to_range(span),
                        text: block,
                    }],
                )],
                data: None,
            });
        }

        if let Some((span, replacement)) =
            features::toggle_comment_edit(&doc.text, lex_res, selection.start.line, selection.end.line)
        {
            actions.push(CodeAction {
                title: "Toggle CFML comment".into(),
                kind: Some("source".into()),
                preferred: false,
                edits: vec![(
                    doc.path.clone(),
                    vec![TextEdit {
                        range: to_range(span),
                        text: replacement,
                    }],
                )],
                data: None,
            });
        }

        if selection.start != selection.end {
            let lines = LineIndex::new(&doc.text);
            let s = lines.byte_at(&doc.text, to_pos(selection.start));
            let e = lines.byte_at(&doc.text, to_pos(selection.end));
            if e > s && e <= doc.text.len() {
                let selected = doc.text[s..e].trim();
                if !selected.is_empty() && !selected.contains('\n') {
                    let in_script = lex_res.is_in_script(s);
                    let wrapped = if in_script {
                        format!("writeDump({selected});")
                    } else {
                        format!("<cfdump var=\"#{selected}#\">")
                    };
                    actions.push(CodeAction {
                        title: if in_script {
                            "Wrap selection in writeDump(...)".into()
                        } else {
                            "Wrap selection in <cfdump>".into()
                        },
                        kind: Some("refactor.rewrite".into()),
                        preferred: false,
                        edits: vec![(
                            doc.path.clone(),
                            vec![TextEdit {
                                range: selection,
                                text: wrapped,
                            }],
                        )],
                        data: None,
                    });
                }
            }
        }

        actions
    }
}

impl HoverProvider for crate::CfmlPlugin {
    fn hover(&mut self, doc: &Document, at: Position) -> Option<Hover> {
        let engine = configured_engine();
        let cfcs = self.ensure_workspace_indexed(Some(&doc.path));
        let (lex_res, parsed) = self.scan(&doc.path, &doc.language, doc.version, &doc.text);
        let res = features::hover(&doc.text, lex_res, parsed, to_pos(at), engine, &cfcs)?;
        let mut h = Hover::new(res.markdown);
        if let Some(sp) = res.span {
            h = h.range(to_range(sp));
        }
        Some(h)
    }
}

impl InlayHints for crate::CfmlPlugin {
    fn inlay_hints(&mut self, doc: &Document, range: Range) -> Vec<InlayHint> {
        let show_params = setting_bool("parameterNameInlayHints", true);
        let show_comp_path = setting_bool("componentPathInlayHint", true);
        if !show_params && !show_comp_path {
            return Vec::new();
        }
        let cfcs = self.ensure_workspace_indexed(Some(&doc.path));
        let webroot = setting_str("webroot").unwrap_or_default();
        let comp_path = if show_comp_path && is_cfc_path(&doc.path) {
            host::project_of(&doc.path)
                .and_then(|p| p.root().ok())
                .and_then(|root| path_to_cfc_package(&root, &doc.path, &webroot))
        } else {
            None
        };
        let (lex_res, parsed) = self.scan(&doc.path, &doc.language, doc.version, &doc.text);
        features::inlay_hints(
            &doc.text,
            lex_res,
            parsed,
            TextSpan::new(to_pos(range.start), to_pos(range.end)),
            show_params,
            comp_path.as_deref(),
            &cfcs,
        )
        .into_iter()
        .map(|h| {
            let mut ih = InlayHint::new(Position::new(h.position.line, h.position.character), h.label)
                .kind(if h.is_parameter {
                    InlayKind::Parameter
                } else {
                    InlayKind::Type
                });
            if h.is_parameter {
                ih = ih.padding_right();
            } else {
                ih = ih.padding_left();
            }
            if let Some(tt) = h.tooltip {
                ih = ih.tooltip(tt);
            }
            ih
        })
        .collect()
    }
}

impl DiagnosticsProvider for crate::CfmlPlugin {
    fn diagnostics(&mut self, doc: &Document) -> Vec<Diagnostic> {
        if !setting_bool("enableDiagnostics", true) {
            return Vec::new();
        }
        let engine = configured_engine();
        let (lex_res, _) = self.scan(&doc.path, &doc.language, doc.version, &doc.text);
        features::diagnostics_with_options(
            &doc.text,
            lex_res,
            engine,
            &crate::configured_diagnostic_options(),
        )
            .into_iter()
            .map(|d| {
                let mut diag = Diagnostic::new(
                    to_range(d.span),
                    if d.is_error {
                        Severity::Error
                    } else {
                        Severity::Warning
                    },
                    d.message,
                )
                .code(d.code);
                diag.source = Some("cfml".into());
                diag
            })
            .collect()
    }
}

impl LanguageFeatures for crate::CfmlPlugin {
    /// `box cfformat run` on the staged buffer (Settings › Code Style ›
    /// Formatter picks this plugin; `editor.formatOnSave` runs it on save).
    fn format(&mut self, doc: &LfDoc, range: Option<Range>, _options: FormatOptions) -> Result<Vec<TextEdit>, Error> {
        crate::format::format_document(doc, range)
    }

    fn signature_help(&mut self, doc: &LfDoc, at: Position) -> Option<SignatureHelp> {
        let engine = configured_engine();
        let cfcs = self.ensure_workspace_indexed(Some(&doc.path));
        let (_, parsed) = self.scan(&doc.path, &doc.language, doc.version, &doc.text);
        let res = features::signature_help(&doc.text, parsed, to_pos(at), engine, &cfcs)?;
        Some(SignatureHelp {
            signatures: res
                .signatures
                .into_iter()
                .map(|s| Signature {
                    label: s.label,
                    documentation: s.documentation,
                    parameters: s
                        .params
                        .into_iter()
                        .map(|p| Parameter {
                            label: ParameterLabel::Text(p.label),
                            documentation: p.documentation,
                        })
                        .collect(),
                })
                .collect(),
            active_signature: res.active_signature,
            active_parameter: res.active_parameter,
        })
    }

    fn document_links(&mut self, doc: &LfDoc) -> Vec<DocumentLink> {
        let cfcs = self.ensure_workspace_indexed(Some(&doc.path));
        let (_, parsed) = self.scan(&doc.path, &doc.language, doc.version, &doc.text);
        features::document_links(&doc.text, parsed, &cfcs, |rel| {
            resolve_relative_file(&doc.path, rel)
        })
        .into_iter()
        .map(|(span, target)| DocumentLink {
            range: to_range(span),
            target,
        })
        .collect()
    }

    fn folding(&mut self, doc: &LfDoc) -> Vec<FoldRange> {
        let (lex_res, _) = self.scan(&doc.path, &doc.language, doc.version, &doc.text);
        build_folds(&doc.text, lex_res)
            .into_iter()
            .map(|f| FoldRange {
                start_line: f.start_line,
                end_line: f.end_line,
                kind: match f.kind {
                    FoldKind::Region => "region".into(),
                    FoldKind::Comment => "comment".into(),
                },
            })
            .collect()
    }

    fn colors(&mut self, doc: &LfDoc) -> Vec<ColorInfo> {
        let (lex_res, _) = self.scan(&doc.path, &doc.language, doc.version, &doc.text);
        features::find_colors(&doc.text, lex_res)
            .into_iter()
            .map(|c| ColorInfo {
                range: to_range(c.span),
                red: c.red,
                green: c.green,
                blue: c.blue,
                alpha: c.alpha,
            })
            .collect()
    }

    fn color_presentations(&mut self, _doc: &LfDoc, color: ColorInfo) -> Vec<String> {
        let r = (color.red.clamp(0.0, 1.0) * 255.0).round() as u8;
        let g = (color.green.clamp(0.0, 1.0) * 255.0).round() as u8;
        let b = (color.blue.clamp(0.0, 1.0) * 255.0).round() as u8;
        if color.alpha < 0.999 {
            let a = (color.alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
            vec![
                format!("#{r:02x}{g:02x}{b:02x}{a:02x}"),
                format!("rgba({r}, {g}, {b}, {:.2})", color.alpha),
            ]
        } else {
            vec![
                format!("#{r:02x}{g:02x}{b:02x}"),
                format!("rgb({r}, {g}, {b})"),
            ]
        }
    }

    fn document_symbols(&mut self, doc: &LfDoc) -> Vec<DocumentSymbol> {
        let show_implicit = setting_bool("showImplicitFunctions", true);
        let lines = LineIndex::new(&doc.text);
        let (_, parsed) = self.scan(&doc.path, &doc.language, doc.version, &doc.text);
        build_outline(&doc.path, parsed, show_implicit)
            .into_iter()
            .map(|s| DocumentSymbol {
                name: s.name,
                detail: s.detail.unwrap_or_default(),
                kind: match s.kind {
                    OutlineKind::Class => "class",
                    OutlineKind::Interface => "interface",
                    OutlineKind::Property => "property",
                    OutlineKind::Method => "method",
                    OutlineKind::Function => "function",
                    OutlineKind::Variable => "variable",
                }
                .into(),
                range: to_range(lines.span_at(&doc.text, s.range.start, s.range.end)),
                selection_range: to_range(lines.span_at(&doc.text, s.name_range.start, s.name_range.end)),
                parent: s.parent.map(|p| p as u32),
            })
            .collect()
    }

    fn type_definition(&mut self, doc: &LfDoc, at: Position) -> Vec<Location> {
        let cfcs = self.ensure_workspace_indexed(Some(&doc.path));
        let (_, parsed) = self.scan(&doc.path, &doc.language, doc.version, &doc.text);
        let lines = LineIndex::new(&doc.text);
        let offset = lines.byte_at(&doc.text, to_pos(at));
        let Some((_, _, word)) = features::word_span_at(&doc.text, offset) else {
            return Vec::new();
        };
        if let Some(cfc) = features::resolve_var_cfc(parsed, word, &cfcs) {
            let range = cfc
                .parsed
                .component
                .as_ref()
                .map(|c| to_range(c.header_span))
                .unwrap_or_default();
            return vec![Location {
                path: cfc.abs_path.clone(),
                range,
            }];
        }
        Vec::new()
    }

    fn selection_ranges(&mut self, doc: &LfDoc, at: Position) -> Vec<Range> {
        let (lex_res, _) = self.scan(&doc.path, &doc.language, doc.version, &doc.text);
        features::selection_ranges(&doc.text, lex_res, to_pos(at))
            .into_iter()
            .map(to_range)
            .collect()
    }
}
