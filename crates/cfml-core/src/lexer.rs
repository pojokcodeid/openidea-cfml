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
        // A CFML tag nested in another tag's attribute list is read while that outer tag is
        // still being parsed, so it lands in `tags` first. Every other tag is already in source
        // order, so this is a no-op for them and restores it for the nested ones.
        res.tags.sort_by_key(|tag| tag.start);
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
    // How far the SQL body of an active `<cfquery>` has already been lexed for identifiers.
    let mut embedded_lexed = 0usize;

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
                if lang == EmbeddedLang::Sql && i > embedded_lexed {
                    lex_sql_body(text, embedded_lexed, i, res);
                }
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
                if lang == EmbeddedLang::Sql && is_cf_tag_start(text, i) {
                    if i > embedded_lexed {
                        lex_sql_body(text, embedded_lexed, i, res);
                    }
                    // Parse inline CFML tag inside cfquery.
                    i = parse_tag(text, i, res);
                    embedded_lexed = i;
                    continue;
                }
                if bytes[i] == b'#' {
                    if lang == EmbeddedLang::Sql && i > embedded_lexed {
                        lex_sql_body(text, embedded_lexed, i, res);
                        embedded_lexed = i;
                    }
                    if bytes.get(i + 1) == Some(&b'#') {
                        i += 2;
                        embedded_lexed = i;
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
                        embedded_lexed = i;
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
                    embedded_lexed = next_i;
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

/// `<cfif …>` / `</cfif>` — CFML tags may be embedded in the SQL body of a `<cfquery>`.
pub(crate) fn is_cf_tag_start(text: &str, i: usize) -> bool {
    let bytes = text.as_bytes();
    if bytes.get(i) != Some(&b'<') {
        return false;
    }
    let name = if bytes.get(i + 1) == Some(&b'/') {
        i + 2
    } else {
        i + 1
    };
    text.get(name..name + 2)
        .is_some_and(|p| p.eq_ignore_ascii_case("cf"))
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

        // A CFML tag nested inside this tag's attribute list, as in
        // `<option value="#i#" <cfif …>selected</cfif>>` — the usual way of making a single
        // attribute conditional. Read it as a tag of its own so its end tag has something to
        // close, then resume: `selected` really is an attribute of `<option>`, which is the
        // whole point of writing it that way.
        if bytes[i] == b'<' && is_cf_tag_start(text, i) {
            i = parse_tag(text, i, res).max(i + 1);
            continue;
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

/// Reserved words of CodeMirror's `StandardSQL` dialect — its keywords, types and
/// literals. The injected language colours those itself, and the host only colours the
/// subset it too marks `Keyword` ([`SQL_KEYWORD_TOKENS`]): a host token anywhere else
/// would fight the injected highlight for the same text. Sorted, for [`is_sql_reserved`].
const SQL_RESERVED: &[&str] = &[
    "absolute", "action", "add", "after", "all", "allocate", "alter", "and", "any", "are", "array",
    "as", "asc", "assertion", "at", "authorization", "before", "begin", "between", "binary", "bit",
    "boolean", "both", "breadth", "by", "call", "cascade", "cascaded", "case", "cast", "catalog",
    "char", "character", "check", "clob", "close", "collate", "collation", "column", "commit",
    "condition", "connect", "connection", "constraint", "constraints", "constructor", "continue",
    "corresponding", "count", "create", "cross", "cube", "current", "current_date",
    "current_default_transform_group", "current_path", "current_role", "current_time",
    "current_timestamp", "current_transform_group_for_type", "current_user", "cursor", "cycle",
    "data", "date", "day", "deallocate", "decimal", "declare", "default", "deferrable", "deferred",
    "delete", "depth", "deref", "desc", "describe", "descriptor", "deterministic", "diagnostics",
    "disconnect", "distinct", "do", "domain", "double", "drop", "dynamic", "each", "else",
    "elseif", "end", "end-exec", "equals", "escape", "except", "exception", "exec", "execute",
    "exists", "exit", "external", "false", "fetch", "first", "float", "for", "foreign", "found",
    "free", "from", "full", "function", "general", "get", "global", "go", "goto", "grant", "group",
    "grouping", "handle", "having", "hold", "hour", "identity", "if", "immediate", "in",
    "indicator", "initially", "inner", "inout", "input", "insert", "int", "integer", "intersect",
    "interval", "into", "is", "isolation", "join", "key", "language", "large", "last", "lateral",
    "leading", "leave", "left", "level", "like", "limit", "local", "localtime", "localtimestamp",
    "locator", "loop", "map", "match", "method", "minute", "modifies", "module", "month", "names",
    "national", "natural", "nchar", "nclob", "nesting", "new", "next", "no", "none", "not", "null",
    "numeric", "object", "of", "old", "on", "only", "open", "option", "or", "order", "ordinality",
    "out", "outer", "output", "overlaps", "pad", "parameter", "partial", "path", "precision",
    "prepare", "preserve", "primary", "prior", "privileges", "procedure", "public", "read",
    "reads", "real", "recursive", "redo", "ref", "references", "referencing", "relative",
    "release", "repeat", "resignal", "restrict", "result", "return", "returns", "revoke", "right",
    "role", "rollback", "rollup", "routine", "row", "rows", "savepoint", "schema", "scroll",
    "search", "second", "section", "select", "session", "session_user", "set", "sets", "signal",
    "similar", "size", "smallint", "some", "space", "specific", "specifictype", "sql",
    "sqlexception", "sqlstate", "sqlwarning", "start", "state", "static", "system_user", "table",
    "temporary", "then", "time", "timestamp", "timezone_hour", "timezone_minute", "to", "trailing",
    "transaction", "translation", "treat", "trigger", "true", "under", "undo", "union", "unique",
    "unknown", "unnest", "until", "update", "usage", "user", "using", "value", "values", "varchar",
    "varying", "view", "when", "whenever", "where", "while", "with", "without", "work", "write",
    "year", "zone",
];

/// A word that opens a table expression (`FROM t`, `JOIN t`, `INSERT INTO t`, …): it and the
/// alias right after it name tables, not columns.
const SQL_TABLE_OPEN: &[&str] =
    &["delete", "from", "index", "insert", "into", "join", "table", "update", "view"];

/// A word that closes a table expression; the identifiers after it are columns again.
const SQL_TABLE_CLOSE: &[&str] = &[
    "and", "as", "by", "case", "cross", "end", "except", "first", "full", "group", "having",
    "inner", "intersect", "left", "limit", "natural", "offset", "on", "or", "order", "outer",
    "over", "partition", "qualify", "returning", "right", "rows", "select", "set", "then", "union",
    "using", "values", "when", "where", "window",
];

fn is_sql_reserved(word: &str) -> bool {
    if word.bytes().all(|b| b.is_ascii_lowercase() || b == b'-' || b == b'_') {
        SQL_RESERVED.binary_search(&word).is_ok()
    } else {
        let lower = word.to_ascii_lowercase();
        SQL_RESERVED.binary_search(&lower.as_str()).is_ok()
    }
}

/// The words of [`SQL_RESERVED`] that CodeMirror's `StandardSQL` carries as its `Keyword` node —
/// `and`, `in`, `where`, `order` … — and not as a type, a boolean or a null literal.
///
/// Those are the only reserved words the host may colour itself. The injected language gives a
/// `Keyword` node the same `tags.keyword` the host gives [`TokenCategory::Keyword`], so where an
/// injection reaches the text the two marks are the same colour, and where it does not — a query
/// assembled in a string variable, on a document whose injection call the edit-path deadline
/// dropped — the keywords still light up instead of staying plain. The rest (`date`, `int`,
/// `true`, `null`) keeps its own tag in the injected language and is left to it.
///
/// Sorted, for [`is_sql_keyword_token`], and a subset of [`SQL_RESERVED`].
const SQL_KEYWORD_TOKENS: &[&str] = &[
    "absolute", "action", "add", "after", "all", "allocate", "alter", "and", "any", "are", "as",
    "asc", "assertion", "at", "authorization", "before", "begin", "between", "both", "breadth",
    "by", "call", "cascade", "cascaded", "case", "cast", "catalog", "check", "close", "collate",
    "collation", "column", "commit", "condition", "connect", "connection", "constraint",
    "constraints", "constructor", "continue", "corresponding", "count", "create", "cross",
    "cube", "current", "current_date", "current_default_transform_group", "current_path",
    "current_role", "current_time", "current_timestamp", "current_transform_group_for_type",
    "current_user", "cursor", "cycle", "data", "day", "deallocate", "declare", "default",
    "deferrable", "deferred", "delete", "depth", "deref", "desc", "describe", "descriptor",
    "deterministic", "diagnostics", "disconnect", "distinct", "do", "domain", "drop", "dynamic",
    "each", "else", "elseif", "end", "equals", "escape", "except", "exception", "exec",
    "execute", "exists", "exit", "external", "fetch", "first", "for", "foreign", "found",
    "free", "from", "full", "function", "general", "get", "global", "go", "goto", "grant",
    "group", "grouping", "handle", "having", "hold", "hour", "identity", "if", "immediate",
    "in", "indicator", "initially", "inner", "inout", "input", "insert", "intersect", "into",
    "is", "isolation", "join", "key", "language", "last", "lateral", "leading", "leave", "left",
    "level", "like", "limit", "local", "localtime", "localtimestamp", "locator", "loop", "map",
    "match", "method", "minute", "modifies", "module", "month", "names", "natural", "nesting",
    "new", "next", "no", "none", "not", "of", "old", "on", "only", "open", "option", "or",
    "order", "ordinality", "out", "outer", "output", "overlaps", "pad", "parameter", "partial",
    "path", "prepare", "preserve", "primary", "prior", "privileges", "procedure", "public",
    "read", "reads", "recursive", "redo", "ref", "references", "referencing", "relative",
    "release", "repeat", "resignal", "restrict", "result", "return", "returns", "revoke",
    "right", "role", "rollback", "rollup", "routine", "row", "rows", "savepoint", "schema",
    "scroll", "search", "second", "section", "select", "session", "session_user", "set", "sets",
    "signal", "similar", "size", "some", "space", "specific", "specifictype", "sql",
    "sqlexception", "sqlstate", "sqlwarning", "start", "state", "static", "system_user",
    "table", "temporary", "then", "timezone_hour", "timezone_minute", "to", "trailing",
    "transaction", "translation", "treat", "trigger", "under", "undo", "union", "unique",
    "unnest", "until", "update", "usage", "user", "using", "value", "values", "view", "when",
    "whenever", "where", "while", "with", "without", "work", "write", "year", "zone",
];

/// Whether the injected `StandardSQL` colours `word` with its `Keyword` node. Compares in place,
/// like [`is_sql_reserved`]: this runs for every word of every SQL string in the workspace.
fn is_sql_keyword_token(word: &str) -> bool {
    if word.bytes().all(|b| b.is_ascii_lowercase() || b == b'-' || b == b'_') {
        SQL_KEYWORD_TOKENS.binary_search(&word).is_ok()
    } else {
        let lower = word.to_ascii_lowercase();
        SQL_KEYWORD_TOKENS.binary_search(&lower.as_str()).is_ok()
    }
}

fn is_sql_word_start(b: u8) -> bool {
    b == b'_' || b.is_ascii_alphabetic() || b >= 0x80
}

fn skip_sql_word(text: &str, start: usize, end: usize) -> usize {
    let bytes = text.as_bytes();
    let mut i = start;
    while i < end && (is_sql_word_start(bytes[i]) || bytes[i].is_ascii_digit()) {
        i += 1;
    }
    i
}

fn skip_sql_number(text: &str, start: usize, end: usize) -> usize {
    let bytes = text.as_bytes();
    let mut i = start;
    while i < end {
        let b = bytes[i];
        let digit = b.is_ascii_digit() || b == b'_' || b.is_ascii_alphabetic();
        // A fractional part only continues when a digit follows the dot, so `a.b` stays dotted.
        let fraction = b == b'.' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit);
        if digit || fraction {
            i += 1;
        } else {
            break;
        }
    }
    i
}

/// Past a `'…'`, `"…"` or `` `…` `` run, honouring doubled quotes as an escape
/// (the dialect's rule) and stopping at the end of the range when unterminated.
fn skip_sql_quoted(text: &str, start: usize, end: usize) -> usize {
    let bytes = text.as_bytes();
    let quote = bytes[start];
    let mut i = start + 1;
    while i < end {
        if bytes[i] == quote {
            if bytes.get(i + 1) == Some(&quote) {
                i += 2;
                continue;
            }
            return i + 1;
        }
        i += 1;
    }
    end
}

/// Host tokens for the identifiers of an SQL body, so tables, aliases and columns pick up the
/// colour scheme's `type` / `variable` colours. The injected language tags every identifier as a
/// plain name, which the schemes leave uncoloured — that is why a query used to render as plain
/// white text. Keywords, numbers, strings, comments and operators stay with the injection: they
/// are already coloured there, and [`SQL_RESERVED`] keeps the host off them, so the two never
/// mark the same text twice.
///
/// `#...#` interpolations are skipped over and lexed as CFScript instead.
fn lex_sql_body(text: &str, start: usize, end: usize, res: &mut LexResult) {
    let bytes = text.as_bytes();
    let mut i = start;
    // The identifier right after `FROM` / `JOIN` / `INTO` … names a table; the bare identifiers
    // after it are aliases again, so the state is consumed by a single word.
    let mut table_pending = false;
    // The previous word ended with `.`, so this one is a column of the qualifier in front of it.
    let mut after_dot = false;

    while i < end {
        let b = bytes[i];
        if b == b'#' {
            if bytes.get(i + 1) == Some(&b'#') {
                i += 2;
                continue;
            }
            if let Some(rel) = text[i + 1..end].find('#') {
                let close = i + 1 + rel;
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
                after_dot = false;
                continue;
            }
            i += 1;
            after_dot = false;
            continue;
        }
        if b == b'-' && bytes.get(i + 1) == Some(&b'-') {
            i = text[i..end].find('\n').map_or(end, |n| i + n);
            after_dot = false;
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i = text[i + 2..end].find("*/").map_or(end, |n| i + 2 + n + 2);
            after_dot = false;
            continue;
        }
        if b == b'\'' || b == b'"' || b == b'`' {
            i = skip_sql_quoted(text, i, end);
            after_dot = false;
            continue;
        }
        if b == b'(' || b == b')' {
            table_pending = false;
            after_dot = false;
            i += 1;
            continue;
        }
        if b == b'?' || b == b':' || b == b'@' || b == b'$' {
            // A bind parameter. `?name` is a single `SpecialVar` node the injected language
            // leaves uncoloured; `:name` / `@name` tokenize as punctuation plus a plain word,
            // which may still be a keyword — in that case the injection owns it.
            let is_bind = b == b'?';
            let word_start = i + 1;
            if word_start < end && is_sql_word_start(bytes[word_start]) {
                let word_end = skip_sql_word(text, word_start, end);
                if is_bind || !is_sql_reserved(&text[word_start..word_end]) {
                    res.tokens.push(LexToken {
                        start: word_start,
                        end: word_end,
                        category: TokenCategory::Variable,
                    });
                }
                i = word_end;
            } else {
                i += 1;
            }
            after_dot = false;
            continue;
        }
        if b.is_ascii_digit() {
            i = skip_sql_number(text, i, end);
            after_dot = false;
            continue;
        }
        if b == b'.' {
            after_dot = true;
            i += 1;
            continue;
        }
        if is_sql_word_start(b) {
            let word_start = i;
            let word_end = skip_sql_word(text, i, end);
            let word = &text[word_start..word_end];
            let before_dot = bytes.get(word_end) == Some(&b'.');
            let was_dot = after_dot;
            after_dot = before_dot;
            i = word_end;

            let opens_table = SQL_TABLE_OPEN.iter().any(|w| w.eq_ignore_ascii_case(word));
            if opens_table {
                table_pending = true;
            } else if SQL_TABLE_CLOSE.iter().any(|w| w.eq_ignore_ascii_case(word)) {
                table_pending = false;
            }
            // Adjacent to a dot the injected language always emits a plain identifier, never a
            // keyword, so the host may colour those words too — `x.date` is a column, not a type.
            if !was_dot && !before_dot && is_sql_reserved(word) {
                // The reserved words the injected language marks `Keyword` are coloured here as
                // well, through the same tag it uses: identical where an injection reaches the
                // text, and the difference between a lit and a plain `AND` where it does not.
                if is_sql_keyword_token(word) {
                    res.tokens.push(LexToken {
                        start: word_start,
                        end: word_end,
                        category: TokenCategory::Keyword,
                    });
                }
                continue;
            }
            let takes_table_slot = table_pending && !opens_table;
            let category = if before_dot {
                // schema, table or alias in front of a column
                TokenCategory::Type
            } else if takes_table_slot {
                // the table itself, right after FROM / JOIN / …
                TokenCategory::Type
            } else if bytes.get(word_end) == Some(&b'(') {
                TokenCategory::FunctionCall
            } else {
                // columns and aliases
                TokenCategory::Variable
            };
            if takes_table_slot {
                table_pending = false;
            }
            res.tokens.push(LexToken {
                start: word_start,
                end: word_end,
                category,
            });
            continue;
        }
        after_dot = false;
        i += text[i..].chars().next().map_or(1, char::len_utf8);
    }
}

/// Whether `word` occurs in `s` as a whole word, so `FROM` matches `FROM users` / `from users`
/// but not `FROMAGE`. SQL is written in every case, so the match ignores it.
///
/// Compares in place: this runs for every string of every file the workspace index lexes, so
/// an allocation here would be paid thousands of times over.
fn has_word(s: &str, word: &str) -> bool {
    let sb = s.as_bytes();
    let wb = word.as_bytes();
    if wb.is_empty() || sb.len() < wb.len() {
        return false;
    }
    let (first_low, first_up) = (wb[0].to_ascii_lowercase(), wb[0].to_ascii_uppercase());
    for at in 0..=(sb.len() - wb.len()) {
        if sb[at] != first_low && sb[at] != first_up {
            continue;
        }
        if !sb[at..at + wb.len()].eq_ignore_ascii_case(wb) {
            continue;
        }
        let before = at == 0 || !is_ident_char(sb[at - 1]);
        let after = at + wb.len() == sb.len() || !is_ident_char(sb[at + wb.len()]);
        if before && after {
            return true;
        }
    }
    false
}

/// Object kinds `CREATE` / `ALTER` / `DROP` may be followed by. A word from this list is what
/// separates `CREATE TABLE users` from `"Create a new user record"`.
const DDL_OBJECTS: &[&str] = &[
    "TABLE",
    "VIEW",
    "INDEX",
    "PROCEDURE",
    "FUNCTION",
    "DATABASE",
    "SCHEMA",
    "TRIGGER",
    "EXTENSION",
    "CONSTRAINT",
    "SEQUENCE",
    "COLUMN",
    "UNIQUE",
    "PRIMARY",
    "FOREIGN",
    "KEY",
];

/// Whether a string literal is an SQL statement rather than prose.
///
/// Three shapes pass, matching what a CFML developer actually writes:
///
/// * a **statement** — a keyword first (`SELECT`…`FROM`, `UPDATE`…`SET`, a DDL object after
///   `CREATE`/`ALTER`/`DROP`) plus the body that makes it a statement;
/// * a **fragment** — the words that open the pieces a query is assembled from,
///   `LOCAL.sqlq &= "AND company_id = :company_id"`, plus an SQL signal in the rest;
/// * a **body** — a string that opens with a table or column name but carries an SQL keyword
///   further in, `textQuery &= "TTAMSHIFTDAILY.daytype … FROM … WHERE … ORDER BY …"`, the way
///   a query built over many lines reads once it is parked in a variable.
///
/// A string that merely mentions databases (`"Create a new user record"`), prose that
/// opens with a fragment word (`"and then we ship it"`) or markup (`"<p>set on</p>"`) never
/// passes. This is what colours a query parked in a variable, `LOCAL.txtQuery = "…"`, which is
/// never an argument of `queryExecute(...)` and never inside `<cfquery>`.
///
/// The keyword test runs on raw bytes and allocates nothing: this is called for *every*
/// string of *every* file, and a workspace index call must stay inside the host's per-call
/// CPU budget (5·10⁹ fuel), which a few allocations per string can blow through on a
/// project the size of this one.
pub(crate) fn looks_like_sql(content: &str) -> bool {
    let b = content.as_bytes();
    // Skip the opening quotes and whitespace — the quotes are part of `content`.
    let mut start = 0;
    while start < b.len() && (b[start].is_ascii_whitespace() || b[start] == b'"' || b[start] == b'\'')
    {
        start += 1;
    }
    // …and any punctuation (`#SELECT`, so a leading interpolation does not hide the keyword).
    let mut i = start;
    while i < b.len() && !is_ident_char(b[i]) {
        i += 1;
    }
    let kw_start = i;
    while i < b.len() && is_ident_char(b[i]) {
        i += 1;
    }
    // The keyword is ASCII and short; anything else — prose, HTML, JSON — returns right here
    // without reading the rest of the string.
    let kw = &b[kw_start..i];
    let found = |list: &'static [&'static str]| {
        list.iter()
            .any(|k| kw.len() == k.len() && kw.eq_ignore_ascii_case(k.as_bytes()))
    };
    let Some(first) = SQL_STARTERS
        .iter()
        .find(|k| kw.len() == k.len() && kw.eq_ignore_ascii_case(k.as_bytes()))
    else {
        // A fragment of a query being assembled across several statements. Its keyword alone
        // proves nothing (`"and then"`), so the rest of the string has to carry SQL.
        if found(SQL_FRAGMENTS) {
            // `"WHERE"` on its own is not a fragment either: like the Neovim config this
            // mirrors, the keyword must be followed by whitespace.
            return i < b.len()
                && b[i].is_ascii_whitespace()
                && has_sql_signal(&content[i..]);
        }
        // A piece of a query that opens with something else — a table or column name, as in
        // `textQuery &= "TTAMSHIFTDAILY.daytype … FROM … WHERE … ORDER BY …"`. The keyword may
        // then sit anywhere in the body, but a keyword over an equals sign is still prose
        // (`"Order = 5"`, `"sort=name&order=asc"`): it takes structure only SQL has — a
        // qualified name, a bind parameter, a comparison — to read as a query, and that
        // structure must sit in the SQL text itself, not inside a `#…#` interpolation, where
        // it belongs to CFScript. Markup is never SQL, however many of those words a
        // `<div>…</div>` happens to hold.
        let words = count_sql_keywords(content);
        return words > 0
            && !looks_like_markup(content)
            && has_sql_structure(content);
    };
    // `i` only ever stopped on a non-ASCII byte's first byte or an ASCII byte, so it is a
    // character boundary, and so is `start`.
    let stmt = content[start..].trim_end_matches(|c: char| c.is_whitespace() || c == '"' || c == '\'');
    let rest = &content[i..];
    // A keyword alone is not a query: `"Delete from cart"` and `"Please select a file from
    // disk"` are sentences. The clause, the bind parameter or the terminator is what a real
    // statement has and prose does not.
    match *first {
        // A column list is often parked on its own — `sql = "SELECT a, b" & "FROM c"` — so a
        // `SELECT` needs either the body of a statement or the table source. The other
        // statements keep both tests: `"Delete from cart"` has a `FROM` and is still prose.
        "SELECT" => has_sql_shape(stmt) || has_word(rest, "FROM"),
        "INSERT" | "MERGE" => has_sql_shape(stmt) && has_word(rest, "INTO"),
        "UPDATE" => has_sql_shape(stmt) && has_word(rest, "SET"),
        "DELETE" => has_sql_shape(stmt) && has_word(rest, "FROM"),
        // Narrow enough on their own: `TRUNCATE TABLE` and `CREATE TABLE` are never a sentence.
        "TRUNCATE" => rest
            .split_whitespace()
            .next()
            .is_some_and(|w| w.eq_ignore_ascii_case("TABLE")),
        // `CREATE OR REPLACE VIEW` and friends: skip the qualifiers before the object.
        "CREATE" | "ALTER" | "DROP" => rest
            .split_whitespace()
            .take(3)
            .find(|w| !w.eq_ignore_ascii_case("OR") && !w.eq_ignore_ascii_case("REPLACE"))
            .is_some_and(|w| DDL_OBJECTS.iter().any(|o| o.eq_ignore_ascii_case(w))),
        // A common-table-expression `WITH`; prose that opens with "With" has no SELECT in it.
        "WITH" => has_word(rest, "SELECT") && has_word(rest, "FROM"),
        _ => false,
    }
}

/// Words that may open a statement — the whole fast path of [`looks_like_sql`] hangs on this
/// list, so it stays short and the entries stay uppercase ASCII.
const SQL_STARTERS: &[&str] = &[
    "SELECT", "INSERT", "UPDATE", "DELETE", "MERGE", "TRUNCATE", "CREATE", "ALTER", "DROP", "WITH",
];

/// Words that may open a *piece* of a statement: the `AND`/`WHERE`/`ORDER BY` … a query is
/// built out of, one string at a time. Kept in sync with the `FRAG_START` table of the
/// Neovim config this plugin replaces, so a file looks the same in both editors.
const SQL_FRAGMENTS: &[&str] = &[
    "AND", "OR", "WHERE", "ON", "JOIN", "LEFT", "RIGHT", "INNER", "OUTER", "FULL", "CROSS",
    "GROUP", "ORDER", "HAVING", "SET", "FROM", "UNION", "VALUES", "LIMIT", "OFFSET",
];

/// Clauses a real statement carries and a sentence mentioning one does not: a
/// `WHERE`/`ORDER BY`/`VALUES` …, an SQL signal, the punctuation of a column list or a call,
/// or a trailing `;`. Case is irrelevant — `has_word` ignores it — and so is the exact mix:
/// any one of them is enough. A line break is deliberately *not* one:
/// `"Insert into the list below:\n1. first"` is a message, not a query.
fn has_sql_shape(s: &str) -> bool {
    const CLAUSES: &[&str] = &[
        "WHERE",
        "ORDER",
        "GROUP",
        "HAVING",
        "LIMIT",
        "OFFSET",
        "VALUES",
        "SET",
        "RETURNING",
        "UNION",
        "INTERSECT",
        "EXCEPT",
        "JOIN",
    ];
    s.trim_end().ends_with(';')
        || CLAUSES.iter().any(|c| has_word(s, c))
        || has_sql_signal(s)
        // A column list, a call or a star: `SELECT a, b FROM c` and `SELECT count(*) FROM (…)`
        // carry no clause at all, and no message is written like either.
        || s.bytes().any(|c| matches!(c, b'(' | b')' | b',' | b'*'))
}

/// What makes the rest of a string read as SQL rather than as English: a `:bind` parameter,
/// a qualified name (`EC.company_id`), a comparison, or the `by` of `GROUP BY`/`ORDER BY`.
///
/// The tests run on raw bytes, in one pass, and allocate nothing — see [`looks_like_sql`] for
/// why that matters. A colon only counts when it faces a letter or an underscore, so `12:30`
/// and `http://` stay prose; a dot only counts between identifier characters, so the `1. first`
/// of an enumerated list stays prose too.
fn has_sql_signal(s: &str) -> bool {
    sql_signal(s, true)
}

/// [`has_sql_signal`] without the bare `=`: a qualified name, a bind parameter, a comparison
/// or the `by` of `GROUP BY` is structure only SQL has, while `"Order = 5"` and
/// `"sort=name&order=asc"` are prose with an equals sign in it.
fn has_structural_sql_signal(s: &str) -> bool {
    sql_signal(s, false)
}

/// [`has_structural_sql_signal`] with every `#…#` interpolation cut out, and without `BY`.
///
/// Between the hashes the text is CFScript, not query text: in
/// `"You have reached your '#getSettingWFH.policy_type#' quota … and try again"` the dotted
/// name belongs to a function call, so the string carries no SQL structure — while a real
/// query spells its qualified names and bind parameters out in the SQL itself. `BY` is left
/// out here because English prose uses it in every other sentence (`"… this week by policy"`),
/// and the clauses it opens (`GROUP BY`, `ORDER BY`) are caught as fragments instead. A `##`
/// is a literal hash and a lone `#` is a character, so neither hides what follows it.
///
/// One pass and no allocation, like every test in this file.
fn has_sql_structure(s: &str) -> bool {
    let b = s.as_bytes();
    let mut at = 0usize;
    while at < b.len() {
        if b[at] == b'#' {
            if b.get(at + 1) == Some(&b'#') {
                at += 2;
                continue;
            }
            match b[at + 1..].iter().position(|&c| c == b'#') {
                Some(close) => at += close + 2,
                // No closing hash: a literal `#`, and the rest stays visible.
                None => at += 1,
            }
            continue;
        }
        match b[at] {
            b'<' | b'>' => return true,
            b':' if b
                .get(at + 1)
                .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_') =>
            {
                return true
            }
            // After a jump the byte before a visible `.` is `#`, which is not an identifier
            // character, so a `.name` inside an interpolation never counts here.
            b'.' if at > 0
                && (b[at - 1].is_ascii_alphanumeric() || b[at - 1] == b'_')
                && b
                    .get(at + 1)
                    .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_') =>
            {
                return true
            }
            _ => {}
        }
        at += 1;
    }
    false
}

fn sql_signal(s: &str, counts_eq: bool) -> bool {
    let b = s.as_bytes();
    for at in 0..b.len() {
        match b[at] {
            b'=' | b'<' | b'>' if counts_eq => return true,
            b':' if b
                .get(at + 1)
                .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_') =>
            {
                return true
            }
            b'.' if at > 0
                && (b[at - 1].is_ascii_alphanumeric() || b[at - 1] == b'_')
                && b
                    .get(at + 1)
                    .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_') =>
            {
                return true
            }
            b'<' | b'>' => return true,
            _ => {}
        }
    }
    has_word(s, "BY")
}

/// A `=`/`<`/`>` that faces an operand — `"Order = "` ends at the equals sign and stays half a
/// message, while `company_id = 1` and `AND day_no < 5` are conditions.
fn has_facing_operator(s: &str) -> bool {
    let b = s.as_bytes();
    for at in 0..b.len() {
        if matches!(b[at], b'=' | b'<' | b'>')
            && b[at + 1..]
                .iter()
                .find(|c| !c.is_ascii_whitespace())
                .is_some_and(|c| *c != b'"' && *c != b'\'')
        {
            return true;
        }
        if b[at] == b':'
            && b
                .get(at + 1)
                .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
        {
            return true;
        }
    }
    false
}

/// A `&`-concatenated piece of a query being assembled:
/// `textQuery &= "TTAMSHIFTDAILY.daytype daytype, …"` or `textQuery &= "a.b = :id"`. It takes a
/// condition that carries structure — a qualified name or a bind parameter, not the bare `=` of
/// `url = "index.cfm?sort=" & "name&order=asc"` — or a comma-separated list with an SQL signal
/// in it. `"See " & "docs.cfm"` and `"Hello, " & "world"` have neither, and a piece that opens
/// a tag is HTML built the same way, not SQL.
fn is_assembled_sql(s: &str) -> bool {
    !looks_like_markup(s)
        && (has_comma(s) && has_sql_signal(s)
            || has_facing_operator(s) && has_structural_sql_signal(s))
}

fn has_comma(s: &str) -> bool {
    s.bytes().any(|c| c == b',')
}

/// Whether `s` holds a markup open tag — `<div`, `</td`, `<!---` with the `>` that closes it —
/// which the `a < b` of a condition does not have. HTML is built by `&`-concatenation in CFML
/// just like a query is, so the two need telling apart before a piece is read as SQL.
fn looks_like_markup(s: &str) -> bool {
    let b = s.as_bytes();
    b.iter().position(|&c| c == b'<').is_some_and(|at| {
        b.get(at + 1)
            .is_some_and(|c| c.is_ascii_alphabetic() || matches!(c, b'/' | b'!'))
            && b[at + 1..].contains(&b'>')
    })
}

/// SQL keywords wherever they sit in a string, not only in first position: the statement
/// openers, the fragment words and the clauses a fragment rarely spells out. [`looks_like_sql`]
/// counts these when the string does not *open* with one, because a query assembled across
/// statements usually opens with a table or column name —
/// `textQuery &= "TTAMSHIFTDAILY.daytype … FROM … WHERE … ORDER BY …"`.
///
/// Kept as the union of [`SQL_STARTERS`] and [`SQL_FRAGMENTS`] plus the clauses only
/// [`has_sql_shape`] knows.
const SQL_KEYWORDS: &[&str] = &[
    "SELECT", "INSERT", "UPDATE", "DELETE", "MERGE", "TRUNCATE", "CREATE", "ALTER", "DROP", "WITH",
    "AND", "OR", "WHERE", "ON", "JOIN", "LEFT", "RIGHT", "INNER", "OUTER", "FULL", "CROSS",
    "GROUP", "ORDER", "HAVING", "SET", "FROM", "UNION", "VALUES", "LIMIT", "OFFSET", "RETURNING",
    "INTERSECT", "EXCEPT",
];

/// How many SQL keywords `s` carries as whole words — `from` counts in `… FROM users` and not
/// in `fromage`. Word-at-a-time and allocation-free, like every test in this file: this runs
/// for every string of every file the workspace index lexes.
fn count_sql_keywords(s: &str) -> usize {
    let b = s.as_bytes();
    let mut words = 0;
    let mut i = 0;
    while i < b.len() {
        if !is_ident_start(b[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < b.len() && is_ident_char(b[i]) {
            i += 1;
        }
        let word = &b[start..i];
        if SQL_KEYWORDS
            .iter()
            .any(|k| k.len() == word.len() && word.eq_ignore_ascii_case(k.as_bytes()))
        {
            words += 1;
        }
    }
    words
}

/// The string argument of `queryExecute(...)`: its body becomes an embedded `sql` region,
/// exactly like the body of `<cfquery>`, so the injected language colours it while the host
/// adds tokens only for the identifiers it would leave white.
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

    lex_sql_body(text, content_start, content_end, res);
}

pub fn lex_script_slice(text: &str, start_offset: usize, end_offset: usize, res: &mut LexResult) {
    let bytes = text.as_bytes();
    let cat = catalog();
    let mut i = start_offset;
    let mut brace_stack: Vec<usize> = Vec::new();
    let mut prev_word: Option<&str> = None;
    let mut prev_punct: Option<u8> = None;
    // The operator token right before the current one, so a string that directly follows `&`
    // or `&=` can be read as the next piece of the query being assembled — see
    // [`is_assembled_sql`].
    let mut prev_op: Option<&str> = None;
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
            let piece = matches!(prev_op, Some("&") | Some("&="));
            if (sql_arg && sql_depth > 0)
                || looks_like_sql(&text[i..s_end])
                || (piece && is_assembled_sql(&text[i..s_end]))
            {
                emit_sql_string(text, i, s_end, res);
            } else {
                emit_string_tokens(text, i, s_end, res);
            }
            prev_word = None;
            prev_punct = None;
            prev_op = None;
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
            prev_op = None;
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
            prev_op = None;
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
            prev_op = None;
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
            prev_op = Some(&text[op_start..i]);
        } else {
            prev_word = None;
            prev_punct = None;
            prev_op = None;
            i += text[i..].chars().next().map_or(1, char::len_utf8);
        }
    }
}

fn scan_cfml_string_end_bounded(text: &str, open: usize, limit: usize) -> usize {
    let bytes = text.as_bytes();
    let quote = bytes[open];
    let mut i = open + 1;
    while i < limit {
        let b = bytes[i];
        // `#...#` is CFScript, so a quote inside it is not the string's terminator:
        // `q = "#u.name#" & " and more"` holds two strings, and a query whose interpolation
        // carries quotes (`#cond eq "Y" ? "and a = 1" : ""#`) runs to its real closing quote.
        if b == b'#' && bytes.get(i + 1) != Some(&b'#') {
            match find_hash_interpolation(text, i, limit) {
                Some(close) => i = close,
                // A `#` that does not open an expression is ordinary text of the string.
                None => i += 1,
            }
            continue;
        }
        if b == quote {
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

/// The index just past the `#` closing the interpolation that opens at `hash`, or `None` when
/// that `#` is ordinary text. Guards the cases where a plain `find('#')` would run past the
/// string's own closing quote and swallow the code behind it — `"#"` / `"#5"; a = 1; "#"` —
/// while still stepping over a real expression that holds quotes of its own.
fn find_hash_interpolation(text: &str, hash: usize, limit: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut i = hash + 1;
    // An expression never starts with a quote (or another `#`, or a line break): those are the
    // string's own characters sitting right behind a literal `#`.
    match bytes.get(i)? {
        b'"' | b'\'' | b'#' | b'\n' | b'\r' => return None,
        _ => {}
    }
    // Inside the expression a quote opens a nested string, whose `#` and line break are not
    // ours; depth keeps a `;` of a call or a block from ending the search early.
    let mut active: Option<u8> = None;
    let mut depth = 0usize;
    while i < limit {
        let b = bytes[i];
        // No statement ever sits inside `#...#`: a top-level `;` — quoted or not — means we are
        // reading the code behind the string (`"#5"; a = 1; b = "#"`), not an expression. A
        // `;` inside a call or a block is part of the expression and stays.
        if depth == 0 && b == b';' {
            return None;
        }
        if let Some(q) = active {
            if b == q {
                if bytes.get(i + 1) == Some(&q) {
                    i += 2; // doubled quote escape: "" or ''
                    continue;
                }
                active = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' | b'\'' => {
                active = Some(b);
                i += 1;
            }
            b'#' => return Some(i + 1),
            b'(' | b'{' | b'[' => {
                depth += 1;
                i += 1;
            }
            b')' | b'}' | b']' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            // An expression is written on one line; a line break outside a nested string means
            // the same as a `;` — we have left the interpolation behind.
            b'\n' | b'\r' if depth == 0 => return None,
            _ => i += 1,
        }
    }
    None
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
