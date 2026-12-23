//! Converts lexed/parsed CFML data into OpenIDEA SyntaxProvider highlights,
//! structure-view outline, fold ranges, embedded language injections, and
//! optional overlay semantic tokens.

use crate::LineIndex;
use crate::catalog::HTML_VOID_TAGS;
use crate::lexer::{EmbeddedLang, LexResult, TokenCategory, is_cf_tag_start};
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
///
/// The host turns every range into a masked sibling document (`.file.cfm.openidea-injected-<n>.js`)
/// that a language server parses on its own, so a JavaScript range has to be a complete unit: it
/// may not cover a line carrying a CFML tag (raw `<cfset …>` surfaces as a JSX parse error) and it
/// may not stop with a brace, bracket or parenthesis still open (that surfaces as an unexpected
/// end of input). Such lines are therefore left out and the remainder is only emitted as
/// self-contained pieces.
pub fn build_injections(text: &str, lex: &LexResult) -> Vec<InjectionEntry> {
    let mut out = Vec::new();
    let mut last_end = 0usize;
    for r in &lex.embedded_regions {
        if r.start >= last_end && r.end > r.start {
            last_end = r.end;
            if r.language == EmbeddedLang::JavaScript {
                out.extend(javascript_ranges_around_cfml(text, r.start, r.end));
            } else {
                out.push(InjectionEntry {
                    start: r.start,
                    end: r.end,
                    language: r.language.as_str(),
                });
            }
        }
    }
    out
}

/// Splits one `<script>` body into ranges that are safe to hand to a language server on their own.
///
/// Cutting only at the CFML lines is not enough: `<cfset …>` routinely sits *inside* a function
/// body, so the text on either side of it is left with an unopened `}` or an unclosed `{`. Those
/// pieces are dropped instead, and a piece that still holds an open block is cut again at the point
/// where its delimiters balance. A body without a single CFML tag is passed through untouched, so
/// ordinary JavaScript blocks keep behaving exactly as before.
fn javascript_ranges_around_cfml(text: &str, start: usize, end: usize) -> Vec<InjectionEntry> {
    let bytes = text.as_bytes();
    // `(line start, line end, carries a CFML tag)`; the line end excludes the newline.
    let mut lines = Vec::new();
    let mut i = start;
    while i < end {
        let mut j = i;
        while j < end && bytes[j] != b'\n' {
            j += 1;
        }
        lines.push((i, j, line_has_cfml_tag(&text[i..j])));
        i = j + 1;
    }
    if !lines.iter().any(|&(_, _, cfml)| cfml) {
        return vec![InjectionEntry {
            start,
            end,
            language: "javascript",
        }];
    }

    let mut out = Vec::new();
    let mut scan = JsScan::Code;
    let mut depth = Depth::default();
    let mut opened = false;
    let mut chunk_has_code = false;
    let mut chunk_start = start;
    for (n, &(line_start, line_end, cfml)) in lines.iter().enumerate() {
        // Where the next piece would begin, were this line left out.
        let next_start = lines.get(n + 1).map_or(end, |&(s, _, _)| s);

        // Where the piece ends and the depth it has to settle at, or `None` to keep collecting.
        let settled = if cfml {
            Some((line_start, depth))
        } else {
            let before = depth;
            if scan_javascript_line(&text[line_start..line_end], &mut scan, &mut depth) {
                // Something closed a delimiter nothing had opened: the line belongs to a block
                // this piece never saw, so it cannot be spliced into it either.
                Some((line_start, before))
            } else {
                if !depth.is_zero() {
                    opened = true;
                }
                chunk_has_code |= has_code(&text[line_start..line_end]);
                // A block just closed: a natural place to end the piece.
                (depth.is_zero() && opened).then_some((line_end, depth))
            }
        };

        let Some((piece_end, piece_depth)) = settled else {
            continue;
        };
        push_range(&mut out, chunk_start, piece_end, piece_depth, chunk_has_code);
        depth = Depth::default();
        opened = false;
        chunk_has_code = false;
        chunk_start = next_start;
    }
    push_range(&mut out, chunk_start, end, depth, chunk_has_code);
    out
}

/// Emits `from..to` when it is a whole piece of JavaScript rather than a fragment of one.
fn push_range(
    out: &mut Vec<InjectionEntry>,
    from: usize,
    to: usize,
    depth: Depth,
    has_code: bool,
) {
    if from < to && has_code && depth.is_zero() {
        out.push(InjectionEntry {
            start: from,
            end: to,
            language: "javascript",
        });
    }
}

/// Delimiter depth of the piece being assembled. The injected document stands alone, so every
/// counter has to be back at zero for the piece to be parseable.
#[derive(Clone, Copy, Default)]
struct Depth {
    paren: i64,
    bracket: i64,
    brace: i64,
}

impl Depth {
    fn is_zero(self) -> bool {
        self.paren == 0 && self.bracket == 0 && self.brace == 0
    }
}

/// Where a scan over the lines of a `<script>` body stands when the next line starts.
#[derive(Clone, Copy, PartialEq, Eq)]
enum JsScan {
    Code,
    LineComment,
    BlockComment,
    Quoted(u8),
    Template,
}

/// Consumes one line of JavaScript, continuing `state`. Returns whether the line closed a
/// delimiter that nothing in the current piece had opened.
fn scan_javascript_line(line: &str, state: &mut JsScan, depth: &mut Depth) -> bool {
    let b = line.as_bytes();
    let mut i = 0;
    let mut stray = false;
    while i < b.len() {
        match *state {
            JsScan::LineComment => break,
            JsScan::BlockComment => {
                if b[i..].starts_with(b"*/") {
                    *state = JsScan::Code;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            JsScan::Quoted(q) => {
                if b[i] == b'\\' {
                    i += 2;
                } else if b[i] == q {
                    *state = JsScan::Code;
                    i += 1;
                } else {
                    i += 1;
                }
            }
            JsScan::Template => {
                if b[i] == b'\\' {
                    i += 2;
                } else if b[i] == b'`' {
                    *state = JsScan::Code;
                    i += 1;
                } else {
                    // `${ … }` stays opaque: its braces balance each other inside the literal.
                    i += 1;
                }
            }
            JsScan::Code => {
                if b[i..].starts_with(b"//") {
                    *state = JsScan::LineComment;
                    break;
                } else if b[i..].starts_with(b"/*") {
                    *state = JsScan::BlockComment;
                    i += 2;
                } else {
                    match b[i] {
                        b'\'' | b'"' => {
                            *state = JsScan::Quoted(b[i]);
                            i += 1;
                        }
                        b'`' => {
                            *state = JsScan::Template;
                            i += 1;
                        }
                        b'(' => {
                            depth.paren += 1;
                            i += 1;
                        }
                        b'[' => {
                            depth.bracket += 1;
                            i += 1;
                        }
                        b'{' => {
                            depth.brace += 1;
                            i += 1;
                        }
                        b')' => {
                            depth.paren -= 1;
                            stray |= depth.paren < 0;
                            i += 1;
                        }
                        b']' => {
                            depth.bracket -= 1;
                            stray |= depth.bracket < 0;
                            i += 1;
                        }
                        b'}' => {
                            depth.brace -= 1;
                            stray |= depth.brace < 0;
                            i += 1;
                        }
                        _ => i += 1,
                    }
                }
            }
        }
    }
    if matches!(*state, JsScan::LineComment | JsScan::Quoted(_)) {
        // Neither a `//` comment nor a plain string outlives its newline.
        *state = JsScan::Code;
    }
    stray
}

/// Whether a line contains `<cf…>` or `</cf…>` markup.
fn line_has_cfml_tag(line: &str) -> bool {
    line.match_indices('<').any(|(i, _)| is_cf_tag_start(line, i))
}

/// A range holding nothing but whitespace is not worth a virtual document of its own.
fn has_code(s: &str) -> bool {
    s.bytes().any(|b| !b.is_ascii_whitespace())
}
