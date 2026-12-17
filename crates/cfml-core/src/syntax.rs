//! Converts lexed/parsed CFML data into OpenIDEA SyntaxProvider highlights,
//! structure-view outline, fold ranges, embedded language injections, and
//! optional overlay semantic tokens.

use crate::LineIndex;
use crate::catalog::HTML_VOID_TAGS;
use crate::lexer::{LexResult, TokenCategory};
use crate::parser::{ComponentKind, ParsedFile};
use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyntaxHighlight {
    pub range: Range<usize>,
    pub category: TokenCategory,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutlineKind {
    Class,
    Interface,
    Property,
    Method,
    Function,
    Variable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutlineEntry {
    pub name: String,
    pub detail: Option<String>,
    pub kind: OutlineKind,
    pub range: Range<usize>,
    pub name_range: Range<usize>,
    pub parent: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FoldKind {
    Region,
    Comment,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoldEntry {
    pub start_line: u32,
    pub end_line: u32,
    pub kind: FoldKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InjectionEntry {
    pub start: usize,
    pub end: usize,
    pub language: &'static str,
}

/// Produces sorted, non-overlapping highlight tokens for `SyntaxProvider::highlights`.
pub fn build_highlights(lex: &LexResult) -> Vec<SyntaxHighlight> {
    let mut raw: Vec<SyntaxHighlight> = lex
        .tokens
        .iter()
        .filter(|t| t.end > t.start)
        .map(|t| SyntaxHighlight {
            range: t.start..t.end,
            category: t.category,
        })
        .collect();
    raw.sort_by_key(|t| (t.range.start, t.range.end));

    let mut out = Vec::with_capacity(raw.len());
    let mut covered = 0usize;
    for tok in raw {
        if tok.range.start < covered {
            continue;
        }
        covered = tok.range.end;
        out.push(tok);
    }
    out
}

/// Produces structure-view symbols (parents precede children).
pub fn build_outline(path: &str, parsed: &ParsedFile, show_implicit: bool) -> Vec<OutlineEntry> {
    let mut out = Vec::new();
    let comp_idx = if let Some(comp) = &parsed.component {
        let base_name = path
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("Component")
            .split('.')
            .next()
            .unwrap_or("Component")
            .to_owned();
        let kind = match comp.kind {
            ComponentKind::Component => OutlineKind::Class,
            ComponentKind::Interface => OutlineKind::Interface,
        };
        let detail = comp
            .extends
            .as_ref()
            .map(|e| format!("extends {e}"))
            .or_else(|| comp.hint.clone());
        out.push(OutlineEntry {
            name: base_name,
            detail,
            kind,
            range: comp.start..comp.end.max(comp.start),
            name_range: comp.header_start..comp.header_end.max(comp.header_start),
            parent: None,
        });
        Some(0usize)
    } else {
        None
    };

    for prop in &parsed.properties {
        let detail = if prop.prop_type.is_empty() {
            None
        } else {
            Some(prop.prop_type.clone())
        };
        out.push(OutlineEntry {
            name: prop.name.clone(),
            detail,
            kind: OutlineKind::Property,
            range: prop.start..prop.end.max(prop.start),
            name_range: prop.name_start..prop.name_end.max(prop.name_start),
            parent: comp_idx,
        });
    }

    for func in &parsed.functions {
        if func.is_implicit && !show_implicit {
            continue;
        }
        let kind = if comp_idx.is_some() {
            OutlineKind::Method
        } else {
            OutlineKind::Function
        };
        let params: Vec<String> = func
            .params
            .iter()
            .map(|p| {
                if p.param_type.is_empty() || p.param_type.eq_ignore_ascii_case("any") {
                    p.name.clone()
                } else {
                    format!("{} {}", p.param_type, p.name)
                }
            })
            .collect();
        let mut detail = format!("({}) -> {}", params.join(", "), func.return_type);
        if func.is_implicit {
            detail.push_str(" [implicit]");
        }
        out.push(OutlineEntry {
            name: func.name.clone(),
            detail: Some(detail),
            kind,
            range: func.start..func.end.max(func.start),
            name_range: func.name_start..func.name_end.max(func.name_start),
            parent: comp_idx,
        });
    }

    if comp_idx.is_none() {
        for var in &parsed.variables {
            if var.scope == "variables" || var.scope == "this" {
                out.push(OutlineEntry {
                    name: format!("{}.{}", var.scope, var.name),
                    detail: var.inferred_type.clone(),
                    kind: OutlineKind::Variable,
                    range: var.start..var.end,
                    name_range: var.start..var.end,
                    parent: None,
                });
            }
        }
    }

    out
}

/// Produces fold ranges for brace blocks, matched CFML/HTML tags, comments, and `#region`s.
pub fn build_folds(text: &str, lex: &LexResult) -> Vec<FoldEntry> {
    let lines = LineIndex::new(text);
    let mut folds = Vec::new();

    // 1. Brace blocks `{ ... }`
    for b in &lex.brace_folds {
        let sl = lines.pos_at(text, b.start).line;
        let el = lines.pos_at(text, b.end.saturating_sub(1)).line;
        if el > sl {
            folds.push(FoldEntry {
                start_line: sl,
                end_line: el,
                kind: FoldKind::Region,
            });
        }
    }

    // 2. Matched tags `<cf...>...</cf...>` & HTML tags
    let mut tag_stack: Vec<(String, u32)> = Vec::new();
    for tag in &lex.tags {
        let lower = tag.name.to_ascii_lowercase();
        if tag.self_closing || (!tag.is_cf_tag && HTML_VOID_TAGS.contains(&lower.as_str())) {
            continue;
        }
        if !tag.is_closing {
            let sl = lines.pos_at(text, tag.start).line;
            tag_stack.push((lower, sl));
        } else if let Some(pos) = tag_stack.iter().rposition(|(n, _)| n == &lower) {
            let (_, sl) = tag_stack.remove(pos);
            let el = lines.pos_at(text, tag.end.saturating_sub(1)).line;
            if el > sl {
                folds.push(FoldEntry {
                    start_line: sl,
                    end_line: el,
                    kind: FoldKind::Region,
                });
            }
        }
    }

    // 3. Multi-line comments
    for c in &lex.comments {
        let sl = lines.pos_at(text, c.start).line;
        let el = lines.pos_at(text, c.end.saturating_sub(1)).line;
        if el > sl {
            folds.push(FoldEntry {
                start_line: sl,
                end_line: el,
                kind: FoldKind::Comment,
            });
        }
    }

    // 4. Explicit `#region` / `#endregion`
    let mut region_stack: Vec<u32> = Vec::new();
    for (idx, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        if lower.contains("#region") && !lower.contains("#endregion") {
            region_stack.push(idx as u32);
        } else if lower.contains("#endregion")
            && let Some(sl) = region_stack.pop()
        {
            let el = idx as u32;
            if el > sl {
                folds.push(FoldEntry {
                    start_line: sl,
                    end_line: el,
                    kind: FoldKind::Region,
                });
            }
        }
    }

    folds
}

/// Produces non-overlapping embedded language ranges (`sql`, `javascript`, `css`).
pub fn build_injections(lex: &LexResult) -> Vec<InjectionEntry> {
    let mut out = Vec::new();
    let mut last_end = 0usize;
    for r in &lex.embedded_regions {
        if r.start >= last_end && r.end > r.start {
            last_end = r.end;
            out.push(InjectionEntry {
                start: r.start,
                end: r.end,
                language: r.language.as_str(),
            });
        }
    }
    out
}
