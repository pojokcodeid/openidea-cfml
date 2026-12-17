//! CFML & CFScript semantic parser: extracts component/interface metadata,
//! properties (plus implicit accessors), functions, parameters, variables,
//! docblocks, and cross-file references (`extends`, `new`, `createObject`, `cfinclude`).

use crate::catalog::DATA_TYPES;
use crate::lexer::{LexResult, ParsedTag, is_ident_char, is_ident_start};
use crate::{LineIndex, TextSpan};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComponentKind {
    Component,
    Interface,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParamDef {
    pub name: String,
    pub param_type: String,
    pub required: bool,
    pub default_value: Option<String>,
    pub hint: Option<String>,
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FunctionDef {
    pub name: String,
    pub access: String,
    pub return_type: String,
    pub params: Vec<ParamDef>,
    pub hint: Option<String>,
    pub is_implicit: bool,
    pub is_static: bool,
    pub start: usize,
    pub end: usize,
    pub name_start: usize,
    pub name_end: usize,
    pub name_span: TextSpan,
}

impl FunctionDef {
    pub fn signature_label(&self) -> String {
        let params: Vec<String> = self
            .params
            .iter()
            .map(|p| {
                let mut s = if p.param_type.is_empty() || p.param_type.eq_ignore_ascii_case("any") {
                    p.name.clone()
                } else {
                    format!("{} {}", p.param_type, p.name)
                };
                if let Some(def) = &p.default_value {
                    s.push_str(&format!(" = {def}"));
                }
                if !p.required {
                    s = format!("[{s}]");
                }
                s
            })
            .collect();
        let ret = if self.return_type.is_empty() {
            "any"
        } else {
            &self.return_type
        };
        format!("{}({}): {}", self.name, params.join(", "), ret)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PropertyDef {
    pub name: String,
    pub prop_type: String,
    pub default_value: Option<String>,
    pub getter: bool,
    pub setter: bool,
    pub hint: Option<String>,
    pub start: usize,
    pub end: usize,
    pub name_start: usize,
    pub name_end: usize,
    pub name_span: TextSpan,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VarDef {
    pub name: String,
    pub scope: String,
    pub inferred_type: Option<String>,
    pub call_rhs: Option<(String, String)>,
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentDef {
    pub kind: ComponentKind,
    pub extends: Option<String>,
    pub extends_range: Option<(usize, usize)>,
    pub implements: Vec<String>,
    pub accessors: bool,
    pub persistent: bool,
    pub init_method: Option<String>,
    pub hint: Option<String>,
    pub start: usize,
    pub end: usize,
    pub header_start: usize,
    pub header_end: usize,
    pub header_span: TextSpan,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReferenceKind {
    Extends,
    Implements,
    ComponentNew,
    CreateObject,
    Include,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileReference {
    pub kind: ReferenceKind,
    pub target: String,
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Debug, Default)]
pub struct ParsedFile {
    pub is_script: bool,
    pub component: Option<ComponentDef>,
    pub properties: Vec<PropertyDef>,
    pub functions: Vec<FunctionDef>,
    pub variables: Vec<VarDef>,
    pub references: Vec<FileReference>,
}

impl ParsedFile {
    pub fn find_function(&self, name: &str) -> Option<&FunctionDef> {
        self.functions
            .iter()
            .find(|f| f.name.eq_ignore_ascii_case(name))
    }

    pub fn find_property(&self, name: &str) -> Option<&PropertyDef> {
        self.properties
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(name))
    }

    pub fn find_variable(&self, name: &str) -> Option<&VarDef> {
        self.variables
            .iter()
            .find(|v| v.name.eq_ignore_ascii_case(name))
    }

    /// Resolves the CFC type of an identifier (local var, property, or parameter).
    pub fn resolve_var_type(&self, name: &str) -> Option<&str> {
        if let Some(v) = self.find_variable(name)
            && let Some(t) = &v.inferred_type
        {
            return Some(t.as_str());
        }
        if let Some(p) = self.find_property(name)
            && !p.prop_type.is_empty()
            && !DATA_TYPES.contains(&p.prop_type.to_ascii_lowercase().as_str())
        {
            return Some(p.prop_type.as_str());
        }
        for f in &self.functions {
            for p in &f.params {
                if p.name.eq_ignore_ascii_case(name)
                    && !p.param_type.is_empty()
                    && !DATA_TYPES.contains(&p.param_type.to_ascii_lowercase().as_str())
                {
                    return Some(p.param_type.as_str());
                }
            }
        }
        None
    }
}

#[derive(Clone, Debug, Default)]
struct DocBlockMeta {
    hint: Option<String>,
    params: Vec<(String, String)>,
    returns: Option<String>,
}

pub fn parse(text: &str, lex: &LexResult) -> ParsedFile {
    let mut parsed = ParsedFile {
        is_script: lex.is_script_file,
        ..Default::default()
    };

    if lex.is_script_file {
        parse_script_block(text, 0, text.len(), lex, &mut parsed);
    } else {
        parse_tags(text, lex, &mut parsed);
        for sr in &lex.script_regions {
            parse_script_block(text, sr.start, sr.end, lex, &mut parsed);
        }
        for tag in &lex.tags {
            if tag.is_cf_tag && !tag.is_closing {
                let lower = tag.name.to_ascii_lowercase();
                if lower == "cfset" {
                    let inner_start = tag.name_end;
                    let inner_end = tag.end.saturating_sub(1);
                    if inner_end > inner_start {
                        extract_script_assignments_and_refs(
                            text,
                            inner_start,
                            inner_end,
                            &mut parsed,
                        );
                    }
                }
            }
        }
    }

    if let Some(comp) = &parsed.component
        && (comp.accessors || comp.persistent)
    {
        synthesize_accessors(&mut parsed);
    }

    let lines = LineIndex::new(text);
    if let Some(comp) = &mut parsed.component {
        comp.header_span = lines.span_at(text, comp.header_start, comp.header_end);
    }
    for prop in &mut parsed.properties {
        prop.name_span = lines.span_at(text, prop.name_start, prop.name_end);
    }
    for func in &mut parsed.functions {
        func.name_span = lines.span_at(text, func.name_start, func.name_end);
    }

    parsed
}

fn synthesize_accessors(parsed: &mut ParsedFile) {
    let existing: Vec<String> = parsed
        .functions
        .iter()
        .map(|f| f.name.to_ascii_lowercase())
        .collect();
    let mut added = Vec::new();
    for prop in &parsed.properties {
        let cap = capitalize_first(&prop.name);
        if prop.getter {
            let getter_name = format!("get{cap}");
            if !existing.contains(&getter_name.to_ascii_lowercase()) {
                added.push(FunctionDef {
                    name: getter_name,
                    access: "public".into(),
                    return_type: prop.prop_type.clone(),
                    params: Vec::new(),
                    hint: prop.hint.clone(),
                    is_implicit: true,
                    is_static: false,
                    start: prop.start,
                    end: prop.end,
                    name_start: prop.name_start,
                    name_end: prop.name_end,
                    name_span: TextSpan::default(),
                });
            }
        }
        if prop.setter {
            let setter_name = format!("set{cap}");
            if !existing.contains(&setter_name.to_ascii_lowercase()) {
                added.push(FunctionDef {
                    name: setter_name,
                    access: "public".into(),
                    return_type: "any".into(),
                    params: vec![ParamDef {
                        name: prop.name.clone(),
                        param_type: prop.prop_type.clone(),
                        required: true,
                        default_value: None,
                        hint: None,
                        start: prop.name_start,
                        end: prop.name_end,
                    }],
                    hint: prop.hint.clone(),
                    is_implicit: true,
                    is_static: false,
                    start: prop.start,
                    end: prop.end,
                    name_start: prop.name_start,
                    name_end: prop.name_end,
                    name_span: TextSpan::default(),
                });
            }
        }
    }
    parsed.functions.extend(added);
}

fn capitalize_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
    }
}

fn parse_tags(text: &str, lex: &LexResult, parsed: &mut ParsedFile) {
    let mut active_fn_idx: Option<usize> = None;

    for tag in &lex.tags {
        if !tag.is_cf_tag {
            continue;
        }
        let lower = tag.name.to_ascii_lowercase();
        if tag.is_closing {
            if lower == "cffunction" {
                if let Some(idx) = active_fn_idx.take()
                    && let Some(f) = parsed.functions.get_mut(idx)
                {
                    f.end = tag.end;
                }
            } else if (lower == "cfcomponent" || lower == "cfinterface")
                && let Some(comp) = &mut parsed.component
            {
                comp.end = tag.end;
            }
            continue;
        }

        match lower.as_str() {
            "cfcomponent" | "cfinterface" => {
                let kind = if lower == "cfinterface" {
                    ComponentKind::Interface
                } else {
                    ComponentKind::Component
                };
                let extends = tag_attr(tag, "extends").map(|(v, _, _)| v.to_owned());
                let extends_range = tag_attr(tag, "extends").map(|(_, s, e)| (s, e));
                if let Some((ext, s, e)) = tag_attr(tag, "extends") {
                    parsed.references.push(FileReference {
                        kind: ReferenceKind::Extends,
                        target: ext.to_owned(),
                        start: s,
                        end: e,
                    });
                }
                let implements = tag_attr(tag, "implements")
                    .map(|(v, s, e)| {
                        let list: Vec<String> = v
                            .split(',')
                            .map(|x| x.trim().to_owned())
                            .filter(|x| !x.is_empty())
                            .collect();
                        if list.len() == 1 {
                            parsed.references.push(FileReference {
                                kind: ReferenceKind::Implements,
                                target: list[0].clone(),
                                start: s,
                                end: e,
                            });
                        }
                        list
                    })
                    .unwrap_or_default();
                let accessors = tag_attr(tag, "accessors")
                    .is_some_and(|(v, _, _)| v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("yes"));
                let persistent = tag_attr(tag, "persistent")
                    .is_some_and(|(v, _, _)| v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("yes"));
                let init_method = tag_attr(tag, "initmethod").map(|(v, _, _)| v.to_owned());
                let hint = tag_attr(tag, "hint").map(|(v, _, _)| v.to_owned());

                parsed.component = Some(ComponentDef {
                    kind,
                    extends,
                    extends_range,
                    implements,
                    accessors,
                    persistent,
                    init_method,
                    hint,
                    start: tag.start,
                    end: text.len(),
                    header_start: tag.name_start,
                    header_end: tag.name_end,
                    header_span: TextSpan::default(),
                });
            }
            "cfproperty" => {
                if let Some((name, ns, ne)) = tag_attr(tag, "name") {
                    let prop_type = tag_attr(tag, "type")
                        .map(|(v, _, _)| v.to_owned())
                        .unwrap_or_else(|| "any".into());
                    let default_value = tag_attr(tag, "default").map(|(v, _, _)| v.to_owned());
                    let getter = tag_attr(tag, "getter")
                        .is_none_or(|(v, _, _)| !v.eq_ignore_ascii_case("false") && !v.eq_ignore_ascii_case("no"));
                    let setter = tag_attr(tag, "setter")
                        .is_none_or(|(v, _, _)| !v.eq_ignore_ascii_case("false") && !v.eq_ignore_ascii_case("no"));
                    let hint = tag_attr(tag, "hint").map(|(v, _, _)| v.to_owned());
                    parsed.properties.push(PropertyDef {
                        name: name.to_owned(),
                        prop_type,
                        default_value,
                        getter,
                        setter,
                        hint,
                        start: tag.start,
                        end: tag.end,
                        name_start: ns,
                        name_end: ne,
                        name_span: TextSpan::default(),
                    });
                }
            }
            "cffunction" => {
                if let Some((name, ns, ne)) = tag_attr(tag, "name") {
                    let access = tag_attr(tag, "access")
                        .map(|(v, _, _)| v.to_ascii_lowercase())
                        .unwrap_or_else(|| "public".into());
                    let return_type = tag_attr(tag, "returntype")
                        .map(|(v, _, _)| v.to_owned())
                        .unwrap_or_else(|| "any".into());
                    let hint = tag_attr(tag, "hint").map(|(v, _, _)| v.to_owned());
                    parsed.functions.push(FunctionDef {
                        name: name.to_owned(),
                        access,
                        return_type,
                        params: Vec::new(),
                        hint,
                        is_implicit: false,
                        is_static: false,
                        start: tag.start,
                        end: tag.end,
                        name_start: ns,
                        name_end: ne,
                        name_span: TextSpan::default(),
                    });
                    active_fn_idx = Some(parsed.functions.len() - 1);
                }
            }
            "cfargument" => {
                if let Some(idx) = active_fn_idx
                    && let Some((name, ns, ne)) = tag_attr(tag, "name")
                {
                    let param_type = tag_attr(tag, "type")
                        .map(|(v, _, _)| v.to_owned())
                        .unwrap_or_else(|| "any".into());
                    let required = tag_attr(tag, "required")
                        .is_some_and(|(v, _, _)| v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("yes"));
                    let default_value = tag_attr(tag, "default").map(|(v, _, _)| v.to_owned());
                    let hint = tag_attr(tag, "hint").map(|(v, _, _)| v.to_owned());
                    if let Some(f) = parsed.functions.get_mut(idx) {
                        f.params.push(ParamDef {
                            name: name.to_owned(),
                            param_type,
                            required,
                            default_value,
                            hint,
                            start: ns,
                            end: ne,
                        });
                    }
                }
            }
            "cfparam" => {
                if let Some((name, ns, ne)) = tag_attr(tag, "name") {
                    let inferred_type = tag_attr(tag, "type").map(|(v, _, _)| v.to_owned());
                    let (scope, var_name) = split_scope_name(name);
                    parsed.variables.push(VarDef {
                        name: var_name,
                        scope,
                        inferred_type,
                        call_rhs: None,
                        start: ns,
                        end: ne,
                    });
                }
            }
            "cfquery" => {
                if let Some((name, ns, ne)) = tag_attr(tag, "name") {
                    let (scope, var_name) = split_scope_name(name);
                    parsed.variables.push(VarDef {
                        name: var_name,
                        scope,
                        inferred_type: Some("query".into()),
                        call_rhs: None,
                        start: ns,
                        end: ne,
                    });
                }
            }
            "cfobject" => {
                if let Some((comp, cs, ce)) = tag_attr(tag, "component") {
                    parsed.references.push(FileReference {
                        kind: ReferenceKind::CreateObject,
                        target: comp.to_owned(),
                        start: cs,
                        end: ce,
                    });
                    if let Some((name, ns, ne)) = tag_attr(tag, "name") {
                        let (scope, var_name) = split_scope_name(name);
                        parsed.variables.push(VarDef {
                            name: var_name,
                            scope,
                            inferred_type: Some(comp.to_owned()),
                            call_rhs: None,
                            start: ns,
                            end: ne,
                        });
                    }
                }
            }
            "cfinvoke" => {
                if let Some((comp, cs, ce)) = tag_attr(tag, "component") {
                    parsed.references.push(FileReference {
                        kind: ReferenceKind::CreateObject,
                        target: comp.to_owned(),
                        start: cs,
                        end: ce,
                    });
                    if let (Some((ret_var, ns, ne)), Some((method, _, _))) =
                        (tag_attr(tag, "returnvariable"), tag_attr(tag, "method"))
                    {
                        let (scope, var_name) = split_scope_name(ret_var);
                        parsed.variables.push(VarDef {
                            name: var_name,
                            scope,
                            inferred_type: None,
                            call_rhs: Some((comp.to_owned(), method.to_owned())),
                            start: ns,
                            end: ne,
                        });
                    }
                }
            }
            "cfinclude" | "cfmodule" => {
                if let Some((tmpl, s, e)) = tag_attr(tag, "template") {
                    parsed.references.push(FileReference {
                        kind: ReferenceKind::Include,
                        target: tmpl.to_owned(),
                        start: s,
                        end: e,
                    });
                }
            }
            _ => {}
        }
    }
}

fn tag_attr<'a>(tag: &'a ParsedTag, attr_name: &str) -> Option<(&'a str, usize, usize)> {
    tag.attributes.iter().find_map(|a| {
        if a.name.eq_ignore_ascii_case(attr_name) {
            let val = a.value.as_deref()?;
            let s = a.value_start?;
            let e = a.value_end?;
            Some((val, s, e))
        } else {
            None
        }
    })
}

fn split_scope_name(raw: &str) -> (String, String) {
    if let Some((scope, rest)) = raw.split_once('.') {
        (scope.to_ascii_lowercase(), rest.to_owned())
    } else {
        ("variables".into(), raw.to_owned())
    }
}

#[derive(Clone, Debug)]
struct ScriptTok {
    start: usize,
    end: usize,
    kind: ScriptTokKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScriptTokKind {
    Word,
    Str,
    Punct(u8),
}

fn tokenize_script_for_parse(text: &str, start: usize, end: usize) -> Vec<ScriptTok> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = start;
    while i < end {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
        } else if bytes[i..end].starts_with(b"//") {
            i = text[i..end].find('\n').map_or(end, |n| i + n + 1);
        } else if bytes[i..end].starts_with(b"/*") {
            i = text[i + 2..end].find("*/").map_or(end, |n| i + 2 + n + 2);
        } else if b == b'"' || b == b'\'' {
            let s_end = scan_string_bounded(text, i, end);
            out.push(ScriptTok {
                start: i,
                end: s_end,
                kind: ScriptTokKind::Str,
            });
            i = s_end;
        } else if is_ident_start(b) {
            let ws = i;
            while i < end && is_ident_char(bytes[i]) {
                i += 1;
            }
            out.push(ScriptTok {
                start: ws,
                end: i,
                kind: ScriptTokKind::Word,
            });
        } else if b"(){}[];,=.@:".contains(&b) {
            out.push(ScriptTok {
                start: i,
                end: i + 1,
                kind: ScriptTokKind::Punct(b),
            });
            i += 1;
        } else {
            i += text[i..].chars().next().map_or(1, char::len_utf8);
        }
    }
    out
}

fn scan_string_bounded(text: &str, open: usize, limit: usize) -> usize {
    let bytes = text.as_bytes();
    let q = bytes[open];
    let mut i = open + 1;
    while i < limit {
        if bytes[i] == q {
            if i + 1 < limit && bytes[i + 1] == q {
                i += 2;
                continue;
            }
            return i + 1;
        }
        i += text[i..].chars().next().map_or(1, char::len_utf8);
    }
    limit
}

fn unquote(text: &str, tok: &ScriptTok) -> String {
    let raw = &text[tok.start..tok.end];
    if raw.len() >= 2
        && ((raw.starts_with('"') && raw.ends_with('"'))
            || (raw.starts_with('\'') && raw.ends_with('\'')))
    {
        raw[1..raw.len() - 1].to_owned()
    } else {
        raw.to_owned()
    }
}

fn parse_script_block(
    text: &str,
    start: usize,
    end: usize,
    lex: &LexResult,
    parsed: &mut ParsedFile,
) {
    let toks = tokenize_script_for_parse(text, start, end);
    let mut brace_depth = 0i32;
    let mut comp_depth: Option<i32> = None;
    let mut i = 0usize;

    while i < toks.len() {
        let tok = &toks[i];
        match tok.kind {
            ScriptTokKind::Punct(b'{') => {
                brace_depth += 1;
                i += 1;
            }
            ScriptTokKind::Punct(b'}') => {
                if let Some(cd) = comp_depth
                    && brace_depth == cd
                {
                    if let Some(comp) = &mut parsed.component {
                        comp.end = tok.end;
                    }
                    comp_depth = None;
                }
                brace_depth = (brace_depth - 1).max(0);
                i += 1;
            }
            ScriptTokKind::Word => {
                let w = &text[tok.start..tok.end];
                if parsed.component.is_none()
                    && brace_depth == 0
                    && (w.eq_ignore_ascii_case("component") || w.eq_ignore_ascii_case("interface"))
                {
                    let kind = if w.eq_ignore_ascii_case("interface") {
                        ComponentKind::Interface
                    } else {
                        ComponentKind::Component
                    };
                    let doc = preceding_docblock(text, lex, tok.start);
                    let mut extends = None;
                    let mut extends_range = None;
                    let mut implements = Vec::new();
                    let mut accessors = false;
                    let mut persistent = false;
                    let mut init_method = None;
                    let mut hint = doc.hint;

                    let mut j = i + 1;
                    while j < toks.len() && toks[j].kind != ScriptTokKind::Punct(b'{') {
                        if toks[j].kind == ScriptTokKind::Word {
                            let attr = &text[toks[j].start..toks[j].end];
                            if toks.get(j + 1).is_some_and(|t| t.kind == ScriptTokKind::Punct(b'='))
                                && let Some(val_tok) = toks.get(j + 2)
                            {
                                let val = unquote(text, val_tok);
                                let vs = if val_tok.kind == ScriptTokKind::Str {
                                    val_tok.start + 1
                                } else {
                                    val_tok.start
                                };
                                let ve = if val_tok.kind == ScriptTokKind::Str {
                                    val_tok.end.saturating_sub(1)
                                } else {
                                    val_tok.end
                                };
                                if attr.eq_ignore_ascii_case("extends") {
                                    extends = Some(val.clone());
                                    extends_range = Some((vs, ve));
                                    parsed.references.push(FileReference {
                                        kind: ReferenceKind::Extends,
                                        target: val,
                                        start: vs,
                                        end: ve,
                                    });
                                } else if attr.eq_ignore_ascii_case("implements") {
                                    implements = val
                                        .split(',')
                                        .map(|s| s.trim().to_owned())
                                        .filter(|s| !s.is_empty())
                                        .collect();
                                } else if attr.eq_ignore_ascii_case("accessors") {
                                    accessors = val.eq_ignore_ascii_case("true") || val.eq_ignore_ascii_case("yes");
                                } else if attr.eq_ignore_ascii_case("persistent") {
                                    persistent = val.eq_ignore_ascii_case("true") || val.eq_ignore_ascii_case("yes");
                                } else if attr.eq_ignore_ascii_case("initmethod") {
                                    init_method = Some(val);
                                } else if attr.eq_ignore_ascii_case("hint") {
                                    hint = Some(val);
                                }
                                j += 3;
                                continue;
                            } else if attr.eq_ignore_ascii_case("accessors") {
                                accessors = true;
                            } else if attr.eq_ignore_ascii_case("persistent") {
                                persistent = true;
                            }
                        }
                        j += 1;
                    }
                    if j < toks.len() && toks[j].kind == ScriptTokKind::Punct(b'{') {
                        brace_depth += 1;
                        comp_depth = Some(brace_depth);
                        j += 1;
                    }
                    parsed.component = Some(ComponentDef {
                        kind,
                        extends,
                        extends_range,
                        implements,
                        accessors,
                        persistent,
                        init_method,
                        hint,
                        start: tok.start,
                        end: end,
                        header_start: tok.start,
                        header_end: tok.end,
                        header_span: TextSpan::default(),
                    });
                    i = j;
                    continue;
                }

                // Property declaration at component level
                if w.eq_ignore_ascii_case("property")
                    && brace_depth <= comp_depth.unwrap_or(0)
                {
                    if let Some((prop, next_i)) = parse_script_property(text, lex, &toks, i) {
                        parsed.properties.push(prop);
                        i = next_i;
                        continue;
                    }
                }

                // Function declaration: `[access] [static] [returntype] function name(...)`
                if w.eq_ignore_ascii_case("function")
                    && let Some(name_tok) = toks.get(i + 1)
                    && name_tok.kind == ScriptTokKind::Word
                    && toks.get(i + 2).is_some_and(|t| t.kind == ScriptTokKind::Punct(b'('))
                {
                    let (func, next_i) = parse_script_function(text, lex, &toks, i, brace_depth);
                    parsed.functions.push(func);
                    i = next_i;
                    continue;
                }

                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }

    extract_script_assignments_and_refs(text, start, end, parsed);
}

fn parse_script_property(
    text: &str,
    lex: &LexResult,
    toks: &[ScriptTok],
    prop_idx: usize,
) -> Option<(PropertyDef, usize)> {
    let start = toks[prop_idx].start;
    let doc = preceding_docblock(text, lex, start);
    let mut j = prop_idx + 1;
    let mut end_tok = prop_idx;
    while j < toks.len() {
        if toks[j].kind == ScriptTokKind::Punct(b';') {
            end_tok = j;
            j += 1;
            break;
        }
        if toks[j].kind == ScriptTokKind::Word {
            let w = &text[toks[j].start..toks[j].end];
            if w.eq_ignore_ascii_case("function") || w.eq_ignore_ascii_case("property") {
                break;
            }
        }
        end_tok = j;
        j += 1;
    }

    let slice = &toks[prop_idx + 1..=end_tok];
    let mut name: Option<(String, usize, usize)> = None;
    let mut prop_type = "any".to_owned();
    let mut default_value = None;
    let mut getter = true;
    let mut setter = true;
    let mut hint = doc.hint;

    let mut has_kv = false;
    let mut k = 0usize;
    while k < slice.len() {
        if slice[k].kind == ScriptTokKind::Word
            && slice.get(k + 1).is_some_and(|t| t.kind == ScriptTokKind::Punct(b'='))
            && let Some(vtok) = slice.get(k + 2)
        {
            has_kv = true;
            let key = &text[slice[k].start..slice[k].end];
            let val = unquote(text, vtok);
            let vs = if vtok.kind == ScriptTokKind::Str {
                vtok.start + 1
            } else {
                vtok.start
            };
            let ve = if vtok.kind == ScriptTokKind::Str {
                vtok.end.saturating_sub(1)
            } else {
                vtok.end
            };
            if key.eq_ignore_ascii_case("name") {
                name = Some((val, vs, ve));
            } else if key.eq_ignore_ascii_case("type") {
                prop_type = val;
            } else if key.eq_ignore_ascii_case("default") {
                default_value = Some(val);
            } else if key.eq_ignore_ascii_case("getter") {
                getter = !val.eq_ignore_ascii_case("false") && !val.eq_ignore_ascii_case("no");
            } else if key.eq_ignore_ascii_case("setter") {
                setter = !val.eq_ignore_ascii_case("false") && !val.eq_ignore_ascii_case("no");
            } else if key.eq_ignore_ascii_case("hint") {
                hint = Some(val);
            }
            k += 3;
            continue;
        }
        k += 1;
    }

    if !has_kv || name.is_none() {
        // Shorthand: `property [type] name;` (supporting dotted CFC types like `models.User`)
        let prefix: Vec<&ScriptTok> = slice
            .iter()
            .take_while(|t| t.kind != ScriptTokKind::Punct(b'='))
            .collect();
        let word_positions: Vec<usize> = prefix
            .iter()
            .enumerate()
            .filter_map(|(idx, t)| (t.kind == ScriptTokKind::Word).then_some(idx))
            .collect();
        if let Some(&last_word_pos) = word_positions.last() {
            let name_tok = prefix[last_word_pos];
            name = Some((
                text[name_tok.start..name_tok.end].to_owned(),
                name_tok.start,
                name_tok.end,
            ));
            if word_positions.len() >= 2 {
                let type_start = prefix[0].start;
                let prev_word_pos = word_positions[word_positions.len() - 2];
                let type_end = prefix[prev_word_pos].end;
                let raw_type = text[type_start..type_end].trim();
                if !raw_type.is_empty() {
                    prop_type = raw_type.to_owned();
                }
            }
        }
    }

    let (prop_name, ns, ne) = name?;
    Some((
        PropertyDef {
            name: prop_name,
            prop_type,
            default_value,
            getter,
            setter,
            hint,
            start,
            end: toks[end_tok].end,
            name_start: ns,
            name_end: ne,
            name_span: TextSpan::default(),
        },
        j,
    ))
}

fn parse_script_function(
    text: &str,
    lex: &LexResult,
    toks: &[ScriptTok],
    fn_idx: usize,
    _brace_depth: i32,
) -> (FunctionDef, usize) {
    let mut decl_start = toks[fn_idx].start;
    let mut access = "public".to_owned();
    let mut return_type = "any".to_owned();
    let mut is_static = false;

    // Scan up to 4 preceding modifier/type tokens
    let back_start = fn_idx.saturating_sub(4);
    for t in toks[back_start..fn_idx].iter().rev() {
        if t.kind != ScriptTokKind::Word {
            break;
        }
        let w = &text[t.start..t.end];
        if w.eq_ignore_ascii_case("public")
            || w.eq_ignore_ascii_case("private")
            || w.eq_ignore_ascii_case("package")
            || w.eq_ignore_ascii_case("remote")
        {
            access = w.to_ascii_lowercase();
            decl_start = t.start;
        } else if w.eq_ignore_ascii_case("static") {
            is_static = true;
            decl_start = t.start;
        } else if w.eq_ignore_ascii_case("abstract") || w.eq_ignore_ascii_case("final") {
            decl_start = t.start;
        } else if return_type == "any" && !w.eq_ignore_ascii_case("return") {
            return_type = w.to_owned();
            decl_start = t.start;
        } else {
            break;
        }
    }

    let doc = preceding_docblock(text, lex, decl_start);
    if return_type == "any"
        && let Some(doc_ret) = &doc.returns
    {
        return_type = doc_ret.clone();
    }

    let name_tok = &toks[fn_idx + 1];
    let fn_name = text[name_tok.start..name_tok.end].to_owned();

    // Parse parameter list between `(` and matching `)`
    let mut j = fn_idx + 3;
    let mut paren_depth = 1i32;
    let param_start_idx = j;
    while j < toks.len() && paren_depth > 0 {
        match toks[j].kind {
            ScriptTokKind::Punct(b'(') => paren_depth += 1,
            ScriptTokKind::Punct(b')') => paren_depth -= 1,
            _ => {}
        }
        if paren_depth > 0 {
            j += 1;
        }
    }
    let param_end_idx = j;
    let mut params = parse_param_tokens(text, &toks[param_start_idx..param_end_idx]);
    for p in &mut params {
        if p.hint.is_none()
            && let Some((_, doc_hint)) = doc
                .params
                .iter()
                .find(|(dn, _)| dn.eq_ignore_ascii_case(&p.name))
        {
            p.hint = Some(doc_hint.clone());
        }
    }

    // Move past `)` and any function attributes until `{` or `;`
    if j < toks.len() && toks[j].kind == ScriptTokKind::Punct(b')') {
        j += 1;
    }
    let mut hint = doc.hint;
    let mut fn_end = toks[param_end_idx.min(toks.len().saturating_sub(1))].end;
    while j < toks.len() {
        match toks[j].kind {
            ScriptTokKind::Punct(b'{') => {
                // Find matching `}` to set function end range
                let mut bd = 1i32;
                let mut k = j + 1;
                while k < toks.len() && bd > 0 {
                    match toks[k].kind {
                        ScriptTokKind::Punct(b'{') => bd += 1,
                        ScriptTokKind::Punct(b'}') => bd -= 1,
                        _ => {}
                    }
                    if bd == 0 {
                        fn_end = toks[k].end;
                        break;
                    }
                    k += 1;
                }
                break;
            }
            ScriptTokKind::Punct(b';') => {
                fn_end = toks[j].end;
                j += 1;
                break;
            }
            ScriptTokKind::Word => {
                let key = &text[toks[j].start..toks[j].end];
                if key.eq_ignore_ascii_case("hint")
                    && toks.get(j + 1).is_some_and(|t| t.kind == ScriptTokKind::Punct(b'='))
                    && let Some(vtok) = toks.get(j + 2)
                {
                    hint = Some(unquote(text, vtok));
                    j += 3;
                    continue;
                }
                j += 1;
            }
            _ => j += 1,
        }
    }

    (
        FunctionDef {
            name: fn_name,
            access,
            return_type,
            params,
            hint,
            is_implicit: false,
            is_static,
            start: decl_start,
            end: fn_end,
            name_start: name_tok.start,
            name_end: name_tok.end,
            name_span: TextSpan::default(),
        },
        j,
    )
}

fn parse_param_tokens(text: &str, toks: &[ScriptTok]) -> Vec<ParamDef> {
    let mut params = Vec::new();
    let mut start = 0usize;
    let mut depth = 0i32;

    for i in 0..=toks.len() {
        let is_split = if i == toks.len() {
            true
        } else {
            match toks[i].kind {
                ScriptTokKind::Punct(b'(') | ScriptTokKind::Punct(b'[') | ScriptTokKind::Punct(b'{') => {
                    depth += 1;
                    false
                }
                ScriptTokKind::Punct(b')') | ScriptTokKind::Punct(b']') | ScriptTokKind::Punct(b'}') => {
                    depth -= 1;
                    false
                }
                ScriptTokKind::Punct(b',') if depth == 0 => true,
                _ => false,
            }
        };
        if is_split {
            let chunk = &toks[start..i];
            if let Some(p) = parse_single_param(text, chunk) {
                params.push(p);
            }
            start = i + 1;
        }
    }
    params
}

fn parse_single_param(text: &str, chunk: &[ScriptTok]) -> Option<ParamDef> {
    if chunk.is_empty() {
        return None;
    }
    let eq_idx = chunk
        .iter()
        .position(|t| t.kind == ScriptTokKind::Punct(b'='));
    let lhs = eq_idx.map_or(chunk, |idx| &chunk[..idx]);
    let default_value = eq_idx.and_then(|idx| {
        let rhs = &chunk[idx + 1..];
        if rhs.is_empty() {
            None
        } else {
            Some(text[rhs[0].start..rhs[rhs.len() - 1].end].trim().to_owned())
        }
    });

    let words: Vec<&ScriptTok> = lhs
        .iter()
        .filter(|t| t.kind == ScriptTokKind::Word)
        .collect();
    if words.is_empty() {
        return None;
    }

    let mut required = false;
    let mut filtered = Vec::new();
    for &w in &words {
        let s = &text[w.start..w.end];
        if s.eq_ignore_ascii_case("required") {
            required = true;
        } else {
            filtered.push(w);
        }
    }
    if filtered.is_empty() {
        return None;
    }

    let name_tok = *filtered.last()?;
    let param_type = if filtered.len() >= 2 {
        // Handle dotted type like `models.User`
        let end_type = filtered[filtered.len() - 2].end;
        let start_type = filtered[0].start;
        text[start_type..end_type].trim().to_owned()
    } else {
        "any".to_owned()
    };

    Some(ParamDef {
        name: text[name_tok.start..name_tok.end].to_owned(),
        param_type,
        required,
        default_value,
        hint: None,
        start: name_tok.start,
        end: name_tok.end,
    })
}

fn extract_script_assignments_and_refs(
    text: &str,
    start: usize,
    end: usize,
    parsed: &mut ParsedFile,
) {
    let toks = tokenize_script_for_parse(text, start, end);
    let mut i = 0usize;
    while i < toks.len() {
        if toks[i].kind == ScriptTokKind::Word {
            let w = &text[toks[i].start..toks[i].end];

            // `new path.to.Comp(...)`
            if w.eq_ignore_ascii_case("new")
                && let Some((dotted, ds, de, next_i)) = read_dotted_name(text, &toks, i + 1)
            {
                parsed.references.push(FileReference {
                    kind: ReferenceKind::ComponentNew,
                    target: dotted,
                    start: ds,
                    end: de,
                });
                i = next_i;
                continue;
            }

            // `createObject("component", "path.to.Comp")`
            if w.eq_ignore_ascii_case("createObject")
                && toks.get(i + 1).is_some_and(|t| t.kind == ScriptTokKind::Punct(b'('))
                && let Some(kind_tok) = toks.get(i + 2)
                && kind_tok.kind == ScriptTokKind::Str
                && unquote(text, kind_tok).eq_ignore_ascii_case("component")
                && toks.get(i + 3).is_some_and(|t| t.kind == ScriptTokKind::Punct(b','))
                && let Some(path_tok) = toks.get(i + 4)
                && path_tok.kind == ScriptTokKind::Str
            {
                let target = unquote(text, path_tok);
                parsed.references.push(FileReference {
                    kind: ReferenceKind::CreateObject,
                    target,
                    start: path_tok.start + 1,
                    end: path_tok.end.saturating_sub(1),
                });
                i += 5;
                continue;
            }

            // `include "path.cfm";`
            if w.eq_ignore_ascii_case("include")
                && let Some(path_tok) = toks.get(i + 1)
                && path_tok.kind == ScriptTokKind::Str
            {
                parsed.references.push(FileReference {
                    kind: ReferenceKind::Include,
                    target: unquote(text, path_tok),
                    start: path_tok.start + 1,
                    end: path_tok.end.saturating_sub(1),
                });
                i += 2;
                continue;
            }

            // `var x = ...` or `scope.x = ...` or `x = new Comp()`
            if w.eq_ignore_ascii_case("var")
                && let Some(name_tok) = toks.get(i + 1)
                && name_tok.kind == ScriptTokKind::Word
                && toks.get(i + 2).is_some_and(|t| t.kind == ScriptTokKind::Punct(b'='))
            {
                let inferred_type = infer_rhs_type(text, &toks, i + 3);
                let call_rhs = if inferred_type.is_none() {
                    infer_rhs_call(text, &toks, i + 3)
                } else {
                    None
                };
                parsed.variables.push(VarDef {
                    name: text[name_tok.start..name_tok.end].to_owned(),
                    scope: "local".into(),
                    inferred_type,
                    call_rhs,
                    start: name_tok.start,
                    end: name_tok.end,
                });
                i += 3;
                continue;
            }

            // `variables.foo = ...` / `this.foo = ...` / `local.foo = ...`
            if toks.get(i + 1).is_some_and(|t| t.kind == ScriptTokKind::Punct(b'.'))
                && let Some(member_tok) = toks.get(i + 2)
                && member_tok.kind == ScriptTokKind::Word
                && toks.get(i + 3).is_some_and(|t| t.kind == ScriptTokKind::Punct(b'='))
            {
                let lower_scope = w.to_ascii_lowercase();
                if matches!(
                    lower_scope.as_str(),
                    "local" | "variables" | "this" | "request" | "session" | "application"
                ) {
                    let inferred_type = infer_rhs_type(text, &toks, i + 4);
                    let call_rhs = if inferred_type.is_none() {
                        infer_rhs_call(text, &toks, i + 4)
                    } else {
                        None
                    };
                    parsed.variables.push(VarDef {
                        name: text[member_tok.start..member_tok.end].to_owned(),
                        scope: lower_scope,
                        inferred_type,
                        call_rhs,
                        start: member_tok.start,
                        end: member_tok.end,
                    });
                    i += 4;
                    continue;
                }
            }

            // `foo = new Bar()` / `foo = createObject("component", "Bar")` / `foo = svc.getUser()`
            if toks.get(i + 1).is_some_and(|t| t.kind == ScriptTokKind::Punct(b'='))
                && !w.eq_ignore_ascii_case("return")
            {
                let inferred_type = infer_rhs_type(text, &toks, i + 2);
                let call_rhs = if inferred_type.is_none() {
                    infer_rhs_call(text, &toks, i + 2)
                } else {
                    None
                };
                if inferred_type.is_some() || call_rhs.is_some() {
                    parsed.variables.push(VarDef {
                        name: w.to_owned(),
                        scope: "variables".into(),
                        inferred_type,
                        call_rhs,
                        start: tok_start(&toks[i]),
                        end: toks[i].end,
                    });
                }
            }
        }
        i += 1;
    }
}

fn tok_start(t: &ScriptTok) -> usize {
    t.start
}

fn infer_rhs_type(text: &str, toks: &[ScriptTok], rhs_idx: usize) -> Option<String> {
    let first = toks.get(rhs_idx)?;
    if first.kind == ScriptTokKind::Word {
        let w = &text[first.start..first.end];
        if w.eq_ignore_ascii_case("new") {
            return read_dotted_name(text, toks, rhs_idx + 1).map(|(d, _, _, _)| d);
        }
        if w.eq_ignore_ascii_case("createObject")
            && toks.get(rhs_idx + 1).is_some_and(|t| t.kind == ScriptTokKind::Punct(b'('))
            && let Some(kind_tok) = toks.get(rhs_idx + 2)
            && kind_tok.kind == ScriptTokKind::Str
            && unquote(text, kind_tok).eq_ignore_ascii_case("component")
            && let Some(path_tok) = toks.get(rhs_idx + 4)
            && path_tok.kind == ScriptTokKind::Str
        {
            return Some(unquote(text, path_tok));
        }
        if w.eq_ignore_ascii_case("queryNew") || w.eq_ignore_ascii_case("queryExecute") {
            return Some("query".into());
        }
        if w.eq_ignore_ascii_case("arrayNew") {
            return Some("array".into());
        }
        if w.eq_ignore_ascii_case("structNew") {
            return Some("struct".into());
        }
    } else if first.kind == ScriptTokKind::Punct(b'[') {
        return Some("array".into());
    } else if first.kind == ScriptTokKind::Punct(b'{') {
        return Some("struct".into());
    } else if first.kind == ScriptTokKind::Str {
        return Some("string".into());
    }
    None
}

fn infer_rhs_call(text: &str, toks: &[ScriptTok], rhs_idx: usize) -> Option<(String, String)> {
    let first = toks.get(rhs_idx)?;
    if first.kind != ScriptTokKind::Word {
        return None;
    }
    if toks.get(rhs_idx + 1).is_some_and(|t| t.kind == ScriptTokKind::Punct(b'.'))
        && let Some(method_tok) = toks.get(rhs_idx + 2)
        && method_tok.kind == ScriptTokKind::Word
        && toks.get(rhs_idx + 3).is_some_and(|t| t.kind == ScriptTokKind::Punct(b'('))
    {
        return Some((
            text[first.start..first.end].to_owned(),
            text[method_tok.start..method_tok.end].to_owned(),
        ));
    }
    None
}

fn read_dotted_name(
    text: &str,
    toks: &[ScriptTok],
    mut idx: usize,
) -> Option<(String, usize, usize, usize)> {
    let first = toks.get(idx)?;
    if first.kind == ScriptTokKind::Str {
        let s = unquote(text, first);
        return Some((s, first.start + 1, first.end.saturating_sub(1), idx + 1));
    }
    if first.kind != ScriptTokKind::Word {
        return None;
    }
    let start = first.start;
    let mut end = first.end;
    let mut out = text[first.start..first.end].to_owned();
    idx += 1;
    while idx + 1 < toks.len()
        && toks[idx].kind == ScriptTokKind::Punct(b'.')
        && toks[idx + 1].kind == ScriptTokKind::Word
    {
        out.push('.');
        let seg = &toks[idx + 1];
        out.push_str(&text[seg.start..seg.end]);
        end = seg.end;
        idx += 2;
    }
    Some((out, start, end, idx))
}

fn preceding_docblock(text: &str, lex: &LexResult, decl_start: usize) -> DocBlockMeta {
    let Some(doc) = lex
        .comments
        .iter()
        .rev()
        .find(|c| c.is_doc && c.end <= decl_start && text[c.end..decl_start].trim().is_empty())
    else {
        return DocBlockMeta::default();
    };
    let raw = &text[doc.start..doc.end];
    let inner = raw
        .strip_prefix("/**")
        .unwrap_or(raw)
        .strip_suffix("*/")
        .unwrap_or(raw);
    let mut meta = DocBlockMeta::default();
    let mut prose = Vec::new();
    for line in inner.lines() {
        let cleaned = line.trim().trim_start_matches('*').trim();
        if cleaned.is_empty() {
            continue;
        }
        if let Some(rest) = cleaned.strip_prefix('@') {
            let mut parts = rest.splitn(2, char::is_whitespace);
            let tag = parts.next().unwrap_or("").to_ascii_lowercase();
            let val = parts.next().unwrap_or("").trim();
            match tag.as_str() {
                "hint" | "description" if !val.is_empty() => meta.hint = Some(val.to_owned()),
                "return" | "returns" if !val.is_empty() => {
                    let first_word = val.split_whitespace().next().unwrap_or(val);
                    meta.returns = Some(first_word.to_owned());
                }
                "param" if !val.is_empty() => {
                    let mut p = val.splitn(2, char::is_whitespace);
                    let pname = p.next().unwrap_or("").to_owned();
                    let pdesc = p.next().unwrap_or("").trim().to_owned();
                    if !pname.is_empty() {
                        meta.params.push((pname, pdesc));
                    }
                }
                _ => {}
            }
        } else {
            prose.push(cleaned.to_owned());
        }
    }
    if meta.hint.is_none() && !prose.is_empty() {
        meta.hint = Some(prose.join(" "));
    }
    meta
}
