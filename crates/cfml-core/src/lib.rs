//! Pure-Rust CFML & CFScript language core: CFDocs catalog, lexer, syntax
//! outline/folding/injections, component parser, and editor intelligence.

pub mod catalog;
pub mod features;
pub mod lexer;
pub mod parser;
pub mod syntax;

use std::collections::HashMap;

/// 0-based line and UTF-16 code unit column (matching OpenIDEA & LSP).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TextPos {
    pub line: u32,
    pub character: u32,
}

impl TextPos {
    pub const fn new(line: u32, character: u32) -> Self {
        Self { line, character }
    }
}

/// Half-open UTF-16 range in a document.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TextSpan {
    pub start: TextPos,
    pub end: TextPos,
}

impl TextSpan {
    pub const fn new(start: TextPos, end: TextPos) -> Self {
        Self { start, end }
    }
}

/// Fast line-start index for O(log N) byte-offset <-> UTF-16 position conversion.
#[derive(Clone, Debug)]
pub struct LineIndex {
    line_starts: Vec<usize>,
}

impl LineIndex {
    pub fn new(text: &str) -> Self {
        let mut line_starts = vec![0];
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' {
                line_starts.push(i + 1);
            }
        }
        Self { line_starts }
    }

    pub fn pos_at(&self, text: &str, byte_offset: usize) -> TextPos {
        let clamped = clamp_char_boundary(text, byte_offset);
        let line = match self.line_starts.binary_search(&clamped) {
            Ok(idx) => idx,
            Err(idx) => idx.saturating_sub(1),
        };
        let line_start = self.line_starts[line];
        let col_utf16 = text[line_start..clamped].encode_utf16().count() as u32;
        TextPos::new(line as u32, col_utf16)
    }

    pub fn span_at(&self, text: &str, start_byte: usize, end_byte: usize) -> TextSpan {
        let s = start_byte.min(end_byte);
        let e = start_byte.max(end_byte);
        TextSpan::new(self.pos_at(text, s), self.pos_at(text, e))
    }

    pub fn byte_at(&self, text: &str, pos: TextPos) -> usize {
        let line = pos.line as usize;
        if line >= self.line_starts.len() {
            return text.len();
        }
        let start = self.line_starts[line];
        let end = self
            .line_starts
            .get(line + 1)
            .copied()
            .unwrap_or(text.len());
        let line_slice = text[start..end].strip_suffix('\n').unwrap_or(&text[start..end]);
        let line_slice = line_slice.strip_suffix('\r').unwrap_or(line_slice);
        let mut utf16_seen = 0u32;
        for (idx, ch) in line_slice.char_indices() {
            if utf16_seen >= pos.character {
                return start + idx;
            }
            utf16_seen += ch.len_utf16() as u32;
        }
        start + line_slice.len()
    }
}

pub fn clamp_char_boundary(text: &str, offset: usize) -> usize {
    let mut at = offset.min(text.len());
    while at > 0 && !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// Bounded per-(path, version, text-hash) cache for parsed document scans.
#[derive(Debug)]
pub struct DocCache<T> {
    entries: HashMap<String, CachedDoc<T>>,
    max_entries: usize,
}

#[derive(Debug)]
struct CachedDoc<T> {
    version: u64,
    text_len: usize,
    text_hash: u64,
    value: T,
}

impl<T> Default for DocCache<T> {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            max_entries: 64,
        }
    }
}

impl<T: Default> DocCache<T> {
    pub fn get_or_insert(&mut self, path: &str, version: u64, text: &str) -> &mut T {
        let hash = fnv1a_64(text.as_bytes());
        let len = text.len();
        let needs_reset = self.entries.get(path).is_none_or(|c| {
            c.version != version || c.text_len != len || c.text_hash != hash
        });
        if needs_reset {
            if self.entries.len() >= self.max_entries
                && !self.entries.contains_key(path)
                && let Some(evict) = self.entries.keys().next().cloned()
            {
                self.entries.remove(&evict);
            }
            self.entries.insert(
                path.to_owned(),
                CachedDoc {
                    version,
                    text_len: len,
                    text_hash: hash,
                    value: T::default(),
                },
            );
        }
        &mut self.entries.get_mut(path).expect("inserted").value
    }

    pub fn invalidate(&mut self, path: &str) {
        self.entries.remove(path);
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Returns `true` if `path` is a `.cfc` component file (case-insensitive).
pub fn is_cfc_path(path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("cfc"))
}

/// Returns `true` if `path` is a `.cfs` CFScript file (case-insensitive).
pub fn is_cfs_path(path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("cfs"))
}

/// Returns `true` if `path` is a CFML/CFScript file.
pub fn is_cfml_path(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, ext)| {
        ext.eq_ignore_ascii_case("cfm")
            || ext.eq_ignore_ascii_case("cfml")
            || ext.eq_ignore_ascii_case("cfc")
            || ext.eq_ignore_ascii_case("cfs")
    })
}
