//! Pure-Rust CFML editor intelligence: completion, hover, signature help,
//! inlay hints, go-to-definition, document links, colors, diagnostics, and
//! command helpers (matching tag, comment toggling, CFC package path).

use crate::catalog::{
    CGI_VARIABLES, CfDocEntry, CfmlEngine, DATA_TYPES, DOCBLOCK_TAGS, HTML_VOID_TAGS, KEYWORDS,
    OPTIONAL_CLOSING_CFML_TAGS,
    SCOPES, catalog, find_cgi_var, find_scope,
};
use crate::lexer::{LexResult, TokenCategory, is_ident_char};
use crate::parser::{FunctionDef, ParsedFile, PropertyDef, ReferenceKind};
use crate::{LineIndex, TextPos, TextSpan};
use std::collections::HashSet;

#[derive(Clone, Debug)]
pub struct CompletionOptions {
    pub engine: CfmlEngine,
    pub quote_type: QuoteType,
    pub include_attributes: IncludeAttrsMode,
    pub global_functions: bool,
    pub global_tags: bool,
    pub first_letter_upper: bool,
}

impl Default for CompletionOptions {
    fn default() -> Self {
        Self {
            engine: CfmlEngine::All,
            quote_type: QuoteType::Double,
            include_attributes: IncludeAttrsMode::Required,
            global_functions: true,
            global_tags: true,
            first_letter_upper: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuoteType {
    None,
    Double,
    Single,
}

impl QuoteType {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "none" => Self::None,
            "single" => Self::Single,
            _ => Self::Double,
        }
    }

    pub fn quote_str(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Single => "'",
            Self::Double => "\"",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IncludeAttrsMode {
    None,
    Required,
    All,
}

impl IncludeAttrsMode {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "required" => Self::Required,
            "all" => Self::All,
            _ => Self::None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CfcCompletionKind {
    Function,
    Method,
    Variable,
    Property,
    Class,
    Keyword,
    Snippet,
    Value,
    Field,
    Module,
}

#[derive(Clone, Debug)]
pub struct CompletionCandidate {
    pub label: String,
    pub detail: Option<String>,
    pub kind: CfcCompletionKind,
    pub insert_text: String,
    pub snippet: bool,
    pub documentation: Option<String>,
    pub sort_text: Option<String>,
}

#[derive(Clone, Debug)]
pub struct HoverResult {
    pub markdown: String,
    pub span: Option<TextSpan>,
}

#[derive(Clone, Debug)]
pub struct SigParam {
    pub label: String,
    pub documentation: Option<String>,
}

#[derive(Clone, Debug)]
pub struct SigEntry {
    pub label: String,
    pub documentation: Option<String>,
    pub params: Vec<SigParam>,
}

#[derive(Clone, Debug)]
pub struct SigHelpResult {
    pub signatures: Vec<SigEntry>,
    pub active_signature: u32,
    pub active_parameter: u32,
}

#[derive(Clone, Debug)]
pub struct InlayHintEntry {
    pub position: TextPos,
    pub label: String,
    pub is_parameter: bool,
    pub tooltip: Option<String>,
}

#[derive(Clone, Debug)]
pub struct DiagnosticEntry {
    pub span: TextSpan,
    pub message: String,
    pub is_error: bool,
    pub code: &'static str,
}

#[derive(Clone, Debug)]
pub struct ColorMatch {
    pub span: TextSpan,
    pub red: f32,
    pub green: f32,
    pub blue: f32,
    pub alpha: f32,
}

/// Workspace index entry for a parsed `.cfc` file.
#[derive(Clone, Debug)]
pub struct WorkspaceCfc {
    pub abs_path: String,
    pub rel_path: String,
    pub dotted_path: String,
    pub parsed: ParsedFile,
}

// ---------------------------------------------------------------------------
// Word & context utilities
// ---------------------------------------------------------------------------

pub fn word_span_at(text: &str, byte_offset: usize) -> Option<(usize, usize, &str)> {
    let bytes = text.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let mut probe = byte_offset.min(bytes.len());
    if (probe == bytes.len() || !is_ident_char(bytes[probe]))
        && probe > 0
        && is_ident_char(bytes[probe - 1])
    {
        probe -= 1;
    }
    if probe >= bytes.len() || !is_ident_char(bytes[probe]) {
        return None;
    }
    let mut start = probe;
    while start > 0 && is_ident_char(bytes[start - 1]) {
        start -= 1;
    }
    let mut end = probe + 1;
    while end < bytes.len() && is_ident_char(bytes[end]) {
        end += 1;
    }
    Some((start, end, &text[start..end]))
}

fn dotted_prefix_before(text: &str, start: usize) -> Option<&str> {
    let bytes = text.as_bytes();
    if start == 0 || bytes.get(start - 1) != Some(&b'.') {
        return None;
    }
    let mut p = start - 1;
    while p > 0 && (is_ident_char(bytes[p - 1]) || bytes[p - 1] == b'.') {
        p -= 1;
    }
    let s = text[p..start - 1].trim();
    if s.is_empty() { None } else { Some(s) }
}

fn format_entry_markdown(entry: &CfDocEntry, engine: CfmlEngine) -> String {
    let mut md = String::new();
    let kind_label = if entry.is_tag() { "CFML Tag" } else { "CFML Function" };
    md.push_str(&format!("**{}** *({kind_label})*", entry.name));

    if !entry.discouraged.is_empty() {
        md.push_str(&format!("\n\n> **Discouraged:** {}", entry.discouraged));
    }

    if !entry.syntax.is_empty() || !entry.script.is_empty() || !entry.member.is_empty() {
        md.push_str("\n\n```cfml\n");
        if !entry.syntax.is_empty() {
            md.push_str(&entry.syntax);
            if !entry.returns.is_empty() && entry.is_function() {
                md.push_str(&format!(" : {}", entry.returns));
            }
            md.push('\n');
        }
        if !entry.script.is_empty() {
            md.push_str(&format!("// Script: {}\n", entry.script));
        }
        if !entry.member.is_empty() {
            md.push_str(&format!("// Member: {}\n", entry.member));
        }
        md.push_str("```");
    }

    if !entry.description.is_empty() {
        md.push_str(&format!("\n\n{}", entry.description));
    }

    if !entry.params.is_empty() {
        md.push_str("\n\n**Parameters / Attributes:**");
        for p in entry.params.iter().take(12) {
            let req = if p.required { "required" } else { "optional" };
            let desc = p.description.lines().next().unwrap_or("").trim();
            md.push_str(&format!(
                "\n- `{}` (`{}`, {req}): {desc}",
                p.name, p.param_type
            ));
        }
        if entry.params.len() > 12 {
            md.push_str(&format!("\n- *…and {} more*", entry.params.len() - 12));
        }
    }

    let mut links = vec![format!("[CFDocs]({})", entry.cfdocs_url())];
    if let Some(eng_url) = entry.engine_docs_url(engine) {
        links.push(format!("[Engine Docs]({eng_url})"));
    }
    md.push_str(&format!("\n\n{}", links.join(" · ")));
    md
}

fn format_user_function_markdown(func: &FunctionDef, origin: Option<&str>) -> String {
    let mut md = format!("```cfml\n{} function {}\n```", func.access, func.signature_label());
    if let Some(hint) = &func.hint
        && !hint.is_empty()
    {
        md.push_str(&format!("\n\n{hint}"));
    }
    if !func.params.is_empty() {
        md.push_str("\n\n**Parameters:**");
        for p in &func.params {
            let req = if p.required { "required" } else { "optional" };
            let desc = p.hint.as_deref().unwrap_or("");
            md.push_str(&format!("\n- `{}` (`{}`, {req}) {desc}", p.name, p.param_type));
        }
    }
    if let Some(orig) = origin {
        md.push_str(&format!("\n\nDefined in `{orig}`"));
    }
    md
}

// ---------------------------------------------------------------------------
// Hover
// ---------------------------------------------------------------------------

pub fn hover(
    text: &str,
    lex: &LexResult,
    parsed: &ParsedFile,
    pos: TextPos,
    engine: CfmlEngine,
    workspace_cfcs: &[WorkspaceCfc],
) -> Option<HoverResult> {
    let lines = LineIndex::new(text);
    let offset = lines.byte_at(text, pos);
    let cat = catalog();

    // 1. Check if hovering over a tag attribute name or tag name
    for tag in &lex.tags {
        if offset >= tag.name_start && offset <= tag.name_end && tag.is_cf_tag
            && let Some(entry) = cat.get_tag(&tag.name)
        {
            return Some(HoverResult {
                markdown: format_entry_markdown(entry, engine),
                span: Some(lines.span_at(text, tag.name_start, tag.name_end)),
            });
        }
        for attr in &tag.attributes {
            if offset >= attr.name_start && offset <= attr.name_end && tag.is_cf_tag
                && let Some(entry) = cat.get_tag(&tag.name)
                && let Some(param) = entry
                    .params
                    .iter()
                    .find(|p| p.name.eq_ignore_ascii_case(&attr.name))
            {
                let req = if param.required { "required" } else { "optional" };
                let mut md = format!(
                    "**{}.{}** (`{}`, {req})",
                    entry.name, param.name, param.param_type
                );
                if !param.default_value.is_empty() {
                    md.push_str(&format!(" · default: `{}`", param.default_value));
                }
                if !param.description.is_empty() {
                    md.push_str(&format!("\n\n{}", param.description));
                }
                if !param.values.is_empty() {
                    md.push_str(&format!(
                        "\n\nValues: {}",
                        param
                            .values
                            .iter()
                            .map(|v| format!("`{v}`"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                }
                return Some(HoverResult {
                    markdown: md,
                    span: Some(lines.span_at(text, attr.name_start, attr.name_end)),
                });
            }
        }
    }

    let (ws, we, word) = word_span_at(text, offset)?;
    let span = Some(lines.span_at(text, ws, we));

    // 2. Dotted access (`cgi.REMOTE_ADDR`, `svc.findById`, `arr.append`)
    if let Some(prefix) = dotted_prefix_before(text, ws) {
        if prefix.eq_ignore_ascii_case("cgi")
            && let Some(cgi) = find_cgi_var(word)
        {
            return Some(HoverResult {
                markdown: format!("**{}**\n\n{}", cgi.detail, cgi.description),
                span,
            });
        }
        if prefix.eq_ignore_ascii_case("super") {
            if let Some(parent) = find_parent_cfc(parsed, workspace_cfcs) {
                if let Some((owner, f)) = find_function_in_chain(workspace_cfcs, parent, word) {
                    return Some(HoverResult {
                        markdown: format_user_function_markdown(f, Some(&owner.dotted_path)),
                        span,
                    });
                }
                if let Some((_, p)) = find_property_in_chain(workspace_cfcs, parent, word) {
                    return Some(HoverResult {
                        markdown: format_property_markdown(p),
                        span,
                    });
                }
            }
        } else if prefix.eq_ignore_ascii_case("this")
            || prefix.eq_ignore_ascii_case("variables")
        {
            if let Some((origin, f)) = find_self_or_parent_function(parsed, workspace_cfcs, word) {
                return Some(HoverResult {
                    markdown: format_user_function_markdown(f, origin),
                    span,
                });
            }
            if let Some(p) = find_self_or_parent_property(parsed, workspace_cfcs, word) {
                return Some(HoverResult {
                    markdown: format_property_markdown(p),
                    span,
                });
            }
        }
        // Check workspace CFC if receiver variable type resolves (including extends chain & call return type)
        let root_var = prefix.split('.').next().unwrap_or(prefix);
        if let Some(cfc) = resolve_var_cfc(parsed, root_var, workspace_cfcs) {
            if let Some((owner, f)) = find_function_in_chain(workspace_cfcs, cfc, word) {
                return Some(HoverResult {
                    markdown: format_user_function_markdown(f, Some(&owner.dotted_path)),
                    span,
                });
            }
            if let Some((_, p)) = find_property_in_chain(workspace_cfcs, cfc, word) {
                return Some(HoverResult {
                    markdown: format_property_markdown(p),
                    span,
                });
            }
        }

        // Check CFDocs member functions
        let members = cat.get_member_functions(word);
        if let Some(first) = members.first() {
            return Some(HoverResult {
                markdown: format_entry_markdown(first, engine),
                span,
            });
        }
    }

    // 3. Scope hover
    if let Some(scope) = find_scope(word) {
        return Some(HoverResult {
            markdown: format!("**{}** (`{}`)\n\n{}", scope.detail, scope.name, scope.description),
            span,
        });
    }

    // 4. Local user function / property / variable
    if let Some(f) = parsed.find_function(word) {
        return Some(HoverResult {
            markdown: format_user_function_markdown(f, None),
            span,
        });
    }
    if let Some(p) = parsed.find_property(word) {
        let mut md = format!("```cfml\nproperty {} {}\n```", p.prop_type, p.name);
        if let Some(h) = &p.hint {
            md.push_str(&format!("\n\n{h}"));
        }
        return Some(HoverResult { markdown: md, span });
    }
    if let Some(v) = parsed.find_variable(word) {
        let inferred = v.inferred_type.as_deref().or_else(|| {
            resolve_var_cfc(parsed, word, workspace_cfcs).map(|c| c.dotted_path.as_str())
        });
        let ty = inferred.unwrap_or("any");
        return Some(HoverResult {
            markdown: format!("```cfml\n{}.{} : {ty}\n```", v.scope, v.name),
            span,
        });
    }

    // 5. Global CFDocs function or tag (script syntax)
    if let Some(entry) = cat.get_any(word) {
        return Some(HoverResult {
            markdown: format_entry_markdown(entry, engine),
            span,
        });
    }

    None
}

// ---------------------------------------------------------------------------
// Completion
// ---------------------------------------------------------------------------

pub fn complete(
    text: &str,
    lex: &LexResult,
    parsed: &ParsedFile,
    pos: TextPos,
    opts: &CompletionOptions,
    workspace_cfcs: &[WorkspaceCfc],
    project_files: &[String],
) -> Vec<CompletionCandidate> {
    let lines = LineIndex::new(text);
    let offset = lines.byte_at(text, pos);
    let cat = catalog();
    let mut items = Vec::new();

    // 1. Inside DocBlock comment (`/** ... */`)
    if let Some(c) = lex
        .comments
        .iter()
        .find(|c| c.is_doc && offset > c.start && offset <= c.end)
    {
        let _ = c;
        let line_prefix = line_before_cursor(text, offset);
        if line_prefix.contains('@') || line_prefix.trim_start().starts_with('*') {
            for (tag, desc) in DOCBLOCK_TAGS {
                let insert = if *tag == "param" {
                    "param ${1:name} ${2:description}$0".to_owned()
                } else {
                    format!("{tag} $0")
                };
                items.push(CompletionCandidate {
                    label: format!("@{tag}"),
                    detail: Some("DocBlock annotation".into()),
                    kind: CfcCompletionKind::Keyword,
                    insert_text: insert,
                    snippet: true,
                    documentation: Some((*desc).into()),
                    sort_text: Some(format!("0_{tag}")),
                });
            }
            return items;
        }
    }

    // 2. Inside a tag `<cf...` or attribute / attribute value
    if !lex.is_in_script(offset)
        && let Some(ctx) = detect_tag_completion_context(text, offset)
    {
        match ctx {
            TagCursorContext::TagName => {
                if opts.global_tags {
                    for entry in cat.all_tags() {
                        if !entry.supports_engine(opts.engine) {
                            continue;
                        }
                        let insert = build_tag_insert(entry, opts);
                        items.push(CompletionCandidate {
                            label: entry.name.clone(),
                            detail: Some("CFML Tag".into()),
                            kind: CfcCompletionKind::Keyword,
                            insert_text: insert,
                            snippet: true,
                            documentation: Some(entry.description.clone()),
                            sort_text: Some(format!("0_{}", entry.name)),
                        });
                    }
                }
                return items;
            }
            TagCursorContext::AttrName(tag_name) => {
                if let Some(entry) = cat.get_tag(&tag_name) {
                    let q = opts.quote_type.quote_str();
                    for p in &entry.params {
                        let insert = if q.is_empty() {
                            format!("{}=", p.name)
                        } else {
                            format!("{}={q}$1{q}$0", p.name)
                        };
                        items.push(CompletionCandidate {
                            label: p.name.clone(),
                            detail: Some(p.param_type.clone()),
                            kind: CfcCompletionKind::Property,
                            insert_text: insert,
                            snippet: !q.is_empty(),
                            documentation: Some(p.description.clone()),
                            sort_text: Some(format!(
                                "{}_{}",
                                if p.required { "0" } else { "1" },
                                p.name
                            )),
                        });
                    }
                }
                return items;
            }
            TagCursorContext::AttrValue { tag_name, attr_name } => {
                if attr_name.eq_ignore_ascii_case("extends")
                    || attr_name.eq_ignore_ascii_case("implements")
                {
                    push_cfc_path_completions(workspace_cfcs, &mut items);
                    return items;
                }
                if attr_name.eq_ignore_ascii_case("template") {
                    for f in project_files.iter().take(200) {
                        if f.ends_with(".cfm") || f.ends_with(".cfml") || f.ends_with(".inc") {
                            items.push(CompletionCandidate {
                                label: f.clone(),
                                detail: Some("Template file".into()),
                                kind: CfcCompletionKind::Value,
                                insert_text: f.clone(),
                                snippet: false,
                                documentation: None,
                                sort_text: None,
                            });
                        }
                    }
                    return items;
                }
                if let Some(entry) = cat.get_tag(&tag_name)
                    && let Some(param) = entry
                        .params
                        .iter()
                        .find(|p| p.name.eq_ignore_ascii_case(&attr_name))
                {
                    for val in &param.values {
                        items.push(CompletionCandidate {
                            label: val.clone(),
                            detail: Some(format!("{}.{}", entry.name, param.name)),
                            kind: CfcCompletionKind::Value,
                            insert_text: val.clone(),
                            snippet: false,
                            documentation: None,
                            sort_text: None,
                        });
                    }
                }
                return items;
            }
        }
    }

    // 3. `new <CFC>` or `createObject("component", "<CFC>`
    let line_prefix = line_before_cursor(text, offset);
    if is_after_new_or_create_object(line_prefix) {
        push_cfc_path_completions(workspace_cfcs, &mut items);
        return items;
    }

    // 4. Dotted member / scope completion (`foo.`)
    if let Some(receiver) = receiver_before_dot(text, offset) {
        let lower_recv = receiver.to_ascii_lowercase();
        if lower_recv == "cgi" {
            for cgi in CGI_VARIABLES {
                items.push(CompletionCandidate {
                    label: cgi.name.into(),
                    detail: Some(cgi.detail.into()),
                    kind: CfcCompletionKind::Field,
                    insert_text: cgi.name.into(),
                    snippet: false,
                    documentation: Some(cgi.description.into()),
                    sort_text: Some(format!("0_{}", cgi.name)),
                });
            }
            return items;
        }
        if lower_recv == "super" {
            if let Some(parent) = find_parent_cfc(parsed, workspace_cfcs) {
                push_chain_members(workspace_cfcs, parent, false, &mut items);
            }
            return items;
        }
        if lower_recv == "this" || lower_recv == "variables" {
            let mut seen = HashSet::new();
            for f in &parsed.functions {
                if seen.insert(format!("fn:{}", f.name.to_ascii_lowercase())) {
                    items.push(user_fn_completion(f));
                }
            }
            for p in &parsed.properties {
                if seen.insert(format!("prop:{}", p.name.to_ascii_lowercase())) {
                    items.push(property_completion(p));
                }
            }
            if let Some(parent) = find_parent_cfc(parsed, workspace_cfcs) {
                for anc in collect_cfc_chain(workspace_cfcs, parent) {
                    for f in &anc.parsed.functions {
                        if seen.insert(format!("fn:{}", f.name.to_ascii_lowercase())) {
                            items.push(user_fn_completion(f));
                        }
                    }
                    for p in &anc.parsed.properties {
                        if seen.insert(format!("prop:{}", p.name.to_ascii_lowercase())) {
                            items.push(property_completion(p));
                        }
                    }
                }
            }
            for v in &parsed.variables {
                if v.scope.eq_ignore_ascii_case(&lower_recv) {
                    items.push(CompletionCandidate {
                        label: v.name.clone(),
                        detail: v.inferred_type.clone(),
                        kind: CfcCompletionKind::Variable,
                        insert_text: v.name.clone(),
                        snippet: false,
                        documentation: None,
                        sort_text: Some(format!("0_{}", v.name)),
                    });
                }
            }
            return items;
        }
        if lower_recv == "arguments" || lower_recv == "local" {
            for f in &parsed.functions {
                if offset >= f.start && offset <= f.end {
                    for p in &f.params {
                        items.push(CompletionCandidate {
                            label: p.name.clone(),
                            detail: Some(p.param_type.clone()),
                            kind: CfcCompletionKind::Variable,
                            insert_text: p.name.clone(),
                            snippet: false,
                            documentation: p.hint.clone(),
                            sort_text: Some(format!("0_{}", p.name)),
                        });
                    }
                }
            }
            for v in &parsed.variables {
                if v.scope == "local" {
                    items.push(CompletionCandidate {
                        label: v.name.clone(),
                        detail: v.inferred_type.clone(),
                        kind: CfcCompletionKind::Variable,
                        insert_text: v.name.clone(),
                        snippet: false,
                        documentation: None,
                        sort_text: Some(format!("0_{}", v.name)),
                    });
                }
            }
            return items;
        }

        // Typed CFC variable -> CFC public methods & properties (walking extends chain)
        let root_var = receiver.split('.').next().unwrap_or(receiver);
        if let Some(cfc) = resolve_var_cfc(parsed, root_var, workspace_cfcs) {
            push_chain_members(workspace_cfcs, cfc, true, &mut items);
            return items;
        }

        // CFDocs member functions
        let mut seen = std::collections::HashSet::new();
        for (md, entry) in cat.all_member_functions() {
            if !entry.supports_engine(opts.engine) {
                continue;
            }
            let key = md.name.to_ascii_lowercase();
            if seen.insert(key) {
                let insert = if entry.params.len() <= 1 {
                    format!("{}()$0", md.name)
                } else {
                    format!("{}($1)$0", md.name)
                };
                items.push(CompletionCandidate {
                    label: md.name.clone(),
                    detail: Some(format!("{}.{} -> {}", md.receiver_type, md.name, md.returns)),
                    kind: CfcCompletionKind::Method,
                    insert_text: insert,
                    snippet: true,
                    documentation: Some(entry.description.clone()),
                    sort_text: Some(format!("1_{}", md.name)),
                });
            }
        }
        return items;
    }

    // 5. General completions (only when inside script or inside `#...#` or tag expression)
    for f in &parsed.functions {
        items.push(user_fn_completion(f));
    }
    for p in &parsed.properties {
        items.push(CompletionCandidate {
            label: p.name.clone(),
            detail: Some(p.prop_type.clone()),
            kind: CfcCompletionKind::Property,
            insert_text: p.name.clone(),
            snippet: false,
            documentation: p.hint.clone(),
            sort_text: Some(format!("0_{}", p.name)),
        });
    }
    for v in &parsed.variables {
        items.push(CompletionCandidate {
            label: v.name.clone(),
            detail: v.inferred_type.clone(),
            kind: CfcCompletionKind::Variable,
            insert_text: v.name.clone(),
            snippet: false,
            documentation: None,
            sort_text: Some(format!("0_{}", v.name)),
        });
    }
    for s in SCOPES {
        items.push(CompletionCandidate {
            label: s.name.into(),
            detail: Some(s.detail.into()),
            kind: CfcCompletionKind::Module,
            insert_text: s.name.into(),
            snippet: false,
            documentation: Some(s.description.into()),
            sort_text: Some(format!("1_{}", s.name)),
        });
    }
    if opts.global_functions {
        for entry in cat.all_functions() {
            if !entry.supports_engine(opts.engine) {
                continue;
            }
            let label = if opts.first_letter_upper {
                capitalize(&entry.name)
            } else {
                entry.name.clone()
            };
            let insert = if entry.params.is_empty() {
                format!("{label}()$0")
            } else {
                format!("{label}($1)$0")
            };
            items.push(CompletionCandidate {
                label: label.clone(),
                detail: Some(entry.signature_label()),
                kind: CfcCompletionKind::Function,
                insert_text: insert,
                snippet: true,
                documentation: Some(entry.description.clone()),
                sort_text: Some(format!("2_{label}")),
            });
        }
    }
    for kw in KEYWORDS {
        items.push(CompletionCandidate {
            label: (*kw).into(),
            detail: Some("keyword".into()),
            kind: CfcCompletionKind::Keyword,
            insert_text: (*kw).into(),
            snippet: false,
            documentation: None,
            sort_text: Some(format!("3_{kw}")),
        });
    }
    for dt in DATA_TYPES {
        items.push(CompletionCandidate {
            label: (*dt).into(),
            detail: Some("type".into()),
            kind: CfcCompletionKind::Class,
            insert_text: (*dt).into(),
            snippet: false,
            documentation: None,
            sort_text: Some(format!("3_{dt}")),
        });
    }

    items
}

fn user_fn_completion(f: &FunctionDef) -> CompletionCandidate {
    let insert = if f.params.is_empty() {
        format!("{}()$0", f.name)
    } else {
        format!("{}($1)$0", f.name)
    };
    CompletionCandidate {
        label: f.name.clone(),
        detail: Some(f.signature_label()),
        kind: CfcCompletionKind::Function,
        insert_text: insert,
        snippet: true,
        documentation: f.hint.clone(),
        sort_text: Some(format!("0_{}", f.name)),
    }
}

fn push_cfc_path_completions(workspace_cfcs: &[WorkspaceCfc], items: &mut Vec<CompletionCandidate>) {
    for cfc in workspace_cfcs {
        items.push(CompletionCandidate {
            label: cfc.dotted_path.clone(),
            detail: Some(cfc.rel_path.clone()),
            kind: CfcCompletionKind::Class,
            insert_text: cfc.dotted_path.clone(),
            snippet: false,
            documentation: cfc.parsed.component.as_ref().and_then(|c| c.hint.clone()),
            sort_text: Some(format!("0_{}", cfc.dotted_path)),
        });
    }
}

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
    }
}

fn build_tag_insert(entry: &CfDocEntry, opts: &CompletionOptions) -> String {
    let name_no_cf = &entry.name;
    let q = opts.quote_type.quote_str();
    let mut attrs = Vec::new();
    let selected_params: Vec<_> = match opts.include_attributes {
        IncludeAttrsMode::None => Vec::new(),
        IncludeAttrsMode::Required => entry.params.iter().filter(|p| p.required).collect(),
        IncludeAttrsMode::All => entry.params.iter().collect(),
    };
    for (idx, p) in selected_params.iter().enumerate() {
        let stop = idx + 1;
        if q.is_empty() {
            attrs.push(format!("{}=${stop}", p.name));
        } else if p.default_value.is_empty() {
            attrs.push(format!("{}={q}${stop}{q}", p.name));
        } else {
            attrs.push(format!("{}={q}${{{stop}:{}}}{q}", p.name, p.default_value));
        }
    }
    let attr_str = if attrs.is_empty() {
        String::new()
    } else {
        format!(" {}", attrs.join(" "))
    };
    if entry.has_body_tag() {
        format!("{name_no_cf}{attr_str}>\n\t$0\n</{name_no_cf}>")
    } else {
        format!("{name_no_cf}{attr_str}>$0")
    }
}

enum TagCursorContext {
    TagName,
    AttrName(String),
    AttrValue { tag_name: String, attr_name: String },
}

fn detect_tag_completion_context(text: &str, offset: usize) -> Option<TagCursorContext> {
    let before = &text[..offset];
    let lt = before.rfind('<')?;
    let gt = before.rfind('>');
    if gt.is_some_and(|g| g > lt) {
        return None;
    }
    let inside = &before[lt + 1..];
    if inside.starts_with('/') || inside.starts_with('!') || inside.starts_with('?') {
        return None;
    }
    let mut parts = inside.splitn(2, char::is_whitespace);
    let tag_part = parts.next().unwrap_or("");
    let Some(rest) = parts.next() else {
        return Some(TagCursorContext::TagName);
    };
    let tag_lower = tag_part.to_ascii_lowercase();
    if !tag_lower.starts_with("cf") {
        return None;
    }
    // Expression tags take CFScript expressions rather than `attr="val"` pairs.
    if matches!(
        tag_lower.as_str(),
        "cfset" | "cfif" | "cfelseif" | "cfreturn"
    ) {
        return None;
    }
    // Check if inside an attribute quote `attr="...`
    let mut in_quote: Option<u8> = None;
    let mut last_attr_start = None;
    let mut last_eq = false;
    let rbytes = rest.as_bytes();
    let mut i = 0usize;
    while i < rbytes.len() {
        let b = rbytes[i];
        if let Some(q) = in_quote {
            if b == q {
                if rbytes.get(i + 1) == Some(&q) {
                    i += 2;
                    continue;
                }
                in_quote = None;
                last_eq = false;
            }
            i += 1;
        } else if b == b'"' || b == b'\'' {
            in_quote = Some(b);
            i += 1;
        } else if b == b'=' {
            last_eq = true;
            i += 1;
        } else if b.is_ascii_whitespace() {
            if !last_eq {
                last_attr_start = None;
            }
            i += 1;
        } else {
            if last_attr_start.is_none() && !last_eq {
                last_attr_start = Some(i);
            }
            i += 1;
        }
    }
    if in_quote.is_some()
        && let Some(as_idx) = last_attr_start
    {
        let attr_slice = &rest[as_idx..];
        let attr_name = attr_slice
            .split(['=', ' ', '\t'])
            .next()
            .unwrap_or("")
            .trim()
            .to_owned();
        if !attr_name.is_empty() {
            return Some(TagCursorContext::AttrValue {
                tag_name: tag_lower,
                attr_name,
            });
        }
    }
    Some(TagCursorContext::AttrName(tag_lower))
}

fn line_before_cursor(text: &str, offset: usize) -> &str {
    let start = text[..offset].rfind('\n').map_or(0, |n| n + 1);
    &text[start..offset]
}

fn receiver_before_dot(text: &str, offset: usize) -> Option<&str> {
    let before = &text[..offset];
    let trimmed = before.trim_end_matches(|c: char| c.is_ascii_alphanumeric() || c == '_' || c == '$');
    if !trimmed.ends_with('.') {
        return None;
    }
    let dot_idx = trimmed.len() - 1;
    let bytes = trimmed.as_bytes();
    let mut start = dot_idx;
    while start > 0 && (is_ident_char(bytes[start - 1]) || bytes[start - 1] == b'.') {
        start -= 1;
    }
    let recv = trimmed[start..dot_idx].trim();
    if recv.is_empty() { None } else { Some(recv) }
}

fn is_after_new_or_create_object(line_prefix: &str) -> bool {
    let lower = line_prefix.to_ascii_lowercase();
    if let Some(idx) = lower.rfind("new ") {
        let tail = &lower[idx + 4..];
        if tail.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.') {
            return true;
        }
    }
    lower.contains("createobject(\"component\",") || lower.contains("createobject('component',")
}

// ---------------------------------------------------------------------------
// Signature Help
// ---------------------------------------------------------------------------

pub fn signature_help(
    text: &str,
    parsed: &ParsedFile,
    pos: TextPos,
    engine: CfmlEngine,
    workspace_cfcs: &[WorkspaceCfc],
) -> Option<SigHelpResult> {
    let lines = LineIndex::new(text);
    let offset = lines.byte_at(text, pos);
    let (recv, fn_name, active_param) = find_active_call(text, offset)?;
    let cat = catalog();

    // 1. Dotted member or CFC call
    if let Some(r) = recv {
        let root = r.split('.').next().unwrap_or(&r);
        if r.eq_ignore_ascii_case("super") {
            if let Some(parent) = find_parent_cfc(parsed, workspace_cfcs)
                && let Some((_, f)) = find_function_in_chain(workspace_cfcs, parent, &fn_name)
            {
                return Some(user_fn_sig_help(f, active_param));
            }
        } else if (r.eq_ignore_ascii_case("this") || r.eq_ignore_ascii_case("variables"))
            && let Some((_, f)) = find_self_or_parent_function(parsed, workspace_cfcs, &fn_name)
        {
            return Some(user_fn_sig_help(f, active_param));
        }
        if let Some(cfc) = resolve_var_cfc(parsed, root, workspace_cfcs)
            && let Some((_, f)) = find_function_in_chain(workspace_cfcs, cfc, &fn_name)
        {
            return Some(user_fn_sig_help(f, active_param));
        }
        let members = cat.get_member_functions(&fn_name);
        if !members.is_empty() {
            let sigs = members
                .into_iter()
                .filter(|e| e.supports_engine(engine))
                .map(|e| {
                    // Member functions skip the base receiver parameter (usually index 0)
                    let params: Vec<SigParam> = e
                        .params
                        .iter()
                        .skip(1)
                        .map(|p| SigParam {
                            label: format!("{} {}", p.param_type, p.name),
                            documentation: Some(p.description.clone()),
                        })
                        .collect();
                    SigEntry {
                        label: if !e.member.is_empty() {
                            e.member.clone()
                        } else {
                            e.signature_label()
                        },
                        documentation: Some(e.description.clone()),
                        params,
                    }
                })
                .collect::<Vec<_>>();
            if !sigs.is_empty() {
                return Some(SigHelpResult {
                    signatures: sigs,
                    active_signature: 0,
                    active_parameter: active_param,
                });
            }
        }
    }

    // 2. Local function
    if let Some(f) = parsed.find_function(&fn_name) {
        return Some(user_fn_sig_help(f, active_param));
    }

    // 3. Global CFDocs function
    if let Some(entry) = cat.get_function(&fn_name) {
        let params: Vec<SigParam> = entry
            .params
            .iter()
            .map(|p| SigParam {
                label: format!("{} {}", p.param_type, p.name),
                documentation: Some(p.description.clone()),
            })
            .collect();
        return Some(SigHelpResult {
            signatures: vec![SigEntry {
                label: entry.signature_label(),
                documentation: Some(entry.description.clone()),
                params,
            }],
            active_signature: 0,
            active_parameter: active_param,
        });
    }

    None
}

fn user_fn_sig_help(f: &FunctionDef, active_param: u32) -> SigHelpResult {
    let params: Vec<SigParam> = f
        .params
        .iter()
        .map(|p| SigParam {
            label: format!("{} {}", p.param_type, p.name),
            documentation: p.hint.clone(),
        })
        .collect();
    SigHelpResult {
        signatures: vec![SigEntry {
            label: f.signature_label(),
            documentation: f.hint.clone(),
            params,
        }],
        active_signature: 0,
        active_parameter: active_param,
    }
}

fn find_active_call(text: &str, offset: usize) -> Option<(Option<String>, String, u32)> {
    let bytes = text.as_bytes();
    let mut i = offset.min(bytes.len());
    let mut paren = 0i32;
    let mut bracket = 0i32;
    let mut brace = 0i32;
    let mut commas = 0u32;

    while i > 0 {
        i -= 1;
        let b = bytes[i];
        match b {
            b')' => paren += 1,
            b'(' => {
                if paren == 0 && bracket == 0 && brace == 0 {
                    // Found opening paren of active call!
                    let mut end = i;
                    while end > 0 && bytes[end - 1].is_ascii_whitespace() {
                        end -= 1;
                    }
                    let mut start = end;
                    while start > 0 && is_ident_char(bytes[start - 1]) {
                        start -= 1;
                    }
                    if start == end {
                        return None;
                    }
                    let fn_name = text[start..end].to_owned();
                    let recv = dotted_prefix_before(text, start).map(str::to_owned);
                    return Some((recv, fn_name, commas));
                }
                paren -= 1;
            }
            b']' => bracket += 1,
            b'[' => bracket -= 1,
            b'}' => brace += 1,
            b'{' => brace -= 1,
            b',' if paren == 0 && bracket == 0 && brace == 0 => commas += 1,
            b';' if paren == 0 && bracket == 0 && brace == 0 => return None,
            _ => {}
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Inlay Hints
// ---------------------------------------------------------------------------

pub fn inlay_hints(
    text: &str,
    lex: &LexResult,
    parsed: &ParsedFile,
    range: TextSpan,
    show_param_names: bool,
    component_dotted_path: Option<&str>,
    workspace_cfcs: &[WorkspaceCfc],
) -> Vec<InlayHintEntry> {
    let lines = LineIndex::new(text);
    let mut hints = Vec::new();

    if let Some(dotted) = component_dotted_path
        && let Some(comp) = &parsed.component
    {
        let pos = lines.pos_at(text, comp.header_end);
        if pos >= range.start && pos <= range.end {
            hints.push(InlayHintEntry {
                position: pos,
                label: dotted.to_owned(),
                is_parameter: false,
                tooltip: Some("Component dotted path".into()),
            });
        }
    }

    if !show_param_names {
        return hints;
    }

    let range_start_byte = lines.byte_at(text, range.start);
    let range_end_byte = lines.byte_at(text, range.end);
    let bytes = text.as_bytes();
    let cat = catalog();

    // Scan script calls in tokens
    for tok in &lex.tokens {
        if tok.start < range_start_byte || tok.end > range_end_byte {
            continue;
        }
        if !matches!(tok.category, TokenCategory::Builtin | TokenCategory::FunctionCall) {
            continue;
        }
        let fn_name = &text[tok.start..tok.end];
        let lower = fn_name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "if" | "for" | "while" | "switch" | "catch" | "return" | "function" | "lock"
        ) {
            continue;
        }
        let mut p = tok.end;
        while p < bytes.len() && bytes[p].is_ascii_whitespace() {
            p += 1;
        }
        if bytes.get(p) != Some(&b'(') {
            continue;
        }
        let args = split_call_arguments(text, p + 1);
        if args.is_empty() {
            continue;
        }

        let recv = dotted_prefix_before(text, tok.start);
        let param_names: Option<Vec<String>> = if let Some(r) = recv {
            let root = r.split('.').next().unwrap_or(r);
            if r.eq_ignore_ascii_case("super") {
                find_parent_cfc(parsed, workspace_cfcs)
                    .and_then(|parent| find_function_in_chain(workspace_cfcs, parent, fn_name))
                    .map(|(_, f)| f.params.iter().map(|p| p.name.clone()).collect())
            } else if r.eq_ignore_ascii_case("this") || r.eq_ignore_ascii_case("variables") {
                find_self_or_parent_function(parsed, workspace_cfcs, fn_name)
                    .map(|(_, f)| f.params.iter().map(|p| p.name.clone()).collect())
            } else if let Some(cfc) = resolve_var_cfc(parsed, root, workspace_cfcs) {
                find_function_in_chain(workspace_cfcs, cfc, fn_name)
                    .map(|(_, f)| f.params.iter().map(|p| p.name.clone()).collect())
            } else {
                cat.get_member_functions(fn_name)
                    .first()
                    .map(|e| e.params.iter().skip(1).map(|p| p.name.clone()).collect())
            }
        } else if let Some(f) = parsed.find_function(fn_name) {
            Some(f.params.iter().map(|p| p.name.clone()).collect())
        } else {
            cat.get_function(fn_name)
                .map(|e| e.params.iter().map(|p| p.name.clone()).collect())
        };

        let Some(names) = param_names else { continue };
        for (idx, (arg_start, arg_end)) in args.into_iter().enumerate() {
            let Some(param_name) = names.get(idx) else { break };
            let arg_text = text[arg_start..arg_end].trim();
            if arg_text.is_empty() || is_named_argument(arg_text) {
                continue;
            }
            // Don't repeat if arg already matches param name (`foo(name)` or `foo(obj.name)`)
            if arg_text.eq_ignore_ascii_case(param_name)
                || arg_text
                    .rsplit('.')
                    .next()
                    .is_some_and(|tail| tail.eq_ignore_ascii_case(param_name))
            {
                continue;
            }
            let lead_ws = text[arg_start..arg_end].len() - text[arg_start..arg_end].trim_start().len();
            let pos = lines.pos_at(text, arg_start + lead_ws);
            hints.push(InlayHintEntry {
                position: pos,
                label: format!("{param_name}:"),
                is_parameter: true,
                tooltip: None,
            });
        }
    }

    hints
}

fn split_call_arguments(text: &str, open_paren_after: usize) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut i = open_paren_after;
    let mut arg_start = i;
    let mut paren = 1i32;
    let mut bracket = 0i32;
    let mut brace = 0i32;
    let mut out = Vec::new();

    while i < bytes.len() && paren > 0 {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            let q = b;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == q {
                    if bytes.get(i + 1) == Some(&q) {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += text[i..].chars().next().map_or(1, char::len_utf8);
            }
            continue;
        }
        match b {
            b'(' => paren += 1,
            b')' => {
                paren -= 1;
                if paren == 0 {
                    if i > arg_start && !text[arg_start..i].trim().is_empty() {
                        out.push((arg_start, i));
                    }
                    break;
                }
            }
            b'[' => bracket += 1,
            b']' => bracket -= 1,
            b'{' => brace += 1,
            b'}' => brace -= 1,
            b',' if paren == 1 && bracket == 0 && brace == 0 => {
                out.push((arg_start, i));
                arg_start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    if paren != 0 {
        return Vec::new();
    }
    out
}

fn is_named_argument(arg: &str) -> bool {
    let bytes = arg.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && is_ident_char(bytes[i]) {
        i += 1;
    }
    if i == 0 {
        return false;
    }
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    matches!(bytes.get(i), Some(b'=' | b':')) && bytes.get(i + 1) != Some(&b'=')
}

// ---------------------------------------------------------------------------
// Go to Definition & Document Links
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct DefinitionTarget {
    pub path: String,
    pub span: TextSpan,
}

pub fn find_definition(
    doc_path: &str,
    text: &str,
    parsed: &ParsedFile,
    pos: TextPos,
    workspace_cfcs: &[WorkspaceCfc],
    resolve_relative: impl Fn(&str) -> Option<String>,
) -> Vec<DefinitionTarget> {
    let lines = LineIndex::new(text);
    let offset = lines.byte_at(text, pos);

    // 1. Explicit file references (`extends`, `implements`, `new`, `createObject`, `cfinclude`)
    for r in &parsed.references {
        if offset >= r.start && offset <= r.end {
            match r.kind {
                ReferenceKind::Include => {
                    if let Some(abs) = resolve_relative(&r.target) {
                        return vec![DefinitionTarget {
                            path: abs,
                            span: TextSpan::default(),
                        }];
                    }
                }
                ReferenceKind::Extends
                | ReferenceKind::Implements
                | ReferenceKind::ComponentNew
                | ReferenceKind::CreateObject => {
                    if let Some(cfc) = find_cfc_by_dotted(workspace_cfcs, &r.target) {
                        let span = cfc
                            .parsed
                            .component
                            .as_ref()
                            .map(|c| c.header_span)
                            .unwrap_or_default();
                        return vec![DefinitionTarget {
                            path: cfc.abs_path.clone(),
                            span,
                        }];
                    }
                }
            }
        }
    }

    let Some((ws, _, word)) = word_span_at(text, offset) else {
        return Vec::new();
    };

    // 2. Dotted receiver (`svc.method()`, `this.method()`, or `super.method()`)
    if let Some(recv) = dotted_prefix_before(text, ws) {
        if recv.eq_ignore_ascii_case("super")
            && let Some(parent) = find_parent_cfc(parsed, workspace_cfcs)
        {
            if let Some((owner, f)) = find_function_in_chain(workspace_cfcs, parent, word) {
                return vec![DefinitionTarget {
                    path: owner.abs_path.clone(),
                    span: f.name_span,
                }];
            }
            if let Some((owner, p)) = find_property_in_chain(workspace_cfcs, parent, word) {
                return vec![DefinitionTarget {
                    path: owner.abs_path.clone(),
                    span: p.name_span,
                }];
            }
        }
        if recv.eq_ignore_ascii_case("this") || recv.eq_ignore_ascii_case("variables") {
            if let Some(f) = parsed.find_function(word) {
                return vec![DefinitionTarget {
                    path: doc_path.to_owned(),
                    span: f.name_span,
                }];
            }
            if let Some(p) = parsed.find_property(word) {
                return vec![DefinitionTarget {
                    path: doc_path.to_owned(),
                    span: p.name_span,
                }];
            }
            if let Some(parent) = find_parent_cfc(parsed, workspace_cfcs) {
                if let Some((owner, f)) = find_function_in_chain(workspace_cfcs, parent, word) {
                    return vec![DefinitionTarget {
                        path: owner.abs_path.clone(),
                        span: f.name_span,
                    }];
                }
                if let Some((owner, p)) = find_property_in_chain(workspace_cfcs, parent, word) {
                    return vec![DefinitionTarget {
                        path: owner.abs_path.clone(),
                        span: p.name_span,
                    }];
                }
            }
        }
        let root = recv.split('.').next().unwrap_or(recv);
        if let Some(cfc) = resolve_var_cfc(parsed, root, workspace_cfcs) {
            if let Some((owner, f)) = find_function_in_chain(workspace_cfcs, cfc, word) {
                return vec![DefinitionTarget {
                    path: owner.abs_path.clone(),
                    span: f.name_span,
                }];
            }
            if let Some((owner, p)) = find_property_in_chain(workspace_cfcs, cfc, word) {
                return vec![DefinitionTarget {
                    path: owner.abs_path.clone(),
                    span: p.name_span,
                }];
            }
        }
    }

    // 3. Local function, property, parameter, or variable
    if let Some(f) = parsed.find_function(word) {
        return vec![DefinitionTarget {
            path: doc_path.to_owned(),
            span: lines.span_at(text, f.name_start, f.name_end),
        }];
    }
    if let Some(p) = parsed.find_property(word) {
        return vec![DefinitionTarget {
            path: doc_path.to_owned(),
            span: lines.span_at(text, p.name_start, p.name_end),
        }];
    }
    for f in &parsed.functions {
        if offset >= f.start && offset <= f.end {
            for param in &f.params {
                if param.name.eq_ignore_ascii_case(word) {
                    return vec![DefinitionTarget {
                        path: doc_path.to_owned(),
                        span: lines.span_at(text, param.start, param.end),
                    }];
                }
            }
        }
    }
    if let Some(v) = parsed.find_variable(word) {
        return vec![DefinitionTarget {
            path: doc_path.to_owned(),
            span: lines.span_at(text, v.start, v.end),
        }];
    }

    Vec::new()
}

pub fn document_links(
    text: &str,
    parsed: &ParsedFile,
    workspace_cfcs: &[WorkspaceCfc],
    resolve_relative: impl Fn(&str) -> Option<String>,
) -> Vec<(TextSpan, String)> {
    let lines = LineIndex::new(text);
    let mut links = Vec::new();
    for r in &parsed.references {
        let target_path = match r.kind {
            ReferenceKind::Include => resolve_relative(&r.target),
            ReferenceKind::Extends
            | ReferenceKind::Implements
            | ReferenceKind::ComponentNew
            | ReferenceKind::CreateObject => {
                find_cfc_by_dotted(workspace_cfcs, &r.target).map(|c| c.abs_path.clone())
            }
        };
        if let Some(abs) = target_path {
            links.push((lines.span_at(text, r.start, r.end), format!("file://{abs}")));
        }
    }
    links
}

/// Collects `start` and its `extends` ancestor chain, guarded against inheritance cycles.
pub fn collect_cfc_chain<'a>(
    workspace_cfcs: &'a [WorkspaceCfc],
    start: &'a WorkspaceCfc,
) -> Vec<&'a WorkspaceCfc> {
    let mut chain = Vec::new();
    let mut visited = HashSet::new();
    let mut current = Some(start);
    while let Some(cfc) = current {
        let key = cfc.dotted_path.to_ascii_lowercase();
        if !visited.insert(key) || chain.len() >= 16 {
            break;
        }
        chain.push(cfc);
        current = cfc
            .parsed
            .component
            .as_ref()
            .and_then(|c| c.extends.as_deref())
            .and_then(|ext| find_cfc_by_dotted(workspace_cfcs, ext));
    }
    chain
}

pub fn find_parent_cfc<'a>(
    parsed: &ParsedFile,
    workspace_cfcs: &'a [WorkspaceCfc],
) -> Option<&'a WorkspaceCfc> {
    let ext = parsed.component.as_ref()?.extends.as_deref()?;
    find_cfc_by_dotted(workspace_cfcs, ext)
}

pub fn find_function_in_chain<'a>(
    workspace_cfcs: &'a [WorkspaceCfc],
    start: &'a WorkspaceCfc,
    fn_name: &str,
) -> Option<(&'a WorkspaceCfc, &'a FunctionDef)> {
    for cfc in collect_cfc_chain(workspace_cfcs, start) {
        if let Some(f) = cfc.parsed.find_function(fn_name) {
            return Some((cfc, f));
        }
    }
    None
}

pub fn find_property_in_chain<'a>(
    workspace_cfcs: &'a [WorkspaceCfc],
    start: &'a WorkspaceCfc,
    prop_name: &str,
) -> Option<(&'a WorkspaceCfc, &'a PropertyDef)> {
    for cfc in collect_cfc_chain(workspace_cfcs, start) {
        if let Some(p) = cfc.parsed.find_property(prop_name) {
            return Some((cfc, p));
        }
    }
    None
}

fn find_self_or_parent_function<'a>(
    parsed: &'a ParsedFile,
    workspace_cfcs: &'a [WorkspaceCfc],
    fn_name: &str,
) -> Option<(Option<&'a str>, &'a FunctionDef)> {
    if let Some(f) = parsed.find_function(fn_name) {
        return Some((None, f));
    }
    let parent = find_parent_cfc(parsed, workspace_cfcs)?;
    let (owner, f) = find_function_in_chain(workspace_cfcs, parent, fn_name)?;
    Some((Some(owner.dotted_path.as_str()), f))
}

fn find_self_or_parent_property<'a>(
    parsed: &'a ParsedFile,
    workspace_cfcs: &'a [WorkspaceCfc],
    prop_name: &str,
) -> Option<&'a PropertyDef> {
    if let Some(p) = parsed.find_property(prop_name) {
        return Some(p);
    }
    let parent = find_parent_cfc(parsed, workspace_cfcs)?;
    find_property_in_chain(workspace_cfcs, parent, prop_name).map(|(_, p)| p)
}

pub fn resolve_var_cfc<'a>(
    parsed: &ParsedFile,
    var_name: &str,
    workspace_cfcs: &'a [WorkspaceCfc],
) -> Option<&'a WorkspaceCfc> {
    if let Some(cfc_type) = parsed.resolve_var_type(var_name) {
        return find_cfc_by_dotted(workspace_cfcs, cfc_type);
    }
    let v = parsed.find_variable(var_name)?;
    let (recv, method) = v.call_rhs.as_ref()?;
    let recv_cfc = if recv.eq_ignore_ascii_case("this") || recv.eq_ignore_ascii_case("variables") {
        let f = parsed.find_function(method)?;
        return if DATA_TYPES.contains(&f.return_type.to_ascii_lowercase().as_str()) {
            None
        } else {
            find_cfc_by_dotted(workspace_cfcs, &f.return_type)
        };
    } else if recv.eq_ignore_ascii_case("super") {
        find_parent_cfc(parsed, workspace_cfcs)?
    } else if let Some(direct) = parsed
        .resolve_var_type(recv)
        .and_then(|t| find_cfc_by_dotted(workspace_cfcs, t))
    {
        direct
    } else {
        find_cfc_by_dotted(workspace_cfcs, recv)?
    };
    let (_, f) = find_function_in_chain(workspace_cfcs, recv_cfc, method)?;
    if DATA_TYPES.contains(&f.return_type.to_ascii_lowercase().as_str()) {
        None
    } else {
        find_cfc_by_dotted(workspace_cfcs, &f.return_type)
    }
}

fn format_property_markdown(p: &PropertyDef) -> String {
    let mut md = format!("```cfml\nproperty {} {}\n```", p.prop_type, p.name);
    if let Some(h) = &p.hint {
        md.push_str(&format!("\n\n{h}"));
    }
    md
}

fn property_completion(p: &PropertyDef) -> CompletionCandidate {
    CompletionCandidate {
        label: p.name.clone(),
        detail: Some(p.prop_type.clone()),
        kind: CfcCompletionKind::Property,
        insert_text: p.name.clone(),
        snippet: false,
        documentation: p.hint.clone(),
        sort_text: Some(format!("0_{}", p.name)),
    }
}

fn push_chain_members(
    workspace_cfcs: &[WorkspaceCfc],
    start: &WorkspaceCfc,
    public_only: bool,
    items: &mut Vec<CompletionCandidate>,
) {
    let mut seen = HashSet::new();
    for cfc in collect_cfc_chain(workspace_cfcs, start) {
        for f in &cfc.parsed.functions {
            if public_only && f.access != "public" && f.access != "remote" {
                continue;
            }
            if seen.insert(format!("fn:{}", f.name.to_ascii_lowercase())) {
                items.push(user_fn_completion(f));
            }
        }
        for p in &cfc.parsed.properties {
            if seen.insert(format!("prop:{}", p.name.to_ascii_lowercase())) {
                items.push(property_completion(p));
            }
        }
    }
}

pub fn find_cfc_by_dotted<'a>(cfcs: &'a [WorkspaceCfc], dotted: &str) -> Option<&'a WorkspaceCfc> {
    let needle = dotted.trim().to_ascii_lowercase();
    cfcs.iter()
        .find(|c| c.dotted_path.to_ascii_lowercase() == needle)
        .or_else(|| {
            let short = needle.rsplit('.').next().unwrap_or(&needle);
            cfcs.iter().find(|c| {
                c.dotted_path
                    .rsplit('.')
                    .next()
                    .is_some_and(|seg| seg.eq_ignore_ascii_case(short))
            })
        })
}

// ---------------------------------------------------------------------------
// Colors
// ---------------------------------------------------------------------------

pub fn find_colors(text: &str, lex: &LexResult) -> Vec<ColorMatch> {
    let lines = LineIndex::new(text);
    let mut out = Vec::new();
    for r in &lex.embedded_regions {
        if r.language == crate::lexer::EmbeddedLang::Css {
            scan_hex_colors(text, r.start, r.end, &lines, &mut out);
        }
    }
    for tag in &lex.tags {
        for attr in &tag.attributes {
            if attr.name.eq_ignore_ascii_case("style")
                && let (Some(vs), Some(ve)) = (attr.value_start, attr.value_end)
            {
                scan_hex_colors(text, vs, ve, &lines, &mut out);
            }
        }
    }
    out
}

fn scan_hex_colors(
    text: &str,
    start: usize,
    end: usize,
    lines: &LineIndex,
    out: &mut Vec<ColorMatch>,
) {
    let bytes = text.as_bytes();
    let mut i = start;
    while i < end {
        if bytes[i] == b'#' {
            let mut j = i + 1;
            while j < end && bytes[j].is_ascii_hexdigit() {
                j += 1;
            }
            let len = j - (i + 1);
            if matches!(len, 3 | 4 | 6 | 8)
                && let Some((r, g, b, a)) = parse_hex_color(&text[i + 1..j])
            {
                out.push(ColorMatch {
                    span: lines.span_at(text, i, j),
                    red: r,
                    green: g,
                    blue: b,
                    alpha: a,
                });
            }
            i = j;
        } else {
            i += 1;
        }
    }
}

fn parse_hex_color(hex: &str) -> Option<(f32, f32, f32, f32)> {
    let byte = |s: &str| u8::from_str_radix(s, 16).ok();
    match hex.len() {
        3 | 4 => {
            let mut cs = hex.chars();
            let r = u8::from_str_radix(&format!("{0}{0}", cs.next()?), 16).ok()?;
            let g = u8::from_str_radix(&format!("{0}{0}", cs.next()?), 16).ok()?;
            let b = u8::from_str_radix(&format!("{0}{0}", cs.next()?), 16).ok()?;
            let a = cs
                .next()
                .and_then(|c| u8::from_str_radix(&format!("{c}{c}"), 16).ok())
                .unwrap_or(255);
            Some((
                f32::from(r) / 255.0,
                f32::from(g) / 255.0,
                f32::from(b) / 255.0,
                f32::from(a) / 255.0,
            ))
        }
        6 | 8 => {
            let r = byte(&hex[0..2])?;
            let g = byte(&hex[2..4])?;
            let b = byte(&hex[4..6])?;
            let a = if hex.len() == 8 {
                byte(&hex[6..8])?
            } else {
                255
            };
            Some((
                f32::from(r) / 255.0,
                f32::from(g) / 255.0,
                f32::from(b) / 255.0,
                f32::from(a) / 255.0,
            ))
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Diagnostics
// ---------------------------------------------------------------------------

/// Options that steer the structural diagnostics (see [`diagnostics_with_options`]).
#[derive(Debug, Clone)]
pub struct DiagnosticOptions {
    /// `*` globs, matched case-insensitively against the tag name, that mark a tag as a custom
    /// tag. A matching tag is never reported as unclosed, even when CFDocs documents a tag with
    /// that name.
    pub custom_tag_patterns: Vec<String>,
    /// Also report `cf…` names that are neither documented nor matched by
    /// [`Self::custom_tag_patterns`] — that is how a typo like `<cfquerry>` gets caught.
    pub report_unknown_cf_tags: bool,
}

impl Default for DiagnosticOptions {
    fn default() -> Self {
        Self {
            // The `cf_` / `CF_DO_` naming used by the custom tags in this project.
            custom_tag_patterns: parse_tag_patterns(DEFAULT_CUSTOM_TAG_PATTERNS),
            report_unknown_cf_tags: false,
        }
    }
}

/// Default value of the `customTagPatterns` setting.
pub const DEFAULT_CUSTOM_TAG_PATTERNS: &str = "cf_*";

/// Splits a `customTagPatterns` setting into individual globs.
pub fn parse_tag_patterns(raw: &str) -> Vec<String> {
    raw.split([',', ';', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Case-insensitive glob match: `*` runs of any characters, `?` exactly one character.
pub fn glob_match(pattern: &str, value: &str) -> bool {
    let p: Vec<char> = pattern.to_ascii_lowercase().chars().collect();
    let v: Vec<char> = value.to_ascii_lowercase().chars().collect();
    let (mut pi, mut vi) = (0usize, 0usize);
    let mut star: Option<usize> = None;
    let mut mark = 0usize;
    while vi < v.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == v[vi]) {
            pi += 1;
            vi += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = vi;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            vi = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Structural diagnostics with the default [`DiagnosticOptions`].
pub fn diagnostics(text: &str, lex: &LexResult, engine: CfmlEngine) -> Vec<DiagnosticEntry> {
    diagnostics_with_options(text, lex, engine, &DiagnosticOptions::default())
}

/// Unclosed / unexpected / discouraged tags, plus optionally unknown ones.
///
/// A `cf…` name that CFDocs does not document is a custom tag: CFML allows it to be called with
/// no end tag at all, so it is never tracked on the stack and never reported. `custom_tag_patterns`
/// extends that exemption to documented names, and `report_unknown_cf_tags` turns the same
/// classification around to flag typos instead.
pub fn diagnostics_with_options(
    text: &str,
    lex: &LexResult,
    engine: CfmlEngine,
    opts: &DiagnosticOptions,
) -> Vec<DiagnosticEntry> {
    let lines = LineIndex::new(text);
    let mut out = Vec::new();
    let cat = catalog();
    let mut stack: Vec<&crate::lexer::ParsedTag> = Vec::new();

    for tag in &lex.tags {
        if !tag.is_cf_tag {
            continue;
        }
        let lower = tag.name.to_ascii_lowercase();
        let known = cat.get_tag(&lower).is_some();
        let listed = opts
            .custom_tag_patterns
            .iter()
            .any(|p| glob_match(p, &lower));

        if !known {
            if opts.report_unknown_cf_tags && !listed {
                out.push(DiagnosticEntry {
                    span: lines.span_at(text, tag.name_start, tag.name_end),
                    message: if tag.is_closing {
                        format!("Unknown closing tag `</{}>`", tag.name)
                    } else {
                        format!("Unknown CFML tag `<{}>`", tag.name)
                    },
                    is_error: false,
                    code: "cfml-unknown-tag",
                });
            }
            continue;
        }
        if listed {
            continue;
        }

        if tag.is_closing {
            if let Some(pos) = stack
                .iter()
                .rposition(|open| open.name.eq_ignore_ascii_case(&lower))
            {
                // Anything between pos+1..stack.len() was unclosed
                while stack.len() > pos + 1 {
                    let unclosed = stack.pop().expect("len checked");
                    if OPTIONAL_CLOSING_CFML_TAGS.contains(&unclosed.name.to_ascii_lowercase().as_str())
                    {
                        continue;
                    }
                    out.push(DiagnosticEntry {
                        span: lines.span_at(text, unclosed.name_start, unclosed.name_end),
                        message: format!("Unclosed `<{}>` tag", unclosed.name),
                        is_error: true,
                        code: "cfml-unclosed-tag",
                    });
                }
                stack.pop();
            } else {
                out.push(DiagnosticEntry {
                    span: lines.span_at(text, tag.name_start, tag.name_end),
                    message: format!("Unexpected closing tag `</{}>`", tag.name),
                    is_error: true,
                    code: "cfml-unexpected-close-tag",
                });
            }
            continue;
        }

        if let Some(entry) = cat.get_tag(&lower)
            && entry.supports_engine(engine)
            && !entry.discouraged.is_empty()
        {
            out.push(DiagnosticEntry {
                span: lines.span_at(text, tag.name_start, tag.name_end),
                message: format!("`<{}>` is discouraged: {}", tag.name, entry.discouraged),
                is_error: false,
                code: "cfml-discouraged-tag",
            });
        }

        if !tag.self_closing && !HTML_VOID_TAGS.contains(&lower.as_str()) {
            stack.push(tag);
        }
    }

    for unclosed in stack {
        // `<cfhttp>` / `<cfprocessingdirective>` may legitimately drop their end tag.
        if OPTIONAL_CLOSING_CFML_TAGS.contains(&unclosed.name.to_ascii_lowercase().as_str()) {
            continue;
        }
        out.push(DiagnosticEntry {
            span: lines.span_at(text, unclosed.name_start, unclosed.name_end),
            message: format!("Unclosed `<{}>` tag", unclosed.name),
            is_error: true,
            code: "cfml-unclosed-tag",
        });
    }

    out
}

// ---------------------------------------------------------------------------
// Command helpers
// ---------------------------------------------------------------------------

/// Finds the matching opening/closing tag position for `go-to-matching-tag`.
pub fn find_matching_tag(lex: &LexResult, byte_offset: usize) -> Option<usize> {
    let idx = lex
        .tags
        .iter()
        .position(|t| byte_offset >= t.start && byte_offset <= t.end)?;
    let target = &lex.tags[idx];
    if target.self_closing {
        return None;
    }
    let lower = target.name.to_ascii_lowercase();
    if !target.is_closing {
        let mut depth = 0usize;
        for t in &lex.tags[idx..] {
            if t.name.eq_ignore_ascii_case(&lower) && !t.self_closing {
                if !t.is_closing {
                    depth += 1;
                } else {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return Some(t.name_start);
                    }
                }
            }
        }
    } else {
        let mut depth = 0usize;
        for t in lex.tags[..=idx].iter().rev() {
            if t.name.eq_ignore_ascii_case(&lower) && !t.self_closing {
                if t.is_closing {
                    depth += 1;
                } else {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return Some(t.name_start);
                    }
                }
            }
        }
    }
    None
}

/// Computes a dotted CFC package path (`models.UserService`) from a file path.
pub fn path_to_cfc_package(project_root: &str, file_path: &str, webroot: &str) -> Option<String> {
    let root = project_root.trim_end_matches(['/', '\\']).replace('\\', "/");
    let norm_file = file_path.replace('\\', "/");
    let mut rel = norm_file
        .strip_prefix(&root)
        .unwrap_or(&norm_file)
        .trim_start_matches('/');
    let clean_webroot = webroot.trim().trim_matches(['/', '\\']).replace('\\', "/");
    if !clean_webroot.is_empty()
        && let Some(stripped) = rel.strip_prefix(&clean_webroot)
    {
        rel = stripped.trim_start_matches('/');
    }
    let without_ext = rel
        .strip_suffix(".cfc")
        .or_else(|| rel.strip_suffix(".CFC"))?;
    Some(without_ext.replace('/', "."))
}

/// Builds workspace CFC cache entries from `(abs_path, rel_path, text)` pairs.
pub fn build_workspace_cfc(
    project_root: &str,
    abs_path: &str,
    rel_path: &str,
    text: &str,
    webroot: &str,
) -> Option<WorkspaceCfc> {
    let dotted_path = path_to_cfc_package(project_root, abs_path, webroot)
        .unwrap_or_else(|| rel_path.trim_end_matches(".cfc").replace('/', "."));
    let lex_res = crate::lexer::lex(text, false);
    let parsed = crate::parser::parse(text, &lex_res);
    Some(WorkspaceCfc {
        abs_path: abs_path.to_owned(),
        rel_path: rel_path.to_owned(),
        dotted_path,
        parsed,
    })
}

/// Computes comment toggle edit `(span, new_text)` using `//` in script or `<!--- --->` in tag mode.
pub fn toggle_comment_edit(
    text: &str,
    lex: &LexResult,
    start_line: u32,
    end_line: u32,
) -> Option<(TextSpan, String)> {
    let lines = LineIndex::new(text);
    let start_byte = lines.byte_at(text, TextPos::new(start_line, 0));
    let in_script = lex.is_in_script(start_byte);

    let line_start = lines.byte_at(text, TextPos::new(start_line, 0));
    let line_end_pos_line = end_line as usize;
    let raw_lines: Vec<&str> = text.lines().collect();
    if start_line as usize >= raw_lines.len() {
        return None;
    }
    let last_line = line_end_pos_line.min(raw_lines.len() - 1);
    let end_col = raw_lines[last_line].encode_utf16().count() as u32;
    let span = TextSpan::new(TextPos::new(start_line, 0), TextPos::new(last_line as u32, end_col));
    let selected = &raw_lines[start_line as usize..=last_line];

    let _ = line_start;
    if in_script {
        let all_commented = selected
            .iter()
            .filter(|l| !l.trim().is_empty())
            .all(|l| l.trim_start().starts_with("//"));
        let new_lines: Vec<String> = selected
            .iter()
            .map(|l| {
                if l.trim().is_empty() {
                    (*l).to_owned()
                } else if all_commented {
                    let ws_len = l.len() - l.trim_start().len();
                    let rest = &l[ws_len..];
                    let stripped = rest.strip_prefix("// ").or_else(|| rest.strip_prefix("//")).unwrap_or(rest);
                    format!("{}{}", &l[..ws_len], stripped)
                } else {
                    let ws_len = l.len() - l.trim_start().len();
                    format!("{}// {}", &l[..ws_len], &l[ws_len..])
                }
            })
            .collect();
        Some((span, new_lines.join("\n")))
    } else {
        let joined = selected.join("\n");
        let trimmed = joined.trim();
        if trimmed.starts_with("<!---") && trimmed.ends_with("--->") {
            let lead = &joined[..joined.len() - joined.trim_start().len()];
            let inner = trimmed
                .strip_prefix("<!---")
                .unwrap_or(trimmed)
                .strip_suffix("--->")
                .unwrap_or(trimmed)
                .trim();
            Some((span, format!("{lead}{inner}")))
        } else {
            let lead = &joined[..joined.len() - joined.trim_start().len()];
            Some((span, format!("{lead}<!--- {} --->", joined.trim())))
        }
    }
}

/// Expanding selection ranges for `selection_ranges` provider.
pub fn selection_ranges(text: &str, lex: &LexResult, pos: TextPos) -> Vec<TextSpan> {
    let lines = LineIndex::new(text);
    let offset = lines.byte_at(text, pos);
    let mut ranges = Vec::new();

    if let Some((ws, we, _)) = word_span_at(text, offset) {
        ranges.push(lines.span_at(text, ws, we));
    }
    if let Some(s) = lex
        .string_ranges
        .iter()
        .find(|r| offset >= r.start && offset <= r.end)
    {
        ranges.push(lines.span_at(text, s.start, s.end));
    }
    for b in lex.brace_folds.iter().rev() {
        if offset >= b.start && offset <= b.end {
            ranges.push(lines.span_at(text, b.start, b.end));
        }
    }
    if !text.is_empty() {
        ranges.push(lines.span_at(text, 0, text.len()));
    }
    ranges
}

/// Simple lookup of `clif` JSON/YAML project config paths.
pub fn find_application_file_candidates(doc_path: &str, project_root: &str) -> Vec<String> {
    let root = project_root.trim_end_matches(['/', '\\']);
    let mut cur = doc_path
        .rsplit_once(['/', '\\'])
        .map(|(d, _)| d)
        .unwrap_or(root)
        .to_owned();
    let mut out = Vec::new();
    loop {
        let rel = cur
            .strip_prefix(root)
            .unwrap_or("")
            .trim_start_matches(['/', '\\']);
        if rel.is_empty() {
            out.push("Application.cfc".into());
            out.push("Application.cfm".into());
        } else {
            out.push(format!("{rel}/Application.cfc"));
            out.push(format!("{rel}/Application.cfm"));
        }
        if cur == root || cur.is_empty() {
            break;
        }
        match cur.rsplit_once(['/', '\\']) {
            Some((parent, _)) if parent.len() >= root.len() => cur = parent.to_owned(),
            _ => break,
        }
    }
    out
}

/// Generates a CFML DocBlock (`/** ... */` or `<!--- ... --->`) for the function, property,
/// or component at `line` if it does not already have a docblock.
pub fn build_docblock_for_line(
    text: &str,
    lex: &LexResult,
    parsed: &ParsedFile,
    line: u32,
) -> Option<(String, TextSpan, String)> {
    let lines = LineIndex::new(text);
    let raw_lines: Vec<&str> = text.lines().collect();
    let target_line = *raw_lines.get(line as usize)?;
    let indent: String = target_line
        .chars()
        .take_while(|c| c.is_whitespace())
        .collect();

    // Check functions on this line
    for f in &parsed.functions {
        if f.is_implicit {
            continue;
        }
        let f_line = lines.pos_at(text, f.start).line;
        let name_line = lines.pos_at(text, f.name_start).line;
        if line == f_line || line == name_line {
            let has_doc = lex
                .comments
                .iter()
                .any(|c| c.end <= f.start && text[c.end..f.start].trim().is_empty());
            if has_doc {
                return None;
            }
            let is_tag = !lex.is_in_script(f.start);
            let mut block = String::new();
            if is_tag {
                block.push_str(&format!("{indent}<!---\n{indent}  {}\n", f.name));
                for p in &f.params {
                    block.push_str(&format!("{indent}  @{} {}\n", p.name, p.param_type));
                }
                block.push_str(&format!("{indent}--->\n"));
            } else {
                block.push_str(&format!("{indent}/**\n{indent} * {}\n", f.name));
                for p in &f.params {
                    block.push_str(&format!("{indent} * @param {} {}\n", p.name, p.param_type));
                }
                if !f.return_type.is_empty() && !f.return_type.eq_ignore_ascii_case("void") {
                    block.push_str(&format!("{indent} * @return {}\n", f.return_type));
                }
                block.push_str(&format!("{indent} */\n"));
            }
            let insert_pos = TextPos::new(f_line, 0);
            return Some((
                format!("Generate DocBlock for `{}`", f.name),
                TextSpan::new(insert_pos, insert_pos),
                block,
            ));
        }
    }

    // Check properties on this line
    for p in &parsed.properties {
        let p_line = lines.pos_at(text, p.start).line;
        if line == p_line {
            let has_doc = lex
                .comments
                .iter()
                .any(|c| c.end <= p.start && text[c.end..p.start].trim().is_empty());
            if has_doc {
                return None;
            }
            let block = if lex.is_in_script(p.start) {
                format!("{indent}/**\n{indent} * {}\n{indent} */\n", p.name)
            } else {
                format!("{indent}<!--- {} --->\n", p.name)
            };
            let insert_pos = TextPos::new(p_line, 0);
            return Some((
                format!("Generate DocBlock for property `{}`", p.name),
                TextSpan::new(insert_pos, insert_pos),
                block,
            ));
        }
    }

    // Check component/interface header
    if let Some(comp) = &parsed.component {
        let c_line = lines.pos_at(text, comp.start).line;
        if line == c_line {
            let has_doc = lex
                .comments
                .iter()
                .any(|c| c.end <= comp.start && text[c.end..comp.start].trim().is_empty());
            if has_doc {
                return None;
            }
            let block = if lex.is_in_script(comp.start) {
                format!("{indent}/**\n{indent} * Component description.\n{indent} */\n")
            } else {
                format!("{indent}<!--- Component description. --->\n")
            };
            let insert_pos = TextPos::new(c_line, 0);
            return Some((
                "Generate DocBlock for component".into(),
                TextSpan::new(insert_pos, insert_pos),
                block,
            ));
        }
    }

    None
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CodeMapStats {
    pub total_files: usize,
    pub components: usize,
    pub interfaces: usize,
    pub templates: usize,
    pub scripts: usize,
    pub explicit_functions: usize,
    pub implicit_functions: usize,
    pub properties: usize,
}

pub fn compute_code_map_stats(
    workspace_cfcs: &[WorkspaceCfc],
    project_files: &[String],
) -> CodeMapStats {
    let mut stats = CodeMapStats {
        total_files: project_files.len(),
        ..Default::default()
    };
    for f in project_files {
        let lower = f.to_ascii_lowercase();
        if lower.ends_with(".cfm") || lower.ends_with(".cfml") {
            stats.templates += 1;
        } else if lower.ends_with(".cfs") {
            stats.scripts += 1;
        }
    }
    for cfc in workspace_cfcs {
        let is_iface = cfc
            .parsed
            .component
            .as_ref()
            .is_some_and(|c| c.kind == crate::parser::ComponentKind::Interface);
        if is_iface {
            stats.interfaces += 1;
        } else {
            stats.components += 1;
        }
        stats.properties += cfc.parsed.properties.len();
        for func in &cfc.parsed.functions {
            if func.is_implicit {
                stats.implicit_functions += 1;
            } else {
                stats.explicit_functions += 1;
            }
        }
    }
    stats
}
