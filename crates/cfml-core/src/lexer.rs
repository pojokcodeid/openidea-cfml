//! Fast, UTF-8-safe CFML & CFScript lexer producing highlight tokens, tag
//! spans, script regions, embedded language injections, comments, and folds.

use crate::catalog::{
    ATOMS, DATA_TYPES, KEYWORDS, NON_CLOSING_CFML_TAGS, WORD_OPERATORS, catalog, find_scope,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenCategory {
    Keyword,
    String,
    StringSpecial,
    Number,
    Atom,
    Comment,
    DocComment,
    Function,
    FunctionCall,
    Builtin,
    Type,
    Variable,
    SelfVariable,
    Property,
    Attribute,
    Tag,
    Macro,
    Operator,
    Punctuation,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LexToken {
    pub start: usize,
    pub end: usize,
    pub category: TokenCategory,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmbeddedLang {
    Sql,
    JavaScript,
    Css,
}

impl EmbeddedLang {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sql => "sql",
            Self::JavaScript => "javascript",
            Self::Css => "css",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmbeddedRegion {
    pub start: usize,
    pub end: usize,
    pub language: EmbeddedLang,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagAttribute {
    pub name: String,
    pub name_start: usize,
    pub name_end: usize,
    pub value: Option<String>,
    pub value_start: Option<usize>,
    pub value_end: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedTag {
    pub name: String,
    pub is_cf_tag: bool,
    pub is_closing: bool,
    pub self_closing: bool,
    pub start: usize,
    pub end: usize,
    pub name_start: usize,
    pub name_end: usize,
    pub attributes: Vec<TagAttribute>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommentSpan {
    pub start: usize,
    pub end: usize,
    pub is_doc: bool,
    pub is_tag_comment: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ByteRange {
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Debug, Default)]
pub struct LexResult {
    pub is_script_file: bool,
    pub tokens: Vec<LexToken>,
    pub tags: Vec<ParsedTag>,
    pub script_regions: Vec<ByteRange>,
    pub embedded_regions: Vec<EmbeddedRegion>,
    pub comments: Vec<CommentSpan>,
    pub string_ranges: Vec<ByteRange>,
    pub brace_folds: Vec<ByteRange>,
}

impl LexResult {
    pub fn is_in_script(&self, offset: usize) -> bool {
        self.is_script_file
            || self
                .script_regions
                .iter()
                .any(|r| offset >= r.start && offset <= r.end)
    }

    pub fn is_in_comment(&self, offset: usize) -> bool {
        self.comments
            .iter()
            .any(|c| offset >= c.start && offset < c.end)
    }

    pub fn is_in_string(&self, offset: usize) -> bool {
        self.string_ranges
            .iter()
            .any(|s| offset >= s.start && offset < s.end)
    }
}

/// Detects whether a document is a pure CFScript file (`.cfs` or script-style `.cfc`).
pub fn detect_script_file(text: &str, force_script: bool) -> bool {
    if force_script {
        return true;
    }
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if bytes[i..].starts_with(b"//") {
            i = text[i..].find('\n').map_or(bytes.len(), |n| i + n + 1);
        } else if bytes[i..].starts_with(b"/*") {
            i = text[i + 2..].find("*/").map_or(bytes.len(), |n| i + 2 + n + 2);
        } else if bytes[i..].starts_with(b"<!---") {
            i = skip_cfml_comment(text, i);
        } else if bytes[i..].starts_with(b"<!--") {
            i = text[i + 4..].find("-->").map_or(bytes.len(), |n| i + 4 + n + 3);
        } else if bytes[i..].starts_with(b"@") {
            i = text[i..].find('\n').map_or(bytes.len(), |n| i + n + 1);
        } else {
            break;
        }
    }
    let rest = &text[i..];
    if rest.starts_with('<') {
        return false;
    }
    starts_with_ci_word(rest, "component")
        || starts_with_ci_word(rest, "interface")
        || starts_with_ci_word(rest, "abstract")
        || starts_with_ci_word(rest, "final")
}

fn starts_with_ci_word(haystack: &str, word: &str) -> bool {
    if haystack.len() < word.len() {
        return false;
    }
    let Some(prefix) = haystack.get(..word.len()) else {
        return false;
    };
    if !prefix.eq_ignore_ascii_case(word) {
        return false;
    }
    haystack
        .as_bytes()
        .get(word.len())
        .is_none_or(|b| !is_ident_char(*b))
}

pub fn lex(text: &str, force_script: bool) -> LexResult {
    let mut res = LexResult {
        is_script_file: detect_script_file(text, force_script),
        ..Default::default()
    };
    if res.is_script_file {
        res.script_regions.push(ByteRange {
            start: 0,
            end: text.len(),
        });
        lex_script_slice(text, 0, text.len(), &mut res);
    } else {
        lex_template(text, &mut res);
    }
    res
}

fn skip_cfml_comment(text: &str, mut i: usize) -> usize {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    while i < bytes.len() {
        if bytes[i..].starts_with(b"<!---") {
            depth += 1;
            i += 5;
        } else if bytes[i..].starts_with(b"--->") {
            depth = depth.saturating_sub(1);
            i += 4;
            if depth == 0 {
                return i;
            }
        } else {
            i += text[i..].chars().next().map_or(1, char::len_utf8);
        }
    }
    bytes.len()
}

fn lex_template(text: &str, res: &mut LexResult) {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    let mut active_embedded: Option<(EmbeddedLang, &'static str, usize)> = None;

    while i < bytes.len() {
        if let Some((lang, close_tag, body_start)) = active_embedded {
            if bytes[i..].starts_with(b"<!---") {
                let end = skip_cfml_comment(text, i);
                res.comments.push(CommentSpan {
                    start: i,
                    end,
                    is_doc: false,
                    is_tag_comment: true,
                });
                res.tokens.push(LexToken {
                    start: i,
                    end,
                    category: TokenCategory::Comment,
                });
                i = end;
                continue;
            }
            if bytes[i] == b'<'
                && let Some(tag_end) = try_match_closing_tag(text, i, close_tag)
            {
                if i > body_start {
                    res.embedded_regions.push(EmbeddedRegion {
                        start: body_start,
                        end: i,
                        language: lang,
                    });
                }
                active_embedded = None;
                let _ = tag_end;
                // Fall through to parse the closing tag normally.
            } else {
                // Inside <cfquery>, still highlight <cfqueryparam> / <cfif> / <cfelse> and #...#.
                if lang == EmbeddedLang::Sql
                    && bytes[i] == b'<'
                    && text.get(i + 1..i + 3).is_some_and(|p| p.eq_ignore_ascii_case("cf"))
                {
                    // Parse inline CFML tag inside cfquery.
                    i = parse_tag(text, i, res);
                    continue;
                }
                if bytes[i] == b'#' {
                    if bytes.get(i + 1) == Some(&b'#') {
                        i += 2;
                        continue;
                    }
                    if let Some(close_hash) = find_closing_hash(text, i + 1) {
                        res.tokens.push(LexToken {
                            start: i,
                            end: i + 1,
                            category: TokenCategory::StringSpecial,
                        });
                        lex_script_slice(text, i + 1, close_hash, res);
                        res.tokens.push(LexToken {
                            start: close_hash,
                            end: close_hash + 1,
                            category: TokenCategory::StringSpecial,
                        });
                        i = close_hash + 1;
                        continue;
                    }
                }
                i += text[i..].chars().next().map_or(1, char::len_utf8);
                continue;
            }
        }

        if bytes[i..].starts_with(b"<!---") {
            let end = skip_cfml_comment(text, i);
            res.comments.push(CommentSpan {
                start: i,
                end,
                is_doc: false,
                is_tag_comment: true,
            });
            res.tokens.push(LexToken {
                start: i,
                end,
                category: TokenCategory::Comment,
            });
            i = end;
        } else if bytes[i..].starts_with(b"<!--") {
            let end = text[i + 4..]
                .find("-->")
                .map_or(bytes.len(), |n| i + 4 + n + 3);
            res.comments.push(CommentSpan {
                start: i,
                end,
                is_doc: false,
                is_tag_comment: true,
            });
            res.tokens.push(LexToken {
                start: i,
                end,
                category: TokenCategory::Comment,
            });
            i = end;
        } else if bytes[i] == b'<'
            && bytes.get(i + 1).is_some_and(|&b| {
                b.is_ascii_alphabetic() || b == b'/' || b == b'!' || b == b'?'
            })
        {
            let tag_start = i;
            let next_i = parse_tag(text, i, res);
            if let Some(last_tag) = res.tags.last()
                && last_tag.start == tag_start
                && !last_tag.is_closing
                && !last_tag.self_closing
            {
                let lower = last_tag.name.to_ascii_lowercase();
                if lower == "cfscript" {
                    if let Some(close_at) = find_closing_tag_start(text, next_i, "cfscript") {
                        res.script_regions.push(ByteRange {
                            start: next_i,
                            end: close_at,
                        });
                        lex_script_slice(text, next_i, close_at, res);
                        i = close_at;
                        continue;
                    }
                } else if lower == "cfquery" {
                    active_embedded = Some((EmbeddedLang::Sql, "cfquery", next_i));
                } else if lower == "script" {
                    active_embedded = Some((EmbeddedLang::JavaScript, "script", next_i));
                } else if lower == "style" {
                    active_embedded = Some((EmbeddedLang::Css, "style", next_i));
                }
            }
            i = next_i;
        } else if bytes[i] == b'#' {
            if bytes.get(i + 1) == Some(&b'#') {
                res.tokens.push(LexToken {
                    start: i,
                    end: i + 2,
                    category: TokenCategory::StringSpecial,
                });
                i += 2;
            } else if let Some(close_hash) = find_closing_hash(text, i + 1) {
                res.tokens.push(LexToken {
                    start: i,
                    end: i + 1,
                    category: TokenCategory::StringSpecial,
                });
                lex_script_slice(text, i + 1, close_hash, res);
                res.tokens.push(LexToken {
                    start: close_hash,
                    end: close_hash + 1,
                    category: TokenCategory::StringSpecial,
                });
                i = close_hash + 1;
            } else {
                i += 1;
            }
        } else {
            i += text[i..].chars().next().map_or(1, char::len_utf8);
        }
    }
}

fn try_match_closing_tag(text: &str, start: usize, tag_name: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    if bytes.get(start) != Some(&b'<') || bytes.get(start + 1) != Some(&b'/') {
        return None;
    }
    let mut i = start + 2;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    let name_start = i;
    while i < bytes.len() && (is_ident_char(bytes[i]) || bytes[i] == b'-' || bytes[i] == b':') {
        i += 1;
    }
    if !text[name_start..i].eq_ignore_ascii_case(tag_name) {
        return None;
    }
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if bytes.get(i) == Some(&b'>') {
        Some(i + 1)
    } else {
        None
    }
}

fn find_closing_tag_start(text: &str, mut i: usize, tag_name: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    while i < bytes.len() {
        if bytes[i..].starts_with(b"//") {
            i = text[i..].find('\n').map_or(bytes.len(), |n| i + n + 1);
        } else if bytes[i..].starts_with(b"/*") {
            i = text[i + 2..].find("*/").map_or(bytes.len(), |n| i + 2 + n + 2);
        } else if bytes[i] == b'"' || bytes[i] == b'\'' {
            i = scan_cfml_string_end(text, i);
        } else if bytes[i] == b'<' && try_match_closing_tag(text, i, tag_name).is_some() {
            return Some(i);
        } else {
            i += text[i..].chars().next().map_or(1, char::len_utf8);
        }
    }
    None
}

fn parse_tag(text: &str, start: usize, res: &mut LexResult) -> usize {
    let bytes = text.as_bytes();
    let mut i = start + 1;
    let is_closing = bytes.get(i) == Some(&b'/');
    if is_closing {
        i += 1;
    }
    // DOCTYPE / processing instruction
    if bytes.get(i) == Some(&b'!') || bytes.get(i) == Some(&b'?') {
        let end = find_tag_close(text, i);
        res.tokens.push(LexToken {
            start,
            end,
            category: TokenCategory::Punctuation,
        });
        return end;
    }

    let open_punct_end = i;
    res.tokens.push(LexToken {
        start,
        end: open_punct_end,
        category: TokenCategory::Punctuation,
    });

    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    let name_start = i;
    while i < bytes.len()
        && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'-' || bytes[i] == b':')
    {
        i += 1;
    }
    let name_end = i;
    if name_end == name_start {
        return start + 1;
    }
    let tag_name = text[name_start..name_end].to_owned();
    let lower_tag = tag_name.to_ascii_lowercase();
    let is_cf_tag = lower_tag.starts_with("cf");
    res.tokens.push(LexToken {
        start: name_start,
        end: name_end,
        category: if is_cf_tag {
            TokenCategory::Macro
        } else {
            TokenCategory::Tag
        },
    });

    // Expression tags like <cfset x = 1>, <cfif cond>, <cfelseif cond>, <cfreturn expr>
    if !is_closing
        && matches!(
            lower_tag.as_str(),
            "cfset" | "cfif" | "cfelseif" | "cfreturn"
        )
    {
        let tag_end = find_tag_close(text, i);
        let close_len = if tag_end >= 2 && bytes.get(tag_end - 2..tag_end) == Some(b"/>") {
            2
        } else if tag_end > i && bytes.get(tag_end - 1) == Some(&b'>') {
            1
        } else {
            0
        };
        let expr_end = tag_end.saturating_sub(close_len);
        if expr_end > i {
            lex_script_slice(text, i, expr_end, res);
        }
        if close_len > 0 {
            res.tokens.push(LexToken {
                start: expr_end,
                end: tag_end,
                category: TokenCategory::Punctuation,
            });
        }
        res.tags.push(ParsedTag {
            name: tag_name,
            is_cf_tag,
            is_closing: false,
            self_closing: close_len == 2 || NON_CLOSING_CFML_TAGS.contains(&lower_tag.as_str()),
            start,
            end: tag_end,
            name_start,
            name_end,
            attributes: Vec::new(),
        });
        return tag_end;
    }

    // Parse attributes up to > or />
    let mut attributes = Vec::new();
    let mut self_closing = false;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        if bytes[i..].starts_with(b"/>") {
            res.tokens.push(LexToken {
                start: i,
                end: i + 2,
                category: TokenCategory::Punctuation,
            });
            self_closing = true;
            i += 2;
            break;
        }
        if bytes[i] == b'>' {
            res.tokens.push(LexToken {
                start: i,
                end: i + 1,
                category: TokenCategory::Punctuation,
            });
            i += 1;
            break;
        }

        if is_ident_start(bytes[i]) {
            let attr_start = i;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric()
                    || bytes[i] == b'_'
                    || bytes[i] == b'-'
                    || bytes[i] == b':'
                    || bytes[i] == b'.')
            {
                i += 1;
            }
            let attr_end = i;
            let attr_name = text[attr_start..attr_end].to_owned();
            res.tokens.push(LexToken {
                start: attr_start,
                end: attr_end,
                category: TokenCategory::Attribute,
            });

            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            let mut value = None;
            let mut value_start = None;
            let mut value_end = None;
            if bytes.get(i) == Some(&b'=') {
                res.tokens.push(LexToken {
                    start: i,
                    end: i + 1,
                    category: TokenCategory::Operator,
                });
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                    let q_start = i;
                    let q_end = scan_cfml_string_end(text, q_start);
                    emit_string_tokens(text, q_start, q_end, res);
                    if q_end > q_start + 1 {
                        let inner_end = if bytes.get(q_end - 1) == Some(&bytes[q_start]) {
                            q_end - 1
                        } else {
                            q_end
                        };
                        value = Some(text[q_start + 1..inner_end].to_owned());
                        value_start = Some(q_start + 1);
                        value_end = Some(inner_end);
                    }
                    i = q_end;
                } else {
                    let v_start = i;
                    while i < bytes.len()
                        && !bytes[i].is_ascii_whitespace()
                        && bytes[i] != b'>'
                        && !bytes[i..].starts_with(b"/>")
                    {
                        i += text[i..].chars().next().map_or(1, char::len_utf8);
                    }
                    if i > v_start {
                        res.tokens.push(LexToken {
                            start: v_start,
                            end: i,
                            category: TokenCategory::Atom,
                        });
                        value = Some(text[v_start..i].to_owned());
                        value_start = Some(v_start);
                        value_end = Some(i);
                    }
                }
            }
            attributes.push(TagAttribute {
                name: attr_name,
                name_start: attr_start,
                name_end: attr_end,
                value,
                value_start,
                value_end,
            });
        } else {
            i += text[i..].chars().next().map_or(1, char::len_utf8);
        }
    }

    res.tags.push(ParsedTag {
        name: tag_name,
        is_cf_tag,
        is_closing,
        self_closing: self_closing || NON_CLOSING_CFML_TAGS.contains(&lower_tag.as_str()),
        start,
        end: i,
        name_start,
        name_end,
        attributes,
    });
    i
}

fn find_tag_close(text: &str, mut i: usize) -> usize {
    let bytes = text.as_bytes();
    while i < bytes.len() {
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            i = scan_cfml_string_end(text, i);
        } else if bytes[i] == b'>' {
            return i + 1;
        } else {
            i += text[i..].chars().next().map_or(1, char::len_utf8);
        }
    }
    bytes.len()
}

fn find_closing_hash(text: &str, mut i: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut paren = 0usize;
    let mut bracket = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\n' && paren == 0 && bracket == 0 {
            return None;
        }
        if b == b'"' || b == b'\'' {
            i = scan_cfml_string_end(text, i);
        } else if b == b'(' {
            paren += 1;
            i += 1;
        } else if b == b')' {
            paren = paren.saturating_sub(1);
            i += 1;
        } else if b == b'[' {
            bracket += 1;
            i += 1;
        } else if b == b']' {
            bracket = bracket.saturating_sub(1);
            i += 1;
        } else if b == b'#' && paren == 0 && bracket == 0 {
            return Some(i);
        } else {
            i += text[i..].chars().next().map_or(1, char::len_utf8);
        }
    }
    None
}

fn scan_cfml_string_end(text: &str, open: usize) -> usize {
    let bytes = text.as_bytes();
    let quote = bytes[open];
    let mut i = open + 1;
    while i < bytes.len() {
        let b = bytes[i];
        if b == quote {
            // Doubled quote escape: "" or ''
            if bytes.get(i + 1) == Some(&quote) {
                i += 2;
                continue;
            }
            return i + 1;
        }
        i += text[i..].chars().next().map_or(1, char::len_utf8);
    }
    bytes.len()
}

fn emit_string_tokens(text: &str, start: usize, end: usize, res: &mut LexResult) {
    res.string_ranges.push(ByteRange { start, end });
    let bytes = text.as_bytes();
    let mut seg_start = start;
    let mut i = start + 1;
    let content_end = if end > start + 1 && bytes.get(end - 1) == Some(&bytes[start]) {
        end - 1
    } else {
        end
    };

    while i < content_end {
        if bytes[i] == b'#' {
            if bytes.get(i + 1) == Some(&b'#') {
                i += 2;
                continue;
            }
            // Look for matching # inside this string
            if let Some(rel_close) = text[i + 1..content_end].find('#') {
                let close = i + 1 + rel_close;
                if i > seg_start {
                    res.tokens.push(LexToken {
                        start: seg_start,
                        end: i,
                        category: TokenCategory::String,
                    });
                }
                res.tokens.push(LexToken {
                    start: i,
                    end: i + 1,
                    category: TokenCategory::StringSpecial,
                });
                lex_script_slice(text, i + 1, close, res);
                res.tokens.push(LexToken {
                    start: close,
                    end: close + 1,
                    category: TokenCategory::StringSpecial,
                });
                i = close + 1;
                seg_start = i;
                continue;
            }
        }
        i += text[i..].chars().next().map_or(1, char::len_utf8);
    }

    if end > seg_start {
        res.tokens.push(LexToken {
            start: seg_start,
            end,
            category: TokenCategory::String,
        });
    }
}

/// The string argument of `queryExecute(...)`: its body becomes an embedded `sql` region,
/// exactly like the body of `<cfquery>`, so the injected language colours it while the
/// host leaves the text itself untokenised. `#...#` interpolations inside stay CFScript.
fn emit_sql_string(text: &str, start: usize, end: usize, res: &mut LexResult) {
    res.string_ranges.push(ByteRange { start, end });
    let bytes = text.as_bytes();
    let content_start = start + 1;
    let content_end = if end > start + 1 && bytes.get(end - 1) == Some(&bytes[start]) {
        end - 1
    } else {
        end
    };
    if content_end > content_start {
        res.embedded_regions.push(EmbeddedRegion {
            start: content_start,
            end: content_end,
            language: EmbeddedLang::Sql,
        });
    }
    res.tokens.push(LexToken {
        start,
        end: content_start,
        category: TokenCategory::String,
    });
    if end > content_end {
        res.tokens.push(LexToken {
            start: content_end,
            end,
            category: TokenCategory::String,
        });
    }

    let mut i = content_start;
    while i < content_end {
        if bytes[i] == b'#' {
            if bytes.get(i + 1) == Some(&b'#') {
                i += 2;
                continue;
            }
            if let Some(rel_close) = text[i + 1..content_end].find('#') {
                let close = i + 1 + rel_close;
                res.tokens.push(LexToken {
                    start: i,
                    end: i + 1,
                    category: TokenCategory::StringSpecial,
                });
                lex_script_slice(text, i + 1, close, res);
                res.tokens.push(LexToken {
                    start: close,
                    end: close + 1,
                    category: TokenCategory::StringSpecial,
                });
                i = close + 1;
                continue;
            }
        }
        i += text[i..].chars().next().map_or(1, char::len_utf8);
    }
}

pub fn lex_script_slice(text: &str, start_offset: usize, end_offset: usize, res: &mut LexResult) {
    let bytes = text.as_bytes();
    let cat = catalog();
    let mut i = start_offset;
    let mut brace_stack: Vec<usize> = Vec::new();
    let mut prev_word: Option<&str> = None;
    let mut prev_punct: Option<u8> = None;
    // SQL string arguments of `queryExecute(...)`: its first argument, or an `sql:` /
    // `query:` named argument directly inside the call. `sql_depth` is the parenthesis
    // depth of that call, 0 outside it.
    let mut sql_depth = 0u32;
    let mut sql_open_pending = false;
    let mut sql_arg = false;

    while i < end_offset {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if bytes[i..end_offset].starts_with(b"//") {
            let nl = text[i..end_offset]
                .find('\n')
                .map_or(end_offset, |n| i + n);
            let is_doc = bytes[i..end_offset].starts_with(b"///")
                && !bytes[i..end_offset].starts_with(b"////");
            res.comments.push(CommentSpan {
                start: i,
                end: nl,
                is_doc,
                is_tag_comment: false,
            });
            res.tokens.push(LexToken {
                start: i,
                end: nl,
                category: if is_doc {
                    TokenCategory::DocComment
                } else {
                    TokenCategory::Comment
                },
            });
            i = nl;
        } else if bytes[i..end_offset].starts_with(b"/*") {
            let close = text[i + 2..end_offset]
                .find("*/")
                .map_or(end_offset, |n| i + 2 + n + 2);
            let is_doc = bytes[i..end_offset].starts_with(b"/**")
                && !bytes[i..end_offset].starts_with(b"/**/");
            res.comments.push(CommentSpan {
                start: i,
                end: close,
                is_doc,
                is_tag_comment: false,
            });
            res.tokens.push(LexToken {
                start: i,
                end: close,
                category: if is_doc {
                    TokenCategory::DocComment
                } else {
                    TokenCategory::Comment
                },
            });
            i = close;
        } else if b == b'"' || b == b'\'' {
            let s_end = scan_cfml_string_end_bounded(text, i, end_offset);
            if sql_arg && sql_depth > 0 {
                emit_sql_string(text, i, s_end, res);
            } else {
                emit_string_tokens(text, i, s_end, res);
            }
            prev_word = None;
            prev_punct = None;
            sql_arg = false;
            i = s_end;
        } else if b.is_ascii_digit() {
            let num_end = scan_number(bytes, i, end_offset);
            res.tokens.push(LexToken {
                start: i,
                end: num_end,
                category: TokenCategory::Number,
            });
            prev_word = None;
            prev_punct = None;
            sql_arg = false;
            i = num_end;
        } else if is_ident_start(b) {
            let w_start = i;
            while i < end_offset && is_ident_char(bytes[i]) {
                i += 1;
            }
            let word = &text[w_start..i];
            let lower = word.to_ascii_lowercase();

            // Peek next non-whitespace byte
            let mut look = i;
            while look < end_offset && bytes[look].is_ascii_whitespace() {
                look += 1;
            }
            let next_byte = if look < end_offset {
                Some(bytes[look])
            } else {
                None
            };

            let category = if prev_punct == Some(b'.') {
                if next_byte == Some(b'(') {
                    TokenCategory::FunctionCall
                } else {
                    TokenCategory::Property
                }
            } else if ATOMS.contains(&lower.as_str()) {
                TokenCategory::Atom
            } else if WORD_OPERATORS.contains(&lower.as_str()) {
                TokenCategory::Operator
            } else if KEYWORDS.contains(&lower.as_str()) {
                TokenCategory::Keyword
            } else if DATA_TYPES.contains(&lower.as_str()) {
                TokenCategory::Type
            } else if prev_word.is_some_and(|pw| pw.eq_ignore_ascii_case("function")) {
                TokenCategory::Function
            } else if prev_word.is_some_and(|pw| {
                pw.eq_ignore_ascii_case("new")
                    || pw.eq_ignore_ascii_case("extends")
                    || pw.eq_ignore_ascii_case("implements")
            }) {
                TokenCategory::Type
            } else if find_scope(&lower).is_some() {
                TokenCategory::SelfVariable
            } else if next_byte == Some(b'(') {
                if cat.get_function(&lower).is_some() {
                    TokenCategory::Builtin
                } else {
                    TokenCategory::FunctionCall
                }
            } else if word.len() > 1
                && word
                    .bytes()
                    .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == b'_')
            {
                TokenCategory::Atom
            } else {
                TokenCategory::Variable
            };

            // `sql:` / `query:` directly in `queryExecute(...)` names its SQL argument;
            // `queryexecute(` opens a call whose first argument is SQL.
            sql_arg = sql_depth == 1
                && (lower == "sql" || lower == "query")
                && matches!(next_byte, Some(b':') | Some(b'='));
            sql_open_pending = lower == "queryexecute" && next_byte == Some(b'(');

            res.tokens.push(LexToken {
                start: w_start,
                end: i,
                category,
            });
            prev_word = Some(word);
            prev_punct = None;
        } else if b"(){}[];,.".contains(&b) {
            if b == b'{' {
                brace_stack.push(i);
            } else if b == b'}'
                && let Some(open_at) = brace_stack.pop()
            {
                res.brace_folds.push(ByteRange {
                    start: open_at,
                    end: i + 1,
                });
            }
            match b {
                b'(' if sql_open_pending => {
                    sql_depth = if sql_depth == 0 { 1 } else { sql_depth + 1 };
                    sql_open_pending = false;
                    sql_arg = true;
                }
                b'(' => {
                    if sql_depth > 0 {
                        sql_depth += 1;
                    }
                    sql_arg = false;
                    sql_open_pending = false;
                }
                b')' => {
                    sql_depth = sql_depth.saturating_sub(1);
                    sql_arg = false;
                    sql_open_pending = false;
                }
                b',' => {
                    // Only the first argument of the call is positional SQL; the next
                    // argument starts with `params:` / `options:` instead.
                    if sql_depth <= 1 {
                        sql_arg = false;
                    }
                    sql_open_pending = false;
                }
                _ => {
                    sql_arg = false;
                    sql_open_pending = false;
                }
            }
            res.tokens.push(LexToken {
                start: i,
                end: i + 1,
                category: TokenCategory::Punctuation,
            });
            prev_word = None;
            prev_punct = Some(b);
            i += 1;
        } else if b"+-*/%=!<>&|^~?:@".contains(&b) {
            let op_start = i;
            while i < end_offset
                && b"+-*/%=!<>&|^~?:@".contains(&bytes[i])
                && !bytes[i..end_offset].starts_with(b"//")
                && !bytes[i..end_offset].starts_with(b"/*")
            {
                i += 1;
            }
            res.tokens.push(LexToken {
                start: op_start,
                end: i,
                category: TokenCategory::Operator,
            });
            // `:` / `=` may be the separator of the `sql` / `query` argument name; any
            // other operator ends the expectation of a SQL string.
            if i - op_start != 1 || !matches!(bytes[op_start], b':' | b'=') {
                sql_arg = false;
                sql_open_pending = false;
            }
            prev_word = None;
            prev_punct = None;
        } else {
            prev_word = None;
            prev_punct = None;
            i += text[i..].chars().next().map_or(1, char::len_utf8);
        }
    }
}

fn scan_cfml_string_end_bounded(text: &str, open: usize, limit: usize) -> usize {
    let bytes = text.as_bytes();
    let quote = bytes[open];
    let mut i = open + 1;
    while i < limit {
        if bytes[i] == quote {
            if i + 1 < limit && bytes[i + 1] == quote {
                i += 2;
                continue;
            }
            return i + 1;
        }
        i += text[i..].chars().next().map_or(1, char::len_utf8);
    }
    limit
}

fn scan_number(bytes: &[u8], mut i: usize, limit: usize) -> usize {
    while i < limit && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
        i += 1;
    }
    if i + 1 < limit && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
        i += 1;
        while i < limit && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
            i += 1;
        }
    }
    if i < limit && (bytes[i] == b'e' || bytes[i] == b'E') {
        let mut j = i + 1;
        if j < limit && (bytes[j] == b'+' || bytes[j] == b'-') {
            j += 1;
        }
        if j < limit && bytes[j].is_ascii_digit() {
            i = j;
            while i < limit && bytes[i].is_ascii_digit() {
                i += 1;
            }
        }
    }
    i
}

pub fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b'$'
}

pub fn is_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}
