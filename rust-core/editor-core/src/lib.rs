pub use shared_abi::{
    DiagnosticSpan, FoldIndicator, NativeHandle, RenderFrame, RenderLine, RgbaColor, StyledSpan,
    SuiteTheme,
};

use libloading::Library;
use regex::Regex;
use ropey::Rope;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use streaming_iterator::StreamingIterator;
use tree_sitter::{InputEdit, Language, Parser, Point, Query, QueryCursor, TextProvider, Tree};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BufferError {
    InvalidByteOffset {
        offset: usize,
        len_bytes: usize,
    },
    InvalidRange {
        start: usize,
        end: usize,
    },
    InvalidLine {
        line: usize,
        line_count: usize,
    },
    InvalidColumn {
        line: usize,
        column: usize,
        max_column: usize,
    },
}

impl fmt::Display for BufferError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidByteOffset { offset, len_bytes } => {
                write!(f, "byte offset {offset} is not valid for {len_bytes} bytes")
            }
            Self::InvalidRange { start, end } => {
                write!(f, "invalid byte range {start}..{end}")
            }
            Self::InvalidLine { line, line_count } => {
                write!(f, "line {line} is not valid for {line_count} lines")
            }
            Self::InvalidColumn {
                line,
                column,
                max_column,
            } => write!(
                f,
                "column {column} is not valid for line {line} (maximum {max_column})"
            ),
        }
    }
}

impl std::error::Error for BufferError {}

#[derive(Debug, Clone)]
struct Edit {
    byte_offset: usize,
    removed: String,
    inserted: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DocumentError {
    Buffer(BufferError),
    Syntax(SyntaxError),
    InvalidUtf16Offset { offset: usize, len_utf16: usize },
}

impl fmt::Display for DocumentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Buffer(err) => err.fmt(f),
            Self::Syntax(err) => write!(f, "syntax error: {err:?}"),
            Self::InvalidUtf16Offset { offset, len_utf16 } => {
                write!(f, "UTF-16 offset {offset} is not valid for {len_utf16} code units")
            }
        }
    }
}

impl std::error::Error for DocumentError {}

impl From<BufferError> for DocumentError {
    fn from(err: BufferError) -> Self {
        Self::Buffer(err)
    }
}

impl From<SyntaxError> for DocumentError {
    fn from(err: SyntaxError) -> Self {
        Self::Syntax(err)
    }
}

#[derive(Debug, Clone)]
pub struct TextBuffer {
    rope: Rope,
    undo_stack: Vec<Edit>,
    redo_stack: Vec<Edit>,
}

impl Default for TextBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl TextBuffer {
    pub fn new() -> Self {
        Self::from_text("")
    }

    pub fn from_text(text: &str) -> Self {
        Self {
            rope: Rope::from_str(text),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }

    pub fn len_bytes(&self) -> usize {
        self.rope.len_bytes()
    }

    pub fn len_chars(&self) -> usize {
        self.rope.len_chars()
    }

    pub fn is_empty(&self) -> bool {
        self.rope.len_chars() == 0
    }

    pub fn to_string(&self) -> String {
        self.rope.to_string()
    }

    pub fn insert(&mut self, byte_offset: usize, text: &str) -> Result<(), BufferError> {
        let char_index = self.byte_offset_to_char(byte_offset)?;
        if text.is_empty() {
            return Ok(());
        }

        self.rope.insert(char_index, text);
        self.undo_stack.push(Edit {
            byte_offset,
            removed: String::new(),
            inserted: text.to_owned(),
        });
        self.redo_stack.clear();
        Ok(())
    }

    pub fn delete(&mut self, start_byte: usize, end_byte: usize) -> Result<String, BufferError> {
        if start_byte > end_byte {
            return Err(BufferError::InvalidRange {
                start: start_byte,
                end: end_byte,
            });
        }

        let start_char = self.byte_offset_to_char(start_byte)?;
        let end_char = self.byte_offset_to_char(end_byte)?;
        if start_byte == end_byte {
            return Ok(String::new());
        }

        let removed = self.rope.slice(start_char..end_char).to_string();
        self.rope.remove(start_char..end_char);
        self.undo_stack.push(Edit {
            byte_offset: start_byte,
            removed: removed.clone(),
            inserted: String::new(),
        });
        self.redo_stack.clear();
        Ok(removed)
    }

    pub fn undo(&mut self) -> bool {
        self.undo_edit().is_some()
    }

    pub fn redo(&mut self) -> bool {
        self.redo_edit().is_some()
    }

    fn undo_edit(&mut self) -> Option<Edit> {
        let edit = self.undo_stack.pop()?;
        self.apply_edit(&edit, false);
        self.redo_stack.push(edit.clone());
        Some(edit)
    }

    fn redo_edit(&mut self) -> Option<Edit> {
        let edit = self.redo_stack.pop()?;
        self.apply_edit(&edit, true);
        self.undo_stack.push(edit.clone());
        Some(edit)
    }

    pub fn line_column_to_byte_offset(
        &self,
        line: usize,
        column: usize,
    ) -> Result<usize, BufferError> {
        let line_count = self.rope.len_lines();
        if line >= line_count {
            return Err(BufferError::InvalidLine { line, line_count });
        }

        let line_start = self.rope.line_to_char(line);
        let line_slice = self.rope.line(line);
        let mut content_chars = line_slice.len_chars();
        if content_chars > 0 && line_slice.char(content_chars - 1) == '\n' {
            content_chars -= 1;
            if content_chars > 0 && line_slice.char(content_chars - 1) == '\r' {
                content_chars -= 1;
            }
        }

        if column > content_chars {
            return Err(BufferError::InvalidColumn {
                line,
                column,
                max_column: content_chars,
            });
        }

        Ok(self.rope.char_to_byte(line_start + column))
    }

    fn byte_offset_to_char(&self, byte_offset: usize) -> Result<usize, BufferError> {
        let len_bytes = self.rope.len_bytes();
        let char_index = self.rope.try_byte_to_char(byte_offset).map_err(|_| {
            BufferError::InvalidByteOffset {
                offset: byte_offset,
                len_bytes,
            }
        })?;

        if self.rope.char_to_byte(char_index) != byte_offset {
            return Err(BufferError::InvalidByteOffset {
                offset: byte_offset,
                len_bytes,
            });
        }

        Ok(char_index)
    }

    fn apply_edit(&mut self, edit: &Edit, forward: bool) {
        let (remove, insert) = if forward {
            (&edit.removed, &edit.inserted)
        } else {
            (&edit.inserted, &edit.removed)
        };
        let start_char = self.rope.byte_to_char(edit.byte_offset);
        let end_char = start_char + remove.chars().count();
        if start_char != end_char {
            self.rope.remove(start_char..end_char);
        }
        if !insert.is_empty() {
            self.rope.insert(start_char, insert);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyntaxError {
    InvalidRange { start: usize, end: usize },
    InvalidByteOffset { offset: usize, len_bytes: usize },
    LanguageUnavailable,
    ParseUnavailable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanguageSpec {
    pub name: String,
    pub so_path: PathBuf,
    pub symbol_name: String,
    pub highlights_scm: String,
}

#[derive(Clone)]
struct RegisteredLanguage {
    _library: Option<Arc<Library>>,
    language: Language,
    highlights_scm: String,
}

#[derive(Clone, Default)]
pub struct LanguageRegistry {
    languages: HashMap<String, RegisteredLanguage>,
}

impl LanguageRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    pub fn register_test_language(
        &mut self,
        name: &str,
        language: Language,
        highlights_scm: &str,
    ) {
        self.languages.insert(
            name.trim().to_lowercase(),
            RegisteredLanguage {
                _library: None,
                language,
                highlights_scm: highlights_scm.trim_start_matches('\u{feff}').to_owned(),
            },
        );
    }

    pub fn load_dynamic(&mut self, spec: LanguageSpec) -> Result<(), SyntaxError> {
        let key = spec.name.trim().to_lowercase();
        if key.is_empty() || key == "plaintext" {
            return Err(SyntaxError::LanguageUnavailable);
        }
        let symbol = if spec.symbol_name.trim().is_empty() {
            format!("tree_sitter_{key}")
        } else {
            spec.symbol_name.trim().to_owned()
        };

        let library = unsafe {
            Library::new(&spec.so_path).or_else(|err| {
                if let Some(file_name) = spec.so_path.file_name() {
                    if Path::new(file_name) != spec.so_path.as_path() {
                        return Library::new(file_name);
                    }
                }
                Err(err)
            })
        }
        .map_err(|_| SyntaxError::LanguageUnavailable)?;
        let language = unsafe {
            let func = library
                .get::<unsafe extern "C" fn() -> *const tree_sitter::ffi::TSLanguage>(
                    symbol.as_bytes(),
                )
                .map_err(|_| SyntaxError::LanguageUnavailable)?;
            Language::from_raw(func())
        };
        let highlights_scm = spec.highlights_scm.trim_start_matches('\u{feff}').to_owned();
        Query::new(&language, &highlights_scm)
            .map_err(|_| SyntaxError::LanguageUnavailable)?;

        self.languages.insert(
            key,
            RegisteredLanguage {
                _library: Some(Arc::new(library)),
                language,
                highlights_scm,
            },
        );
        Ok(())
    }

    pub fn load_pack_dir(&mut self, dir: &Path) -> Result<String, SyntaxError> {
        let manifest = std::fs::read_to_string(dir.join("language.toml"))
            .map_err(|_| SyntaxError::LanguageUnavailable)?;
        let highlights_scm = std::fs::read_to_string(dir.join("highlights.scm"))
            .map_err(|_| SyntaxError::LanguageUnavailable)?;

        let mut name = String::new();
        let mut library_rel = String::new();
        let mut symbol_name = String::new();
        for raw_line in manifest.trim_start_matches('\u{feff}').lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                let key = k.trim();
                let val = v.trim().trim_matches('"').trim_matches('\'');
                match key {
                    "name" => name = val.to_lowercase(),
                    "library" => library_rel = val.to_owned(),
                    "symbol" => symbol_name = val.to_owned(),
                    _ => {}
                }
            }
        }
        if name.is_empty() || library_rel.is_empty() {
            return Err(SyntaxError::LanguageUnavailable);
        }
        let candidate_path = dir.join(&library_rel);
        let so_path = if candidate_path.exists() {
            candidate_path
        } else {
            PathBuf::from(&library_rel)
        };
        self.load_dynamic(LanguageSpec {
            name: name.clone(),
            so_path,
            symbol_name,
            highlights_scm,
        })?;
        Ok(name)
    }

    pub fn contains(&self, name: &str) -> bool {
        let key = name.trim().to_lowercase();
        key == "plaintext" || self.languages.contains_key(&key)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum HighlightKind {
    Key = 1,
    String = 2,
    Number = 3,
    Constant = 4,
    Comment = 5,
    Keyword = 6,
    Function = 7,
    Type = 8,
    Operator = 9,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HighlightSpan {
    pub start_byte: usize,
    pub end_byte: usize,
    pub kind: HighlightKind,
}

pub struct SyntaxHighlighter {
    parser: Parser,
    source: String,
    tree: Tree,
}

impl SyntaxHighlighter {
    #[cfg(test)]
    pub fn new() -> Result<Self, SyntaxError> {
        Self::from_language(tree_sitter_json::LANGUAGE.into())
    }

    pub fn from_language(language: Language) -> Result<Self, SyntaxError> {
        let mut parser = Parser::new();
        parser
            .set_language(&language)
            .map_err(|_| SyntaxError::LanguageUnavailable)?;
        let source = String::new();
        let tree = parser
            .parse(&source, None)
            .ok_or(SyntaxError::ParseUnavailable)?;
        Ok(Self {
            parser,
            source,
            tree,
        })
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn set_source(&mut self, source: &str) -> Result<(), SyntaxError> {
        let tree = self
            .parser
            .parse(source, None)
            .ok_or(SyntaxError::ParseUnavailable)?;
        self.source = source.to_owned();
        self.tree = tree;
        Ok(())
    }

    pub fn replace(
        &mut self,
        start_byte: usize,
        end_byte: usize,
        replacement: &str,
    ) -> Result<(), SyntaxError> {
        if start_byte > end_byte {
            return Err(SyntaxError::InvalidRange {
                start: start_byte,
                end: end_byte,
            });
        }

        for offset in [start_byte, end_byte] {
            if !self.source.is_char_boundary(offset) {
                return Err(SyntaxError::InvalidByteOffset {
                    offset,
                    len_bytes: self.source.len(),
                });
            }
        }

        let start_position = point_at(&self.source, start_byte);
        let old_end_position = point_at(&self.source, end_byte);
        let new_end_position = advance_point(start_position, replacement);
        let mut edited_tree = self.tree.clone();
        edited_tree.edit(&InputEdit {
            start_byte,
            old_end_byte: end_byte,
            new_end_byte: start_byte + replacement.len(),
            start_position,
            old_end_position,
            new_end_position,
        });

        let mut new_source = self.source.clone();
        new_source.replace_range(start_byte..end_byte, replacement);
        let new_tree = self
            .parser
            .parse(&new_source, Some(&edited_tree))
            .ok_or(SyntaxError::ParseUnavailable)?;

        self.source = new_source;
        self.tree = new_tree;
        Ok(())
    }

    pub fn highlights(&self) -> Vec<HighlightSpan> {
        let mut spans = Vec::new();
        collect_highlights(self.tree.root_node(), &mut spans);
        spans.sort_by_key(|span| (span.start_byte, span.end_byte));
        spans
    }
}

fn point_at(source: &str, byte_offset: usize) -> Point {
    let prefix = &source[..byte_offset];
    let row = prefix.bytes().filter(|byte| *byte == b'\n').count();
    let column = prefix.rsplit('\n').next().map_or(0, str::len);
    Point { row, column }
}

fn advance_point(start: Point, text: &str) -> Point {
    match text.rfind('\n') {
        Some(newline) => Point {
            row: start.row + text.bytes().filter(|byte| *byte == b'\n').count(),
            column: text.len() - newline - 1,
        },
        None => Point {
            row: start.row,
            column: start.column + text.len(),
        },
    }
}

pub struct EditorDocument {
    buffer: TextBuffer,
    registry: LanguageRegistry,
    language_name: String,
    theme: SuiteTheme,
    parser: Parser,
    query: Option<Query>,
    tree: Option<Tree>,
    cursor_byte: usize,
    extra_cursors_byte: Vec<usize>,
    selection_anchor_byte: Option<usize>,
    diagnostics: Vec<DiagnosticSpan>,
    folded_lines: HashSet<usize>,
    custom_fold_ranges: Vec<(usize, usize)>,
    soft_wrap: bool,
    doc_revision: u64,
    cached_fold_ranges: std::cell::RefCell<Option<(u64, Vec<(usize, usize)>)>>,
    cached_max_line_chars: std::cell::RefCell<Option<(u64, usize)>>,
    cached_syntax_diagnostics: std::cell::RefCell<Option<(u64, Vec<DiagnosticSpan>)>>,
    cached_visible_indices: std::cell::RefCell<Option<(u64, Vec<usize>)>>,
    search_query: Option<(String, bool)>,
    cached_search_matches: std::cell::RefCell<Option<(u64, String, bool, Vec<(usize, usize)>)>>,
}

impl EditorDocument {
    pub fn new() -> Result<Self, SyntaxError> {
        Self::from_text("")
    }

    pub fn from_text(text: &str) -> Result<Self, SyntaxError> {
        Self::from_text_with_language(text, "plaintext")
    }

    pub fn from_text_with_language(
        text: &str,
        language_name: &str,
    ) -> Result<Self, SyntaxError> {
        let mut parser = Parser::new();
        let registry = LanguageRegistry::new();
        let buffer = TextBuffer::from_text(text);
        let normalized = language_name.trim().to_lowercase();
        let query = configure_parser(&mut parser, &registry, &normalized)?;
        let tree = if normalized == "plaintext" {
            None
        } else {
            Some(
                parse_rope(&mut parser, &buffer.rope, None)
                    .ok_or(SyntaxError::ParseUnavailable)?,
            )
        };
        Ok(Self {
            buffer,
            registry,
            language_name: normalized,
            theme: SuiteTheme::one_dark(),
            parser,
            query,
            tree,
            cursor_byte: 0,
            extra_cursors_byte: Vec::new(),
            selection_anchor_byte: None,
            diagnostics: Vec::new(),
            folded_lines: HashSet::new(),
            custom_fold_ranges: Vec::new(),
            soft_wrap: false,
            doc_revision: 1,
            cached_fold_ranges: std::cell::RefCell::new(None),
            cached_max_line_chars: std::cell::RefCell::new(None),
            cached_syntax_diagnostics: std::cell::RefCell::new(None),
            cached_visible_indices: std::cell::RefCell::new(None),
            search_query: None,
            cached_search_matches: std::cell::RefCell::new(None),
        })
    }

    pub fn doc_revision(&self) -> u64 {
        self.doc_revision
    }

    pub fn line_char_len(&self, doc_line: usize) -> usize {
        if doc_line >= self.buffer.rope.len_lines() {
            return 0;
        }
        let line = self.buffer.rope.line(doc_line);
        let mut len = line.len_chars();
        if len > 0 && line.char(len - 1) == '\n' {
            len -= 1;
            if len > 0 && line.char(len - 1) == '\r' {
                len -= 1;
            }
        }
        len
    }

    pub fn line_text_at(&self, doc_line: usize) -> String {
        if doc_line >= self.buffer.rope.len_lines() {
            return String::new();
        }
        let line_slice = self.buffer.rope.line(doc_line);
        let mut chars = line_slice.len_chars();
        if chars > 0 && line_slice.char(chars - 1) == '\n' {
            chars -= 1;
            if chars > 0 && line_slice.char(chars - 1) == '\r' {
                chars -= 1;
            }
        }
        line_slice.slice(..chars).to_string()
    }

    pub fn set_search_query(&mut self, pattern: &str, use_regex: bool) {
        if pattern.is_empty() {
            self.search_query = None;
        } else {
            self.search_query = Some((pattern.to_owned(), use_regex));
        }
    }

    pub fn clear_search_query(&mut self) {
        self.search_query = None;
        *self.cached_search_matches.borrow_mut() = None;
    }

    fn cached_matches(&self, pattern: &str, use_regex: bool) -> Vec<(usize, usize)> {
        if pattern.is_empty() {
            return Vec::new();
        }
        let rev = self.doc_revision;
        if let Some((c_rev, ref c_pat, c_rx, ref v)) = *self.cached_search_matches.borrow() {
            if c_rev == rev && c_pat == pattern && c_rx == use_regex {
                return v.clone();
            }
        }
        let matches = self.find_all(pattern, use_regex).unwrap_or_default();
        *self.cached_search_matches.borrow_mut() =
            Some((rev, pattern.to_owned(), use_regex, matches.clone()));
        matches
    }

    pub fn search_status(&self) -> (usize, usize) {
        let Some((ref pattern, use_regex)) = self.search_query else {
            return (0, 0);
        };
        let matches = self.cached_matches(pattern, use_regex);
        if matches.is_empty() {
            return (0, 0);
        }
        let sel = self.selection_bytes();
        let current = sel
            .and_then(|pair| matches.iter().position(|&m| m == pair))
            .map(|idx| idx + 1)
            .unwrap_or(0);
        (current, matches.len())
    }

    pub fn replace_current_match(&mut self, replacement: &str) -> Result<bool, DocumentError> {
        let Some((pattern, use_regex)) = self.search_query.clone() else {
            return Ok(false);
        };
        let Some((sel_s, sel_e)) = self.selection_bytes() else {
            return Ok(false);
        };
        let matches = self.cached_matches(&pattern, use_regex);
        if !matches.contains(&(sel_s, sel_e)) {
            return Ok(false);
        }
        self.replace_bytes(sel_s, sel_e, replacement)?;
        Ok(true)
    }

    fn bump_revision(&mut self) {
        self.doc_revision = self.doc_revision.wrapping_add(1);
    }

    pub fn set_diagnostics(&mut self, diagnostics: Vec<DiagnosticSpan>) {
        self.diagnostics = diagnostics;
    }

    pub fn diagnostics(&self) -> &[DiagnosticSpan] {
        &self.diagnostics
    }

    pub fn set_soft_wrap(&mut self, soft_wrap: bool) {
        self.soft_wrap = soft_wrap;
    }

    pub fn soft_wrap(&self) -> bool {
        self.soft_wrap
    }

    pub fn toggle_fold(&mut self, line_zero_based: usize) -> bool {
        let foldable = self.fold_ranges().iter().any(|&(s, _)| s == line_zero_based);
        if !foldable {
            return false;
        }
        if !self.folded_lines.remove(&line_zero_based) {
            self.folded_lines.insert(line_zero_based);
        }
        self.bump_revision();
        true
    }

    pub fn add_custom_fold_range(&mut self, start_line: usize, end_line: usize) {
        if end_line > start_line {
            self.custom_fold_ranges.push((start_line, end_line));
            self.custom_fold_ranges.sort_unstable();
            self.custom_fold_ranges.dedup();
            self.bump_revision();
        }
    }

    pub fn clear_custom_folds(&mut self) {
        self.custom_fold_ranges.clear();
        let valid_starts: HashSet<usize> = self.fold_ranges().into_iter().map(|(s, _)| s).collect();
        self.folded_lines.retain(|line| valid_starts.contains(line));
        self.bump_revision();
    }

    pub fn visible_line_indices(&self) -> Vec<usize> {
        let rev = self.doc_revision;
        if let Some((cached_rev, ref v)) = *self.cached_visible_indices.borrow() {
            if cached_rev == rev {
                return v.clone();
            }
        }
        let total = self.buffer.rope.len_lines().max(1);
        let result: Vec<usize> = if self.folded_lines.is_empty() {
            (0..total).collect()
        } else {
            let ranges = self.fold_ranges();
            let mut hidden = vec![false; total];
            for &(start, end) in &ranges {
                if self.folded_lines.contains(&start) {
                    for flag in hidden.iter_mut().take(end.min(total - 1) + 1).skip(start + 1) {
                        *flag = true;
                    }
                }
            }
            (0..total).filter(|&i| !hidden[i]).collect()
        };
        *self.cached_visible_indices.borrow_mut() = Some((rev, result.clone()));
        result
    }

    pub fn visible_line_count(&self) -> usize {
        self.visible_line_indices().len().max(1)
    }

    pub fn visual_row_to_doc_line(&self, visual_row: usize) -> usize {
        let visible = self.visible_line_indices();
        if visible.is_empty() {
            0
        } else {
            visible[visual_row.min(visible.len() - 1)]
        }
    }

    pub fn doc_line_to_visual_row(&self, doc_line: usize) -> usize {
        let visible = self.visible_line_indices();
        match visible.binary_search(&doc_line) {
            Ok(idx) => idx,
            Err(idx) => idx.saturating_sub(1),
        }
    }

    pub fn completion_candidates(&self, prefix: &str, limit: usize) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut items = Vec::new();
        let text = self.text();
        for word in text.split(|c: char| !c.is_alphanumeric() && c != '_') {
            if word.len() >= 2
                && word.starts_with(prefix)
                && word != prefix
                && seen.insert(word.to_owned())
            {
                items.push(word.to_owned());
                if items.len() >= limit {
                    break;
                }
            }
        }
        items
    }

    pub fn set_theme(&mut self, theme: SuiteTheme) {
        self.theme = theme;
    }

    pub fn theme(&self) -> SuiteTheme {
        self.theme
    }

    pub fn language_name(&self) -> &str {
        &self.language_name
    }

    pub fn load_dynamic_language(&mut self, spec: LanguageSpec) -> Result<(), SyntaxError> {
        let name = spec.name.trim().to_lowercase();
        self.registry.load_dynamic(spec)?;
        self.set_language(&name)
    }

    pub fn load_language_pack_dir(&mut self, dir: &Path) -> Result<String, SyntaxError> {
        let name = self.registry.load_pack_dir(dir)?;
        self.set_language(&name)?;
        Ok(name)
    }

    pub fn set_language(&mut self, language_name: &str) -> Result<(), SyntaxError> {
        let normalized = language_name.trim().to_lowercase();
        let query = configure_parser(&mut self.parser, &self.registry, &normalized)?;
        let tree = if normalized == "plaintext" {
            None
        } else {
            Some(
                parse_rope(&mut self.parser, &self.buffer.rope, None)
                    .ok_or(SyntaxError::ParseUnavailable)?,
            )
        };
        self.language_name = normalized;
        self.query = query;
        self.tree = tree;
        self.bump_revision();
        Ok(())
    }

    pub fn text(&self) -> String {
        self.buffer.to_string()
    }

    pub fn len_bytes(&self) -> usize {
        self.buffer.len_bytes()
    }

    pub fn len_chars(&self) -> usize {
        self.buffer.len_chars()
    }

    pub fn len_utf16(&self) -> usize {
        self.buffer.rope.len_utf16_cu()
    }

    pub fn line_count(&self) -> usize {
        self.buffer.rope.len_lines()
    }

    pub fn cursor_byte(&self) -> usize {
        self.cursor_byte
    }

    pub fn cursor_utf16(&self) -> usize {
        let char_idx = self.buffer.rope.byte_to_char(self.cursor_byte);
        self.buffer.rope.char_to_utf16_cu(char_idx)
    }

    pub fn selection_bytes(&self) -> Option<(usize, usize)> {
        self.selection_anchor_byte
            .map(|anchor| (anchor.min(self.cursor_byte), anchor.max(self.cursor_byte)))
    }

    pub fn set_cursor_byte(&mut self, byte_offset: usize) -> Result<(), BufferError> {
        self.buffer.byte_offset_to_char(byte_offset)?;
        self.cursor_byte = byte_offset;
        self.selection_anchor_byte = None;
        Ok(())
    }

    pub fn set_cursor_utf16(&mut self, utf16_offset: usize) -> Result<(), DocumentError> {
        let byte_offset = self.utf16_to_byte(utf16_offset)?;
        self.cursor_byte = byte_offset;
        self.selection_anchor_byte = None;
        Ok(())
    }

    pub fn set_selection_utf16(
        &mut self,
        anchor_utf16: usize,
        cursor_utf16: usize,
    ) -> Result<(), DocumentError> {
        let anchor_byte = self.utf16_to_byte(anchor_utf16)?;
        let cursor_byte = self.utf16_to_byte(cursor_utf16)?;
        self.selection_anchor_byte = if anchor_byte == cursor_byte {
            None
        } else {
            Some(anchor_byte)
        };
        self.cursor_byte = cursor_byte;
        Ok(())
    }

    pub fn set_text(&mut self, text: &str) -> Result<(), SyntaxError> {
        let buffer = TextBuffer::from_text(text);
        let tree = if self.language_name == "plaintext" {
            None
        } else {
            Some(
                parse_rope(&mut self.parser, &buffer.rope, None)
                    .ok_or(SyntaxError::ParseUnavailable)?,
            )
        };
        self.buffer = buffer;
        self.tree = tree;
        self.cursor_byte = 0;
        self.selection_anchor_byte = None;
        self.bump_revision();
        Ok(())
    }

    pub fn replace_bytes(
        &mut self,
        start_byte: usize,
        end_byte: usize,
        replacement: &str,
    ) -> Result<(), DocumentError> {
        if start_byte > end_byte {
            return Err(BufferError::InvalidRange {
                start: start_byte,
                end: end_byte,
            }
            .into());
        }
        let start_char = self.buffer.byte_offset_to_char(start_byte)?;
        let end_char = self.buffer.byte_offset_to_char(end_byte)?;
        if start_byte == end_byte && replacement.is_empty() {
            return Ok(());
        }

        let start_position = point_at_rope(&self.buffer.rope, start_byte);
        let old_end_position = point_at_rope(&self.buffer.rope, end_byte);
        let new_end_position = advance_point(start_position, replacement);

        let removed = if start_char != end_char {
            let s = self.buffer.rope.slice(start_char..end_char).to_string();
            self.buffer.rope.remove(start_char..end_char);
            s
        } else {
            String::new()
        };

        if !replacement.is_empty() {
            self.buffer.rope.insert(start_char, replacement);
        }

        let merged = if let Some(prev) = self.buffer.undo_stack.last_mut() {
            let is_single_insert = removed.is_empty()
                && replacement.chars().count() == 1
                && !replacement.starts_with('\n')
                && !replacement.starts_with('\r');
            let is_single_backspace = replacement.is_empty()
                && removed.chars().count() == 1
                && !removed.starts_with('\n')
                && !removed.starts_with('\r');

            if is_single_insert
                && prev.removed.is_empty()
                && !prev.inserted.is_empty()
                && !prev.inserted.contains('\n')
                && prev.byte_offset + prev.inserted.len() == start_byte
                && prev.inserted.len() < 128
            {
                let prev_ws = prev.inserted.ends_with(char::is_whitespace);
                let next_ws = replacement.starts_with(char::is_whitespace);
                if prev_ws == next_ws {
                    prev.inserted.push_str(replacement);
                    true
                } else {
                    false
                }
            } else if is_single_backspace
                && prev.inserted.is_empty()
                && !prev.removed.is_empty()
                && !prev.removed.contains('\n')
                && prev.byte_offset == end_byte
                && prev.removed.len() < 128
            {
                prev.byte_offset = start_byte;
                prev.removed.insert_str(0, &removed);
                true
            } else {
                false
            }
        } else {
            false
        };
        if !merged {
            self.buffer.undo_stack.push(Edit {
                byte_offset: start_byte,
                removed,
                inserted: replacement.to_owned(),
            });
        }
        self.buffer.redo_stack.clear();

        self.apply_tree_edit(
            start_byte,
            end_byte,
            start_byte + replacement.len(),
            start_position,
            old_end_position,
            new_end_position,
        )?;
        self.cursor_byte = start_byte + replacement.len();
        self.selection_anchor_byte = None;
        Ok(())
    }

    pub fn insert_or_replace_selection(&mut self, text: &str) -> Result<(), DocumentError> {
        if let Some((start, end)) = self.selection_bytes() {
            self.replace_bytes(start, end, text)
        } else {
            self.replace_bytes(self.cursor_byte, self.cursor_byte, text)
        }
    }

    pub fn max_line_chars(&self) -> usize {
        let rev = self.doc_revision;
        if let Some((cached_rev, val)) = *self.cached_max_line_chars.borrow() {
            if cached_rev == rev {
                return val;
            }
        }
        let val = self
            .buffer
            .rope
            .lines()
            .map(|line| {
                let mut len = line.len_chars();
                if len > 0 && line.char(len - 1) == '\n' {
                    len -= 1;
                    if len > 0 && line.char(len - 1) == '\r' {
                        len -= 1;
                    }
                }
                len
            })
            .max()
            .unwrap_or(0);
        *self.cached_max_line_chars.borrow_mut() = Some((rev, val));
        val
    }

    pub fn replace_utf16(
        &mut self,
        start_utf16: usize,
        end_utf16: usize,
        replacement: &str,
    ) -> Result<(), DocumentError> {
        if start_utf16 > end_utf16 {
            return Err(DocumentError::InvalidUtf16Offset {
                offset: start_utf16,
                len_utf16: self.len_utf16(),
            });
        }
        let start_byte = self.utf16_to_byte(start_utf16)?;
        let end_byte = self.utf16_to_byte(end_utf16)?;
        self.replace_bytes(start_byte, end_byte, replacement)
    }

    pub fn can_undo(&self) -> bool {
        !self.buffer.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.buffer.redo_stack.is_empty()
    }

    pub fn undo(&mut self) -> Result<bool, DocumentError> {
        let Some(edit) = self.buffer.undo_stack.last().cloned() else {
            return Ok(false);
        };
        let start_byte = edit.byte_offset;
        let old_end_byte = start_byte + edit.inserted.len();
        let new_end_byte = start_byte + edit.removed.len();
        let start_position = point_at_rope(&self.buffer.rope, start_byte);
        let old_end_position = point_at_rope(&self.buffer.rope, old_end_byte);
        let new_end_position = advance_point(start_position, &edit.removed);

        let Some(applied) = self.buffer.undo_edit() else {
            return Ok(false);
        };
        self.apply_tree_edit(
            start_byte,
            old_end_byte,
            new_end_byte,
            start_position,
            old_end_position,
            new_end_position,
        )?;
        self.cursor_byte = applied.byte_offset + applied.removed.len();
        self.selection_anchor_byte = None;
        Ok(true)
    }

    pub fn redo(&mut self) -> Result<bool, DocumentError> {
        let Some(edit) = self.buffer.redo_stack.last().cloned() else {
            return Ok(false);
        };
        let start_byte = edit.byte_offset;
        let old_end_byte = start_byte + edit.removed.len();
        let new_end_byte = start_byte + edit.inserted.len();
        let start_position = point_at_rope(&self.buffer.rope, start_byte);
        let old_end_position = point_at_rope(&self.buffer.rope, old_end_byte);
        let new_end_position = advance_point(start_position, &edit.inserted);

        let Some(applied) = self.buffer.redo_edit() else {
            return Ok(false);
        };
        self.apply_tree_edit(
            start_byte,
            old_end_byte,
            new_end_byte,
            start_position,
            old_end_position,
            new_end_position,
        )?;
        self.cursor_byte = applied.byte_offset + applied.inserted.len();
        self.selection_anchor_byte = None;
        Ok(true)
    }

    pub fn highlights(&self) -> Vec<HighlightSpan> {
        self.highlights_in_range(0, self.buffer.len_bytes())
    }

    pub fn highlights_in_range(&self, start_byte: usize, end_byte: usize) -> Vec<HighlightSpan> {
        let (Some(tree), Some(query)) = (self.tree.as_ref(), self.query.as_ref()) else {
            return Vec::new();
        };
        if start_byte >= end_byte {
            return Vec::new();
        }
        let mut cursor = QueryCursor::new();
        cursor.set_byte_range(start_byte..end_byte);
        let provider = RopeTextProvider {
            rope: &self.buffer.rope,
        };
        let mut spans = Vec::new();
        let mut matches = cursor.matches(query, tree.root_node(), provider);
        while let Some(m) = matches.next() {
            for capture in m.captures {
                let capture_name = &query.capture_names()[capture.index as usize];
                if let Some(kind) = map_capture_name(capture_name) {
                    let node = capture.node;
                    let s = node.start_byte().max(start_byte);
                    let e = node.end_byte().min(end_byte);
                    if s < e {
                        spans.push(HighlightSpan {
                            start_byte: s,
                            end_byte: e,
                            kind,
                        });
                    }
                }
            }
        }
        spans.sort_by_key(|span| (span.start_byte, span.end_byte));
        spans.dedup_by_key(|span| (span.start_byte, span.end_byte));
        spans
    }

    pub fn highlight_utf16_triplets(&self) -> Option<Vec<i32>> {
        let spans = self.highlights();
        let mut values = Vec::with_capacity(spans.len().checked_mul(3)?);
        for span in spans {
            let start_char = self.buffer.rope.try_byte_to_char(span.start_byte).ok()?;
            let end_char = self.buffer.rope.try_byte_to_char(span.end_byte).ok()?;
            let start_utf16 = i32::try_from(self.buffer.rope.char_to_utf16_cu(start_char)).ok()?;
            let end_utf16 = i32::try_from(self.buffer.rope.char_to_utf16_cu(end_char)).ok()?;
            values.extend_from_slice(&[start_utf16, end_utf16, span.kind as i32]);
        }
        Some(values)
    }

    pub fn slice_around_cursor_utf16(&self, max_before: usize, max_after: usize) -> (String, String) {
        let cursor_char = self.buffer.rope.byte_to_char(self.cursor_byte);
        let cursor_utf16 = self.buffer.rope.char_to_utf16_cu(cursor_char);
        let total_utf16 = self.len_utf16();

        let before_target = cursor_utf16.saturating_sub(max_before);
        let before_char = self.buffer.rope.utf16_cu_to_char(before_target);
        let after_target = cursor_utf16.saturating_add(max_after).min(total_utf16);
        let after_char = self.buffer.rope.utf16_cu_to_char(after_target);

        (
            self.buffer.rope.slice(before_char..cursor_char).to_string(),
            self.buffer.rope.slice(cursor_char..after_char).to_string(),
        )
    }

    pub fn selected_text(&self) -> String {
        let Some((start, end)) = self.selection_bytes() else {
            return String::new();
        };
        let start_char = self.buffer.rope.byte_to_char(start);
        let end_char = self.buffer.rope.byte_to_char(end);
        self.buffer.rope.slice(start_char..end_char).to_string()
    }

    pub fn delete_surrounding_utf16(
        &mut self,
        before_utf16: usize,
        after_utf16: usize,
    ) -> Result<bool, DocumentError> {
        if let Some((start_byte, end_byte)) = self.selection_bytes() {
            self.replace_bytes(start_byte, end_byte, "")?;
            return Ok(true);
        }
        let cursor_char = self.buffer.rope.byte_to_char(self.cursor_byte);
        let cursor_utf16 = self.buffer.rope.char_to_utf16_cu(cursor_char);
        let total_utf16 = self.len_utf16();
        let start_utf16 = cursor_utf16.saturating_sub(before_utf16);
        let end_utf16 = cursor_utf16.saturating_add(after_utf16).min(total_utf16);
        if start_utf16 == end_utf16 {
            return Ok(false);
        }
        let start_char = self.buffer.rope.utf16_cu_to_char(start_utf16);
        let end_char = self.buffer.rope.utf16_cu_to_char(end_utf16);
        let start_byte = self.buffer.rope.char_to_byte(start_char);
        let end_byte = self.buffer.rope.char_to_byte(end_char);
        self.replace_bytes(start_byte, end_byte, "")?;
        Ok(true)
    }

    pub fn move_cursor_horizontal(&mut self, delta_chars: isize, extend_selection: bool) {
        if extend_selection && self.selection_anchor_byte.is_none() {
            self.selection_anchor_byte = Some(self.cursor_byte);
        } else if !extend_selection {
            if let Some((start, end)) = self.selection_bytes() {
                self.cursor_byte = if delta_chars < 0 { start } else { end };
                self.selection_anchor_byte = None;
                return;
            }
            self.selection_anchor_byte = None;
        }
        let cur_char = self.buffer.rope.byte_to_char(self.cursor_byte);
        let max_char = self.buffer.len_chars() as isize;
        let next_char = (cur_char as isize + delta_chars).clamp(0, max_char) as usize;
        self.cursor_byte = self.buffer.rope.char_to_byte(next_char);
        if self.selection_anchor_byte == Some(self.cursor_byte) {
            self.selection_anchor_byte = None;
        }
    }

    pub fn move_cursor_vertical(&mut self, delta_lines: isize, extend_selection: bool) {
        if extend_selection && self.selection_anchor_byte.is_none() {
            self.selection_anchor_byte = Some(self.cursor_byte);
        } else if !extend_selection {
            self.selection_anchor_byte = None;
        }
        let cur_line = self.buffer.rope.byte_to_line(self.cursor_byte);
        let cur_line_start = self.buffer.rope.line_to_char(cur_line);
        let cur_char = self.buffer.rope.byte_to_char(self.cursor_byte);
        let col_chars = cur_char.saturating_sub(cur_line_start);

        let max_line = self.buffer.rope.len_lines().saturating_sub(1) as isize;
        let target_line = (cur_line as isize + delta_lines).clamp(0, max_line) as usize;
        let line_slice = self.buffer.rope.line(target_line);
        let mut content_chars = line_slice.len_chars();
        if content_chars > 0 && line_slice.char(content_chars - 1) == '\n' {
            content_chars -= 1;
            if content_chars > 0 && line_slice.char(content_chars - 1) == '\r' {
                content_chars -= 1;
            }
        }
        let target_char = self.buffer.rope.line_to_char(target_line) + col_chars.min(content_chars);
        self.cursor_byte = self.buffer.rope.char_to_byte(target_char);
        if self.selection_anchor_byte == Some(self.cursor_byte) {
            self.selection_anchor_byte = None;
        }
    }

    pub fn move_cursor_line_boundary(&mut self, to_end: bool, extend_selection: bool) {
        if extend_selection && self.selection_anchor_byte.is_none() {
            self.selection_anchor_byte = Some(self.cursor_byte);
        } else if !extend_selection {
            self.selection_anchor_byte = None;
        }
        let cur_line = self.buffer.rope.byte_to_line(self.cursor_byte);
        let line_start_char = self.buffer.rope.line_to_char(cur_line);
        let target_char = if to_end {
            let line_slice = self.buffer.rope.line(cur_line);
            let mut content_chars = line_slice.len_chars();
            if content_chars > 0 && line_slice.char(content_chars - 1) == '\n' {
                content_chars -= 1;
                if content_chars > 0 && line_slice.char(content_chars - 1) == '\r' {
                    content_chars -= 1;
                }
            }
            line_start_char + content_chars
        } else {
            line_start_char
        };
        self.cursor_byte = self.buffer.rope.char_to_byte(target_char);
        if self.selection_anchor_byte == Some(self.cursor_byte) {
            self.selection_anchor_byte = None;
        }
    }

    pub fn select_all(&mut self) {
        let len = self.len_bytes();
        if len == 0 {
            self.selection_anchor_byte = None;
            self.cursor_byte = 0;
        } else {
            self.selection_anchor_byte = Some(0);
            self.cursor_byte = len;
        }
    }

    pub fn select_word_at_line_byte_col(&mut self, line: usize, byte_col: usize) {
        let _ = self.move_cursor_to_line_byte_col(line, byte_col);
        let cur_char = self.buffer.rope.byte_to_char(self.cursor_byte);
        let total = self.buffer.len_chars();
        if total == 0 {
            return;
        }
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        let mut start = cur_char.min(total.saturating_sub(1));
        if !is_word(self.buffer.rope.char(start)) && start > 0 && is_word(self.buffer.rope.char(start - 1)) {
            start -= 1;
        }
        if !is_word(self.buffer.rope.char(start)) {
            let end = (start + 1).min(total);
            self.selection_anchor_byte = Some(self.buffer.rope.char_to_byte(start));
            self.cursor_byte = self.buffer.rope.char_to_byte(end);
            return;
        }
        while start > 0 && is_word(self.buffer.rope.char(start - 1)) {
            start -= 1;
        }
        let mut end = start;
        while end < total && is_word(self.buffer.rope.char(end)) {
            end += 1;
        }
        self.selection_anchor_byte = Some(self.buffer.rope.char_to_byte(start));
        self.cursor_byte = self.buffer.rope.char_to_byte(end);
    }

    pub fn extend_selection_to_line_byte_col(&mut self, line: usize, byte_col: usize) {
        if self.selection_anchor_byte.is_none() {
            self.selection_anchor_byte = Some(self.cursor_byte);
        }
        let anchor = self.selection_anchor_byte;
        let _ = self.move_cursor_to_line_byte_col(line, byte_col);
        self.selection_anchor_byte = anchor.filter(|&a| a != self.cursor_byte);
    }

    pub fn move_selection_endpoint_to_line_byte_col(
        &mut self,
        is_start: bool,
        line: usize,
        byte_col: usize,
    ) {
        let fixed_anchor = if let Some((s, e)) = self.selection_bytes() {
            if is_start { e } else { s }
        } else {
            self.cursor_byte
        };
        let _ = self.move_cursor_to_line_byte_col(line, byte_col);
        self.selection_anchor_byte = (fixed_anchor != self.cursor_byte).then_some(fixed_anchor);
    }

    pub fn theme_background_argb(&self) -> i32 {
        let bg = self.theme.background;
        (((bg.a as u32) << 24)
            | ((bg.r as u32) << 16)
            | ((bg.g as u32) << 8)
            | (bg.b as u32)) as i32
    }

    pub fn move_cursor_to_line_byte_col_extend(
        &mut self,
        line: usize,
        byte_col: usize,
        extend_selection: bool,
    ) -> Result<(), BufferError> {
        let saved_anchor = if extend_selection {
            Some(self.selection_anchor_byte.unwrap_or(self.cursor_byte))
        } else {
            None
        };
        self.move_cursor_to_line_byte_col(line, byte_col)?;
        self.selection_anchor_byte = saved_anchor.filter(|&a| a != self.cursor_byte);
        Ok(())
    }

    pub fn move_cursor_to_line_byte_col(
        &mut self,
        line: usize,
        byte_col: usize,
    ) -> Result<(), BufferError> {
        let line_count = self.buffer.rope.len_lines();
        let clamped_line = line.min(line_count.saturating_sub(1));
        let line_start_byte = self.buffer.rope.line_to_byte(clamped_line);
        let line_slice = self.buffer.rope.line(clamped_line);
        let mut content_chars = line_slice.len_chars();
        if content_chars > 0 && line_slice.char(content_chars - 1) == '\n' {
            content_chars -= 1;
            if content_chars > 0 && line_slice.char(content_chars - 1) == '\r' {
                content_chars -= 1;
            }
        }
        let max_bytes = line_slice.slice(..content_chars).len_bytes();
        let target_in_line = byte_col.min(max_bytes);
        let char_in_line = line_slice.byte_to_char(target_in_line);
        let snapped_byte_in_line = line_slice.char_to_byte(char_in_line);
        self.cursor_byte = line_start_byte + snapped_byte_in_line;
        self.selection_anchor_byte = None;
        Ok(())
    }

    pub fn build_render_frame(
        &self,
        scroll_x: f32,
        scroll_y: f32,
        viewport_height: f32,
        density: f32,
    ) -> RenderFrame {
        self.build_render_frame_with_range(scroll_x, scroll_y, viewport_height, density, None, None)
    }

    pub fn build_render_frame_with_range(
        &self,
        scroll_x: f32,
        scroll_y: f32,
        viewport_height: f32,
        density: f32,
        start_visual_row: Option<usize>,
        max_scroll_y_override: Option<f32>,
    ) -> RenderFrame {
        self.build_render_frame_window(
            scroll_x,
            scroll_y,
            viewport_height,
            density,
            start_visual_row.map(|s| (s, usize::MAX, 0.0)),
            max_scroll_y_override,
        )
    }

    pub fn build_render_frame_window(
        &self,
        scroll_x: f32,
        scroll_y: f32,
        viewport_height: f32,
        density: f32,
        window_override: Option<(usize, usize, f32)>,
        max_scroll_y_override: Option<f32>,
    ) -> RenderFrame {
        let scale = density.max(1.0);
        let font_size = 14.0 * scale;
        let line_height = font_size * 1.45;
        let visible_indices = self.visible_line_indices();
        let total_visual_lines = visible_indices.len().max(1);
        let max_scroll_y = max_scroll_y_override
            .unwrap_or_else(|| ((total_visual_lines as f32) * line_height - viewport_height).max(0.0));
        let clamped_scroll_y = scroll_y.clamp(0.0, max_scroll_y.max(0.0));

        let (first_visible_row, last_visible_row, content_y_offset) =
            if let Some((start_r, end_r, y_off)) = window_override {
                let s = start_r.min(total_visual_lines.saturating_sub(1));
                let e = end_r.min(total_visual_lines).max(s + 1);
                (s, e, Some(y_off))
            } else {
                let s = (clamped_scroll_y / line_height).floor().max(0.0) as usize;
                let s = s.min(total_visual_lines.saturating_sub(1));
                let visible_count = ((viewport_height / line_height).ceil().max(1.0) as usize) + 2;
                let e = (s + visible_count).min(total_visual_lines);
                (s, e, None)
            };

        let first_doc_line = visible_indices
            .get(first_visible_row)
            .copied()
            .unwrap_or(0);
        let last_doc_line = visible_indices
            .get(last_visible_row.saturating_sub(1))
            .copied()
            .unwrap_or(first_doc_line);

        let range_start_byte = self.buffer.rope.line_to_byte(first_doc_line);
        let doc_total_lines = self.buffer.rope.len_lines().max(1);
        let range_end_byte = if last_doc_line + 1 >= doc_total_lines {
            self.buffer.len_bytes()
        } else {
            self.buffer.rope.line_to_byte(last_doc_line + 1)
        };
        let all_spans = self.highlights_in_range(range_start_byte, range_end_byte);
        let mut lines = Vec::with_capacity(last_visible_row.saturating_sub(first_visible_row));

        for &line_idx in &visible_indices[first_visible_row..last_visible_row] {
            let line_start_byte = self.buffer.rope.line_to_byte(line_idx);
            let line_slice = self.buffer.rope.line(line_idx);
            let mut content_chars = line_slice.len_chars();
            if content_chars > 0 && line_slice.char(content_chars - 1) == '\n' {
                content_chars -= 1;
                if content_chars > 0 && line_slice.char(content_chars - 1) == '\r' {
                    content_chars -= 1;
                }
            }
            let content_slice = line_slice.slice(..content_chars);
            let line_end_byte = line_start_byte + content_slice.len_bytes();
            let text = content_slice.to_string();

            let mut line_spans = Vec::new();
            for span in &all_spans {
                if span.end_byte <= line_start_byte {
                    continue;
                }
                if span.start_byte >= line_end_byte {
                    break;
                }
                let rel_start = span.start_byte.saturating_sub(line_start_byte);
                let rel_end = (span.end_byte.min(line_end_byte)).saturating_sub(line_start_byte);
                if rel_start < rel_end {
                    line_spans.push(StyledSpan {
                        start_byte: rel_start,
                        end_byte: rel_end,
                        color: highlight_color(span.kind, &self.theme),
                    });
                }
            }

            lines.push(RenderLine {
                line_number: line_idx + 1,
                text,
                spans: line_spans,
            });
        }

        let cursor_line = self.buffer.rope.byte_to_line(self.cursor_byte);
        let cursor_line_start = self.buffer.rope.line_to_byte(cursor_line);
        let cursor_byte_in_line = self.cursor_byte.saturating_sub(cursor_line_start);

        let selection = self.selection_bytes().map(|(s, e)| {
            let sl = self.buffer.rope.byte_to_line(s);
            let sc = s.saturating_sub(self.buffer.rope.line_to_byte(sl));
            let el = self.buffer.rope.byte_to_line(e);
            let ec = e.saturating_sub(self.buffer.rope.line_to_byte(el));
            (sl, sc, el, ec)
        });

        let digits = doc_total_lines.to_string().len().max(2) as f32;
        let gutter_width = (digits + 2.5) * (font_size * 0.62);

        let fold_ranges = self.fold_ranges();
        let folds = fold_ranges
            .iter()
            .filter(|&&(s, _)| s >= first_doc_line && s <= last_doc_line)
            .map(|&(s, _)| FoldIndicator {
                line: s,
                is_folded: self.folded_lines.contains(&s),
            })
            .collect();

        let mut all_diagnostics = self.diagnostics.clone();
        all_diagnostics.extend(self.collect_syntax_error_diagnostics());
        if let Some((line, col)) = self.unmatched_bracket_position() {
            all_diagnostics.push(DiagnosticSpan {
                line,
                start_col_byte: col,
                end_col_byte: col + 1,
                is_error: true,
            });
        }
        let visible_diagnostics = all_diagnostics
            .into_iter()
            .filter(|d| d.line >= first_doc_line && d.line <= last_doc_line)
            .collect();

        let mut search_highlights = Vec::new();
        if let Some((ref pattern, use_regex)) = self.search_query {
            let matches = self.cached_matches(pattern, use_regex);
            for (ms, me) in matches {
                if me <= range_start_byte {
                    continue;
                }
                if ms >= range_end_byte {
                    break;
                }
                let start_line = self.buffer.rope.byte_to_line(ms);
                let end_line = self.buffer.rope.byte_to_line(me.saturating_sub(1).max(ms));
                for ln in start_line.max(first_doc_line)..=end_line.min(last_doc_line) {
                    let ls = self.buffer.rope.line_to_byte(ln);
                    let le = if ln + 1 < doc_total_lines {
                        self.buffer.rope.line_to_byte(ln + 1)
                    } else {
                        self.buffer.len_bytes()
                    };
                    let s = ms.max(ls).saturating_sub(ls);
                    let e = me.min(le).saturating_sub(ls);
                    if s < e {
                        search_highlights.push((ln, s, e));
                    }
                }
            }
        }

        RenderFrame {
            lines,
            total_lines: total_visual_lines,
            first_visible_line: first_visible_row,
            cursor_line: Some(cursor_line),
            cursor_byte_in_line,
            selection,
            scroll_x: scroll_x.max(0.0),
            scroll_y: clamped_scroll_y,
            line_height,
            font_size,
            gutter_width,
            indent_width: 2,
            show_indent_guides: true,
            soft_wrap: self.soft_wrap,
            diagnostics: visible_diagnostics,
            folds,
            matching_brackets: self.matching_bracket_positions(),
            search_highlights,
            content_y_offset,
            background: self.theme.background,
            gutter_background: self.theme.gutter_background,
            gutter_text: self.theme.gutter_text,
            default_text: self.theme.foreground,
            cursor_color: self.theme.cursor,
            selection_color: self.theme.selection,
            active_line_color: self.theme.active_line_bg,
        }
    }

    pub fn add_cursor_utf16(&mut self, utf16_offset: usize) -> Result<(), DocumentError> {
        let byte_offset = self.utf16_to_byte(utf16_offset)?;
        if byte_offset != self.cursor_byte && !self.extra_cursors_byte.contains(&byte_offset) {
            self.extra_cursors_byte.push(byte_offset);
        }
        Ok(())
    }

    pub fn clear_extra_cursors(&mut self) {
        self.extra_cursors_byte.clear();
    }

    pub fn cursor_count(&self) -> usize {
        1 + self.extra_cursors_byte.len()
    }

    pub fn insert_at_all_cursors(&mut self, text: &str) -> Result<(), DocumentError> {
        let mut offsets = Vec::with_capacity(self.cursor_count());
        offsets.push(self.cursor_byte);
        offsets.extend_from_slice(&self.extra_cursors_byte);
        offsets.sort_unstable();
        offsets.dedup();

        for &offset in offsets.iter().rev() {
            self.replace_bytes(offset, offset, text)?;
        }
        let delta = text.len();
        let mut updated = Vec::with_capacity(offsets.len());
        for (idx, offset) in offsets.into_iter().enumerate() {
            updated.push(offset + (idx + 1) * delta);
        }
        self.cursor_byte = *updated.last().unwrap_or(&0);
        self.extra_cursors_byte = updated[..updated.len().saturating_sub(1)].to_vec();
        Ok(())
    }

    pub fn find_all(
        &self,
        pattern: &str,
        use_regex: bool,
    ) -> Result<Vec<(usize, usize)>, DocumentError> {
        if pattern.is_empty() {
            return Ok(Vec::new());
        }
        let content = self.text();
        if use_regex {
            let re = Regex::new(pattern).map_err(|_| BufferError::InvalidRange { start: 0, end: 0 })?;
            Ok(re.find_iter(&content).map(|m| (m.start(), m.end())).collect())
        } else {
            Ok(content
                .match_indices(pattern)
                .map(|(start, slice)| (start, start + slice.len()))
                .collect())
        }
    }

    pub fn replace_all(
        &mut self,
        pattern: &str,
        replacement: &str,
        use_regex: bool,
    ) -> Result<usize, DocumentError> {
        let matches = self.find_all(pattern, use_regex)?;
        let count = matches.len();
        if count == 0 {
            return Ok(0);
        }
        let first_start = matches[0].0;
        let last_end = matches[count - 1].1;
        let content = self.text();
        let mut combined = String::with_capacity(
            (last_end - first_start).saturating_add(count * replacement.len()),
        );
        let mut cursor = first_start;
        for (start, end) in matches {
            combined.push_str(&content[cursor..start]);
            combined.push_str(replacement);
            cursor = end;
        }
        combined.push_str(&content[cursor..last_end]);
        self.replace_bytes(first_start, last_end, &combined)?;
        Ok(count)
    }

    pub fn find_next_and_select(
        &mut self,
        pattern: &str,
        use_regex: bool,
        forward: bool,
    ) -> Result<bool, DocumentError> {
        let matches = self.find_all(pattern, use_regex)?;
        if matches.is_empty() {
            return Ok(false);
        }
        let cursor = self.cursor_byte();
        let chosen = if forward {
            matches
                .iter()
                .copied()
                .find(|&(start, _)| start >= cursor)
                .or_else(|| matches.first().copied())
        } else {
            let anchor = self.selection_bytes().map(|(s, _)| s).unwrap_or(cursor);
            matches
                .iter()
                .copied()
                .rev()
                .find(|&(start, _)| start < anchor)
                .or_else(|| matches.last().copied())
        };
        let Some((start_byte, end_byte)) = chosen else {
            return Ok(false);
        };
        let content = self.text();
        let start_utf16 = content[..start_byte].encode_utf16().count();
        let end_utf16 = content[..end_byte].encode_utf16().count();
        self.set_selection_utf16(start_utf16, end_utf16)?;
        self.search_query = Some((pattern.to_owned(), use_regex));
        Ok(true)
    }

    pub fn cursor_line_col(&self) -> (usize, usize) {
        let line = self.buffer.rope.byte_to_line(self.cursor_byte);
        let col = self
            .cursor_byte
            .saturating_sub(self.buffer.rope.line_to_byte(line));
        (line, col)
    }

    pub fn go_to_line(&mut self, line_zero_based: usize) {
        let total = self.buffer.rope.len_lines().max(1);
        let target = line_zero_based.min(total - 1);
        let byte_pos = self.buffer.rope.line_to_byte(target);
        self.cursor_byte = byte_pos;
        self.selection_anchor_byte = None;
    }

    pub fn toggle_line_comment(&mut self, prefix: &str) -> Result<(), DocumentError> {
        if prefix.is_empty() {
            return Ok(());
        }
        let (sel_start, sel_end) = self
            .selection_bytes()
            .unwrap_or((self.cursor_byte, self.cursor_byte));
        let start_line = self.buffer.rope.byte_to_line(sel_start);
        let mut end_line = self.buffer.rope.byte_to_line(sel_end);
        if sel_end > sel_start
            && end_line > start_line
            && sel_end == self.buffer.rope.line_to_byte(end_line)
        {
            end_line -= 1;
        }
        let range_start = self.buffer.rope.line_to_byte(start_line);
        let range_end = if end_line + 1 < self.buffer.rope.len_lines() {
            self.buffer.rope.line_to_byte(end_line + 1)
        } else {
            self.buffer.rope.len_bytes()
        };

        let mut lines: Vec<String> = (start_line..=end_line)
            .map(|idx| self.buffer.rope.line(idx).to_string())
            .collect();
        let all_commented = lines
            .iter()
            .filter(|l| !l.trim().is_empty())
            .all(|l| l.trim_start().starts_with(prefix));

        let mut replacement = String::new();
        for line in lines.drain(..) {
            if line.trim().is_empty() {
                replacement.push_str(&line);
                continue;
            }
            let indent_len = line.len() - line.trim_start().len();
            let (indent, rest) = line.split_at(indent_len);
            if all_commented {
                let after = rest.strip_prefix(prefix).unwrap_or(rest);
                let after = after.strip_prefix(' ').unwrap_or(after);
                replacement.push_str(indent);
                replacement.push_str(after);
            } else {
                replacement.push_str(indent);
                replacement.push_str(prefix);
                if !prefix.ends_with(' ') {
                    replacement.push(' ');
                }
                replacement.push_str(rest);
            }
        }

        self.replace_bytes(range_start, range_end, &replacement)?;
        if sel_end > sel_start {
            self.selection_anchor_byte = Some(range_start);
            self.cursor_byte = range_start + replacement.len();
        } else {
            self.selection_anchor_byte = None;
            self.cursor_byte = range_start;
        }
        Ok(())
    }

    pub fn insert_paired_or_wrap(&mut self, open: &str, close: &str) -> Result<(), DocumentError> {
        if let Some((start, end)) = self.selection_bytes() {
            let selected = self.selected_text();
            let wrapped = format!("{open}{selected}{close}");
            self.replace_bytes(start, end, &wrapped)?;
            let new_pos = start + wrapped.len();
            self.cursor_byte = new_pos.min(self.buffer.rope.len_bytes());
            self.selection_anchor_byte = None;
        } else {
            let pos = self.cursor_byte;
            let combined = format!("{open}{close}");
            self.replace_bytes(pos, pos, &combined)?;
            self.cursor_byte = (pos + open.len()).min(self.buffer.rope.len_bytes());
            self.selection_anchor_byte = None;
        }
        Ok(())
    }

    pub fn collect_syntax_error_diagnostics(&self) -> Vec<DiagnosticSpan> {
        let rev = self.doc_revision;
        if let Some((cached_rev, ref v)) = *self.cached_syntax_diagnostics.borrow() {
            if cached_rev == rev {
                return v.clone();
            }
        }
        let mut out = Vec::new();
        if let Some(tree) = self.tree.as_ref() {
            fn walk(node: tree_sitter::Node<'_>, out: &mut Vec<DiagnosticSpan>) {
                if out.len() >= 100 {
                    return;
                }
                if node.is_error() || node.is_missing() {
                    let start = node.start_position();
                    let end = node.end_position();
                    let end_col = if end.row == start.row {
                        end.column.max(start.column + 1)
                    } else {
                        start.column + 1
                    };
                    out.push(DiagnosticSpan {
                        line: start.row,
                        start_col_byte: start.column,
                        end_col_byte: end_col,
                        is_error: true,
                    });
                    return;
                }
                for i in 0..node.child_count() {
                    if let Some(child) = node.child(i) {
                        walk(child, out);
                    }
                }
            }
            walk(tree.root_node(), &mut out);
        }
        *self.cached_syntax_diagnostics.borrow_mut() = Some((rev, out.clone()));
        out
    }

    pub fn extract_outline(&self) -> Vec<(usize, String, usize)> {
        let mut out = Vec::new();
        let Some(tree) = self.tree.as_ref() else {
            return out;
        };
        let src = self.text();
        fn walk(node: tree_sitter::Node<'_>, src: &str, out: &mut Vec<(usize, String, usize)>) {
            let level = match node.kind() {
                "part" => Some(0),
                "chapter" => Some(1),
                "section" => Some(2),
                "subsection" => Some(3),
                "subsubsection" => Some(4),
                _ => None,
            };
            if let Some(lvl) = level {
                if let Some(text_node) = node.child_by_field_name("text") {
                    if let Ok(raw) = text_node.utf8_text(src.as_bytes()) {
                        let cleaned = raw
                            .trim()
                            .trim_start_matches('{')
                            .trim_end_matches('}')
                            .trim()
                            .to_string();
                        if !cleaned.is_empty() {
                            out.push((lvl, cleaned, node.start_position().row));
                        }
                    }
                }
            }
            for i in 0..node.child_count() {
                if let Some(child) = node.child(i) {
                    walk(child, src, out);
                }
            }
        }
        walk(tree.root_node(), &src, &mut out);
        out
    }

    pub fn extract_labels(&self) -> Vec<String> {
        let mut out = Vec::new();
        let Some(tree) = self.tree.as_ref() else {
            return out;
        };
        let src = self.text();
        fn walk(node: tree_sitter::Node<'_>, src: &str, out: &mut Vec<String>) {
            if node.kind() == "label_definition" {
                if let Some(name_node) = node.child_by_field_name("name") {
                    if let Ok(raw) = name_node.utf8_text(src.as_bytes()) {
                        let cleaned = raw
                            .trim()
                            .trim_start_matches('{')
                            .trim_end_matches('}')
                            .trim()
                            .to_string();
                        if !cleaned.is_empty() && !out.contains(&cleaned) {
                            out.push(cleaned);
                        }
                    }
                }
            }
            for i in 0..node.child_count() {
                if let Some(child) = node.child(i) {
                    walk(child, src, out);
                }
            }
        }
        walk(tree.root_node(), &src, &mut out);
        out
    }

    pub fn find_matching_bracket(&self) -> Option<usize> {
        self.find_matching_bracket_pair().map(|(_, match_pos)| match_pos)
    }

    fn find_matching_bracket_pair(&self) -> Option<(usize, usize)> {
        let rope = &self.buffer.rope;
        let len = rope.len_bytes();
        if len == 0 {
            return None;
        }
        let is_bracket = |b: u8| matches!(b, b'(' | b')' | b'{' | b'}' | b'[' | b']');
        let mut pos = self.cursor_byte.min(len.saturating_sub(1));
        if !is_bracket(rope.byte(pos))
            && self.cursor_byte > 0
            && is_bracket(rope.byte(self.cursor_byte - 1))
        {
            pos = self.cursor_byte - 1;
        }
        let (open, close, forward) = match rope.byte(pos) {
            b'(' => (b'(', b')', true),
            b'{' => (b'{', b'}', true),
            b'[' => (b'[', b']', true),
            b')' => (b'(', b')', false),
            b'}' => (b'{', b'}', false),
            b']' => (b'[', b']', false),
            _ => return None,
        };
        let mut depth = 0isize;
        let max_scan = 64 * 1024;
        if forward {
            let end = (pos + max_scan).min(len);
            for idx in pos..end {
                let b = rope.byte(idx);
                if b == open {
                    depth += 1;
                } else if b == close {
                    depth -= 1;
                    if depth == 0 {
                        return Some((pos, idx));
                    }
                }
            }
        } else {
            let start = pos.saturating_sub(max_scan);
            for idx in (start..=pos).rev() {
                let b = rope.byte(idx);
                if b == close {
                    depth += 1;
                } else if b == open {
                    depth -= 1;
                    if depth == 0 {
                        return Some((pos, idx));
                    }
                }
            }
        }
        None
    }

    pub fn unmatched_bracket_position(&self) -> Option<(usize, usize)> {
        let rope = &self.buffer.rope;
        let len = rope.len_bytes();
        if len == 0 {
            return None;
        }
        let is_bracket = |b: u8| matches!(b, b'(' | b')' | b'{' | b'}' | b'[' | b']');
        let mut pos = self.cursor_byte.min(len.saturating_sub(1));
        if !is_bracket(rope.byte(pos))
            && self.cursor_byte > 0
            && is_bracket(rope.byte(self.cursor_byte - 1))
        {
            pos = self.cursor_byte - 1;
        }
        if !is_bracket(rope.byte(pos)) {
            return None;
        }
        if self.find_matching_bracket_pair().is_none() {
            let line = rope.byte_to_line(pos);
            let col = pos.saturating_sub(rope.line_to_byte(line));
            Some((line, col))
        } else {
            None
        }
    }

    fn find_matching_latex_env_positions(&self) -> Option<Vec<(usize, usize)>> {
        let tree = self.tree.as_ref()?;
        let mut node = tree
            .root_node()
            .descendant_for_byte_range(self.cursor_byte, self.cursor_byte)?;
        while let Some(parent) = node.parent() {
            if matches!(node.kind(), "begin" | "end") {
                if let (Some(b_node), Some(e_node)) = (
                    parent.child_by_field_name("begin"),
                    parent.child_by_field_name("end"),
                ) {
                    let b_pos = b_node.start_position();
                    let e_pos = e_node.start_position();
                    return Some(vec![(b_pos.row, b_pos.column), (e_pos.row, e_pos.column)]);
                }
            }
            node = parent;
        }
        None
    }

    pub fn matching_bracket_positions(&self) -> Vec<(usize, usize)> {
        if let Some((a, b)) = self.find_matching_bracket_pair() {
            let to_line_col = |byte_pos: usize| {
                let line = self.buffer.rope.byte_to_line(byte_pos);
                let col = byte_pos.saturating_sub(self.buffer.rope.line_to_byte(line));
                (line, col)
            };
            return vec![to_line_col(a), to_line_col(b)];
        }
        self.find_matching_latex_env_positions().unwrap_or_default()
    }

    pub fn auto_indent_for_newline(&self) -> String {
        let line_idx = self.buffer.rope.byte_to_line(self.cursor_byte);
        let line_slice = self.buffer.rope.line(line_idx);
        let line_str = line_slice.to_string();
        let base_indent: String = line_str
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        let line_start_byte = self.buffer.rope.line_to_byte(line_idx);
        let before_cursor = &line_str[..self.cursor_byte.saturating_sub(line_start_byte).min(line_str.len())];
        let trimmed = before_cursor.trim_end();
        let has_unclosed_latex_begin = trimmed.contains("\\begin{") && !trimmed.contains("\\end{");
        if trimmed.ends_with('{')
            || trimmed.ends_with('(')
            || trimmed.ends_with('[')
            || trimmed.ends_with(':')
            || has_unclosed_latex_begin
        {
            format!("{base_indent}  ")
        } else {
            base_indent
        }
    }

    pub fn fold_ranges(&self) -> Vec<(usize, usize)> {
        let rev = self.doc_revision;
        if let Some((cached_rev, ref v)) = *self.cached_fold_ranges.borrow() {
            if cached_rev == rev {
                return v.clone();
            }
        }
        let mut ranges = Vec::new();
        if self.language_name == "latex" {
            if let Some(tree) = self.tree.as_ref() {
                collect_latex_fold_ranges(tree.root_node(), &mut ranges);
            }
            collect_latex_comment_fold_ranges(&self.buffer.rope, &mut ranges);
        } else {
            if let Some(tree) = self.tree.as_ref() {
                collect_fold_ranges(tree.root_node(), &mut ranges);
            }
            if ranges.is_empty() {
                collect_fallback_fold_ranges(&self.buffer.rope, &mut ranges);
            }
        }
        let max_line = self.buffer.rope.len_lines().saturating_sub(1);
        for &(start, end) in &self.custom_fold_ranges {
            if end > start && end <= max_line {
                ranges.push((start, end));
            }
        }
        ranges.sort_unstable();
        ranges.dedup();
        *self.cached_fold_ranges.borrow_mut() = Some((rev, ranges.clone()));
        ranges
    }

    pub fn breadcrumbs_at_cursor(&self) -> Vec<String> {
        let Some(tree) = self.tree.as_ref() else {
            return Vec::new();
        };
        let mut node = tree
            .root_node()
            .descendant_for_byte_range(self.cursor_byte, self.cursor_byte);
        let mut crumbs = Vec::new();
        while let Some(current) = node {
            if current.is_named() && current.kind() != "document" {
                crumbs.push(current.kind().to_owned());
            }
            node = current.parent();
        }
        crumbs.reverse();
        crumbs
    }

    fn utf16_to_byte(&self, utf16_offset: usize) -> Result<usize, DocumentError> {
        let len_utf16 = self.len_utf16();
        let char_idx = self.buffer.rope.try_utf16_cu_to_char(utf16_offset).map_err(|_| {
            DocumentError::InvalidUtf16Offset {
                offset: utf16_offset,
                len_utf16,
            }
        })?;
        if self.buffer.rope.char_to_utf16_cu(char_idx) != utf16_offset {
            return Err(DocumentError::InvalidUtf16Offset {
                offset: utf16_offset,
                len_utf16,
            });
        }
        Ok(self.buffer.rope.char_to_byte(char_idx))
    }

    fn apply_tree_edit(
        &mut self,
        start_byte: usize,
        old_end_byte: usize,
        new_end_byte: usize,
        start_position: Point,
        old_end_position: Point,
        new_end_position: Point,
    ) -> Result<(), SyntaxError> {
        let Some(current_tree) = self.tree.as_ref() else {
            return Ok(());
        };
        let mut edited_tree = current_tree.clone();
        edited_tree.edit(&InputEdit {
            start_byte,
            old_end_byte,
            new_end_byte,
            start_position,
            old_end_position,
            new_end_position,
        });
        self.tree = Some(
            parse_rope(&mut self.parser, &self.buffer.rope, Some(&edited_tree))
                .ok_or(SyntaxError::ParseUnavailable)?,
        );
        self.bump_revision();
        Ok(())
    }
}

struct RopeTextProvider<'a> {
    rope: &'a Rope,
}

impl<'a> TextProvider<&'a [u8]> for RopeTextProvider<'a> {
    type I = RopeChunkIter<'a>;

    fn text(&mut self, node: tree_sitter::Node<'_>) -> Self::I {
        let start = node.start_byte();
        let end = node.end_byte();
        RopeChunkIter {
            rope: self.rope,
            pos: start,
            end,
        }
    }
}

struct RopeChunkIter<'a> {
    rope: &'a Rope,
    pos: usize,
    end: usize,
}

impl<'a> Iterator for RopeChunkIter<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<Self::Item> {
        if self.pos >= self.end || self.pos >= self.rope.len_bytes() {
            return None;
        }
        let (chunk, chunk_start, _, _) = self.rope.chunk_at_byte(self.pos);
        let rel_start = self.pos - chunk_start;
        let avail = chunk.len() - rel_start;
        let take = avail.min(self.end - self.pos);
        self.pos += take;
        Some(&chunk.as_bytes()[rel_start..rel_start + take])
    }
}

const JSON_HIGHLIGHTS_QUERY: &str = r#"
(pair key: (string) @property)
(string) @string
(number) @number
[(true) (false) (null)] @constant.builtin
(comment) @comment
"#;

fn configure_parser(
    parser: &mut Parser,
    registry: &LanguageRegistry,
    language_name: &str,
) -> Result<Option<Query>, SyntaxError> {
    if language_name == "plaintext" {
        return Ok(None);
    }
    let registered = registry
        .languages
        .get(language_name)
        .ok_or(SyntaxError::LanguageUnavailable)?;
    parser
        .set_language(&registered.language)
        .map_err(|_| SyntaxError::LanguageUnavailable)?;
    let query = Query::new(&registered.language, &registered.highlights_scm)
        .map_err(|_| SyntaxError::LanguageUnavailable)?;
    Ok(Some(query))
}

fn map_capture_name(name: &str) -> Option<HighlightKind> {
    if name.starts_with("comment") {
        Some(HighlightKind::Comment)
    } else if name.starts_with("string") {
        Some(HighlightKind::String)
    } else if name.starts_with("number") || name.starts_with("float") {
        Some(HighlightKind::Number)
    } else if name.starts_with("constant") {
        Some(HighlightKind::Constant)
    } else if name.starts_with("keyword") {
        Some(HighlightKind::Keyword)
    } else if name.starts_with("function") {
        Some(HighlightKind::Function)
    } else if name.starts_with("type") || name.starts_with("constructor") {
        Some(HighlightKind::Type)
    } else if name.starts_with("property") || name.starts_with("attribute") {
        Some(HighlightKind::Key)
    } else if name.starts_with("operator") {
        Some(HighlightKind::Operator)
    } else {
        None
    }
}

fn parse_rope(parser: &mut Parser, rope: &Rope, old_tree: Option<&Tree>) -> Option<Tree> {
    let total_bytes = rope.len_bytes();
    parser.parse_with_options(
        &mut |byte_offset, _| {
            if byte_offset >= total_bytes {
                &[]
            } else {
                let (chunk, chunk_byte_idx, _, _) = rope.chunk_at_byte(byte_offset);
                &chunk.as_bytes()[byte_offset - chunk_byte_idx..]
            }
        },
        old_tree,
        None,
    )
}

fn point_at_rope(rope: &Rope, byte_offset: usize) -> Point {
    let row = rope.byte_to_line(byte_offset);
    let line_start_byte = rope.line_to_byte(row);
    Point {
        row,
        column: byte_offset - line_start_byte,
    }
}

fn highlight_color(kind: HighlightKind, theme: &SuiteTheme) -> RgbaColor {
    match kind {
        HighlightKind::Key => theme.keyword,
        HighlightKind::String => theme.string,
        HighlightKind::Number => theme.number,
        HighlightKind::Constant => theme.constant,
        HighlightKind::Comment => theme.comment,
        HighlightKind::Keyword => theme.keyword,
        HighlightKind::Function => theme.function,
        HighlightKind::Type => theme.type_name,
        HighlightKind::Operator => theme.operator,
    }
}

fn collect_latex_fold_ranges(node: tree_sitter::Node<'_>, ranges: &mut Vec<(usize, usize)>) {
    let kind = node.kind();
    let is_foldable = kind.ends_with("_environment")
        || matches!(
            kind,
            "displayed_equation"
                | "block_comment"
                | "part"
                | "chapter"
                | "section"
                | "subsection"
                | "subsubsection"
        );
    if is_foldable {
        let start_row = node.start_position().row;
        let end_row = node.end_position().row;
        if end_row > start_row {
            ranges.push((start_row, end_row));
        }
    }
    for idx in 0..node.child_count() {
        if let Some(child) = node.child(idx) {
            collect_latex_fold_ranges(child, ranges);
        }
    }
}

fn collect_latex_comment_fold_ranges(rope: &Rope, ranges: &mut Vec<(usize, usize)>) {
    let total_lines = rope.len_lines();
    let mut start: Option<usize> = None;
    for line_idx in 0..total_lines {
        let is_comment = rope.line(line_idx).to_string().trim_start().starts_with('%');
        match (start, is_comment) {
            (None, true) => start = Some(line_idx),
            (Some(s), false) => {
                let end = line_idx.saturating_sub(1);
                if end > s {
                    ranges.push((s, end));
                }
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        let end = total_lines.saturating_sub(1);
        if end > s {
            ranges.push((s, end));
        }
    }
}

fn collect_fold_ranges(node: tree_sitter::Node<'_>, ranges: &mut Vec<(usize, usize)>) {
    let start_row = node.start_position().row;
    let end_row = node.end_position().row;
    if end_row > start_row && node.is_named() && node.parent().is_some() {
        ranges.push((start_row, end_row));
    }
    for idx in 0..node.child_count() {
        if let Some(child) = node.child(idx) {
            collect_fold_ranges(child, ranges);
        }
    }
}

fn collect_fallback_fold_ranges(rope: &Rope, ranges: &mut Vec<(usize, usize)>) {
    let total_lines = rope.len_lines();
    let mut brace_stack: Vec<usize> = Vec::new();
    let mut indent_stack: Vec<(usize, usize)> = Vec::new();

    for line_idx in 0..total_lines {
        let line_str = rope.line(line_idx).to_string();
        let trimmed = line_str.trim();
        for ch in line_str.chars() {
            if ch == '{' {
                brace_stack.push(line_idx);
            } else if ch == '}' {
                if let Some(start_line) = brace_stack.pop() {
                    if line_idx > start_line {
                        ranges.push((start_line, line_idx));
                    }
                }
            }
        }

        if trimmed.is_empty() {
            continue;
        }
        let indent = line_str
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .map(|c| if c == '\t' { 4 } else { 1 })
            .sum::<usize>();
        while let Some(&(prev_indent, start_line)) = indent_stack.last() {
            if indent <= prev_indent {
                indent_stack.pop();
                if line_idx > start_line + 1 {
                    ranges.push((start_line, line_idx - 1));
                }
            } else {
                break;
            }
        }
        indent_stack.push((indent, line_idx));
    }

    let last_non_empty = (0..total_lines)
        .rev()
        .find(|&idx| !rope.line(idx).to_string().trim().is_empty())
        .unwrap_or(0);
    while let Some((_, start_line)) = indent_stack.pop() {
        if last_non_empty > start_line {
            ranges.push((start_line, last_non_empty));
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SuiteCommandItem {
    pub id: &'static str,
    pub title: &'static str,
    pub shortcut: &'static str,
}

#[derive(Default)]
pub struct EditorManager {
    documents: HashMap<usize, EditorDocument>,
    active_id: Option<usize>,
    next_id: usize,
}

impl EditorManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn create_document(&mut self, text: &str, language: &str) -> Result<usize, SyntaxError> {
        let doc = EditorDocument::from_text_with_language(text, language)?;
        self.next_id += 1;
        let id = self.next_id;
        self.documents.insert(id, doc);
        self.active_id = Some(id);
        Ok(id)
    }

    pub fn switch_document(&mut self, id: usize) -> bool {
        if self.documents.contains_key(&id) {
            self.active_id = Some(id);
            true
        } else {
            false
        }
    }

    pub fn close_document(&mut self, id: usize) -> bool {
        let removed = self.documents.remove(&id).is_some();
        if self.active_id == Some(id) {
            self.active_id = self.documents.keys().copied().min();
        }
        removed
    }

    pub fn active_id(&self) -> Option<usize> {
        self.active_id
    }

    pub fn active_document(&self) -> Option<&EditorDocument> {
        self.active_id.and_then(|id| self.documents.get(&id))
    }

    pub fn active_document_mut(&mut self) -> Option<&mut EditorDocument> {
        self.active_id.and_then(|id| self.documents.get_mut(&id))
    }

    pub fn document_count(&self) -> usize {
        self.documents.len()
    }
}

const DEFAULT_COMMANDS: &[SuiteCommandItem] = &[
    SuiteCommandItem { id: "editor.undo", title: "Editor: Undo", shortcut: "Ctrl+Z" },
    SuiteCommandItem { id: "editor.redo", title: "Editor: Redo", shortcut: "Ctrl+Y" },
    SuiteCommandItem { id: "editor.find", title: "Editor: Find in Buffer", shortcut: "Ctrl+F" },
    SuiteCommandItem { id: "terminal.run_selection", title: "Terminal: Run Selected Text", shortcut: "Ctrl+Enter" },
    SuiteCommandItem { id: "theme.one_dark", title: "Theme: One Dark", shortcut: "" },
    SuiteCommandItem { id: "theme.nord", title: "Theme: Nord", shortcut: "" },
];

pub fn filter_command_palette(query: &str) -> Vec<&'static SuiteCommandItem> {
    let q = query.trim().to_lowercase();
    DEFAULT_COMMANDS
        .iter()
        .filter(|cmd| q.is_empty() || cmd.title.to_lowercase().contains(&q))
        .collect()
}

fn collect_highlights(node: tree_sitter::Node<'_>, spans: &mut Vec<HighlightSpan>) {
    let kind = match node.kind() {
        "string" => {
            let is_key = node
                .parent()
                .filter(|parent| parent.kind() == "pair")
                .and_then(|parent| parent.child_by_field_name("key"))
                .is_some_and(|key| key.start_byte() == node.start_byte());
            Some(if is_key {
                HighlightKind::Key
            } else {
                HighlightKind::String
            })
        }
        "number" => Some(HighlightKind::Number),
        "true" | "false" | "null" => Some(HighlightKind::Constant),
        "comment" => Some(HighlightKind::Comment),
        _ => None,
    };

    if let Some(kind) = kind {
        spans.push(HighlightSpan {
            start_byte: node.start_byte(),
            end_byte: node.end_byte(),
            kind,
        });
    }

    for index in 0..node.child_count() {
        if let Some(child) = node.child(index) {
            collect_highlights(child, spans);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        filter_command_palette, BufferError, DocumentError, EditorDocument, HighlightKind,
        LanguageRegistry, LanguageSpec, NativeHandle, RgbaColor, SuiteTheme, SyntaxError,
        SyntaxHighlighter, TextBuffer,
    };
    use std::path::PathBuf;

    #[test]
    fn native_handle_is_a_nullable_pointer() {
        let handle: NativeHandle = core::ptr::null_mut();

        assert!(handle.is_null());
    }

    #[test]
    fn inserts_and_deletes_at_valid_utf8_boundaries() {
        let mut buffer = TextBuffer::from_text("a🦀c");
        buffer.insert(5, "é").unwrap();

        assert_eq!(buffer.to_string(), "a🦀éc");
        assert_eq!(buffer.delete(1, 7).unwrap(), "🦀é");
        assert_eq!(buffer.to_string(), "ac");
    }

    #[test]
    fn rejects_invalid_byte_offsets_without_changing_text() {
        let mut buffer = TextBuffer::from_text("a🦀c");
        let error = buffer.insert(2, "x").unwrap_err();

        assert_eq!(
            error,
            BufferError::InvalidByteOffset {
                offset: 2,
                len_bytes: 6
            }
        );
        assert_eq!(buffer.to_string(), "a🦀c");
        assert_eq!(
            buffer.delete(0, 7).unwrap_err(),
            BufferError::InvalidByteOffset {
                offset: 7,
                len_bytes: 6
            }
        );
    }

    #[test]
    fn undo_and_redo_restore_edits_and_new_edits_clear_redo_history() {
        let mut buffer = TextBuffer::from_text("hello");
        buffer.insert(5, " world").unwrap();
        buffer.delete(0, 1).unwrap();
        assert_eq!(buffer.to_string(), "ello world");

        assert!(buffer.undo());
        assert_eq!(buffer.to_string(), "hello world");
        assert!(buffer.undo());
        assert_eq!(buffer.to_string(), "hello");
        assert!(buffer.redo());
        assert_eq!(buffer.to_string(), "hello world");

        buffer.insert(0, "!").unwrap();
        assert!(!buffer.redo());
        assert_eq!(buffer.to_string(), "!hello world");
    }

    #[test]
    fn maps_unicode_line_columns_to_utf8_byte_offsets() {
        let buffer = TextBuffer::from_text("a🦀é\r\n終");

        assert_eq!(buffer.line_column_to_byte_offset(0, 0), Ok(0));
        assert_eq!(buffer.line_column_to_byte_offset(0, 2), Ok(5));
        assert_eq!(buffer.line_column_to_byte_offset(1, 1), Ok(12));
        assert_eq!(
            buffer.line_column_to_byte_offset(0, 4),
            Err(BufferError::InvalidColumn {
                line: 0,
                column: 4,
                max_column: 3
            })
        );
        assert!(matches!(
            buffer.line_column_to_byte_offset(2, 0),
            Err(BufferError::InvalidLine { line: 2, .. })
        ));
    }

    #[test]
    fn rejects_reversed_ranges_and_handles_empty_edits() {
        let mut buffer = TextBuffer::from_text("text");

        assert_eq!(
            buffer.delete(3, 1),
            Err(BufferError::InvalidRange { start: 3, end: 1 })
        );
        assert_eq!(buffer.delete(1, 1), Ok(String::new()));
        assert!(buffer.insert(0, "").is_ok());
        assert!(!buffer.undo());
        assert_eq!(buffer.to_string(), "text");
    }

    #[test]
    fn highlights_json_keys_strings_numbers_and_constants() {
        let mut highlighter = SyntaxHighlighter::new().unwrap();
        highlighter
            .set_source(r#"{"name":"🦀","count":42,"ready":true}"#)
            .unwrap();

        let spans = highlighter.highlights();
        assert_eq!(
            spans.iter().map(|span| span.kind).collect::<Vec<_>>(),
            [
                HighlightKind::Key,
                HighlightKind::String,
                HighlightKind::Key,
                HighlightKind::Number,
                HighlightKind::Key,
                HighlightKind::Constant,
            ]
        );
        assert_eq!(
            &highlighter.source()[spans[1].start_byte..spans[1].end_byte],
            r#""🦀""#
        );
    }

    #[test]
    fn incremental_edits_match_a_fresh_parse_and_reject_invalid_utf8_offsets() {
        let mut highlighter = SyntaxHighlighter::new().unwrap();
        highlighter
            .set_source("{\n  \"name\": \"crab\",\n  \"value\": 1\n}")
            .unwrap();
        let source = highlighter.source().to_owned();
        let start = source.find("crab").unwrap();
        highlighter.replace(start, start + 4, "🦀\n").unwrap();

        let mut fresh = SyntaxHighlighter::new().unwrap();
        fresh.set_source(highlighter.source()).unwrap();
        assert_eq!(
            highlighter.tree.root_node().to_sexp(),
            fresh.tree.root_node().to_sexp()
        );
        assert_eq!(
            highlighter.replace(start + 1, start + 2, "x"),
            Err(SyntaxError::InvalidByteOffset {
                offset: start + 1,
                len_bytes: highlighter.source().len()
            })
        );
        assert!(highlighter.source().contains("🦀\n"));
    }

    #[test]
    fn editor_document_unifies_rope_undo_redo_and_incremental_highlights() {
        let mut doc = EditorDocument::from_text(r#"{"a":"🦀","n":1}"#).unwrap();
        doc.registry.register_test_language(
            "json",
            tree_sitter_json::LANGUAGE.into(),
            super::JSON_HIGHLIGHTS_QUERY,
        );
        doc.set_language("json").unwrap();
        assert_eq!(doc.len_utf16(), 16);

        // Replace `1` (at UTF-16 offset 14..15) with `42`
        doc.replace_utf16(14, 15, "42").unwrap();
        assert_eq!(doc.text(), r#"{"a":"🦀","n":42}"#);
        assert_eq!(doc.cursor_utf16(), 16);

        let spans = doc.highlights();
        assert_eq!(
            spans.iter().map(|s| s.kind).collect::<Vec<_>>(),
            [
                HighlightKind::Key,
                HighlightKind::String,
                HighlightKind::Key,
                HighlightKind::Number,
            ]
        );
        assert_eq!(
            doc.highlight_utf16_triplets().unwrap(),
            vec![1, 4, 1, 5, 9, 2, 10, 13, 1, 14, 16, 3]
        );

        assert!(doc.undo().unwrap());
        assert_eq!(doc.text(), r#"{"a":"🦀","n":1}"#);
        assert_eq!(doc.cursor_utf16(), 15);

        assert!(doc.redo().unwrap());
        assert_eq!(doc.text(), r#"{"a":"🦀","n":42}"#);
        assert_eq!(doc.cursor_utf16(), 16);
    }

    #[test]
    fn editor_document_rejects_mid_surrogate_utf16_offsets() {
        let mut doc = EditorDocument::from_text(r#"{"e":"🦀"}"#).unwrap();
        // Crab emoji starts at UTF-16 index 6 and takes 2 UTF-16 code units (6..8).
        let err = doc.replace_utf16(7, 7, "x").unwrap_err();
        assert_eq!(
            err,
            DocumentError::InvalidUtf16Offset {
                offset: 7,
                len_utf16: 10
            }
        );
        assert_eq!(doc.text(), r#"{"e":"🦀"}"#);
    }

    #[test]
    fn editor_document_slices_around_cursor_without_cloning_whole_buffer() {
        let mut doc = EditorDocument::from_text("hello 🦀 world").unwrap();
        doc.set_cursor_utf16(8).unwrap();
        let (before, after) = doc.slice_around_cursor_utf16(4, 3);
        assert_eq!(before, "o 🦀");
        assert_eq!(after, " wo");
    }

    #[test]
    fn editor_document_builds_viewport_render_frame_and_deletes_surrounding() {
        let mut doc = EditorDocument::from_text("{\n  \"a\": 1,\n  \"b\": 2\n}").unwrap();
        doc.registry.register_test_language(
            "json",
            tree_sitter_json::LANGUAGE.into(),
            super::JSON_HIGHLIGHTS_QUERY,
        );
        doc.set_language("json").unwrap();
        let frame = doc.build_render_frame(0.0, 0.0, 200.0, 2.0);
        assert_eq!(frame.total_lines, 4);
        assert_eq!(frame.first_visible_line, 0);
        assert!(!frame.lines.is_empty());
        assert_eq!(frame.lines[1].text, "  \"a\": 1,");
        assert!(!frame.lines[1].spans.is_empty());

        doc.set_cursor_utf16(6).unwrap();
        assert!(doc.delete_surrounding_utf16(1, 0).unwrap());
        assert_eq!(doc.text(), "{\n  \"\": 1,\n  \"b\": 2\n}");
    }

    #[test]
    fn editor_document_supports_plaintext_and_rejects_missing_dynamic_pack() {
        let mut doc = EditorDocument::from_text(r#"{"ok": true}"#).unwrap();
        assert_eq!(doc.language_name(), "plaintext");
        assert!(doc.highlights().is_empty());

        doc.registry.register_test_language(
            "json",
            tree_sitter_json::LANGUAGE.into(),
            super::JSON_HIGHLIGHTS_QUERY,
        );
        doc.set_language("json").unwrap();
        assert!(!doc.highlights().is_empty());

        doc.set_language("plaintext").unwrap();
        assert!(doc.highlights().is_empty());

        let err = doc
            .load_dynamic_language(LanguageSpec {
                name: "rust".to_owned(),
                so_path: PathBuf::from("/nonexistent/libtree_sitter_rust.so"),
                symbol_name: "tree_sitter_rust".to_owned(),
                highlights_scm: String::new(),
            })
            .unwrap_err();
        assert_eq!(err, SyntaxError::LanguageUnavailable);

        let registry = LanguageRegistry::new();
        assert!(!registry.contains("json"));
        assert!(registry.contains("plaintext"));
        assert!(!registry.contains("latex"));
    }

    #[test]
    fn editor_document_supports_multicursor_find_replace_brackets_and_folds() {
        let mut doc = EditorDocument::from_text("{\n  \"a\": 1,\n  \"b\": 1\n}").unwrap();
        doc.registry.register_test_language(
            "json",
            tree_sitter_json::LANGUAGE.into(),
            super::JSON_HIGHLIGHTS_QUERY,
        );
        doc.set_language("json").unwrap();
        doc.set_theme(SuiteTheme::nord());
        assert_eq!(doc.theme(), SuiteTheme::nord());

        assert_eq!(doc.find_matching_bracket(), Some(doc.len_bytes() - 1));
        assert!(!doc.fold_ranges().is_empty());

        doc.set_cursor_utf16(1).unwrap();
        assert_eq!(doc.auto_indent_for_newline(), "  ");
        assert!(!doc.breadcrumbs_at_cursor().is_empty());

        assert_eq!(doc.find_all("1", false).unwrap().len(), 2);
        assert_eq!(doc.replace_all(r"\b1\b", "9", true).unwrap(), 2);
        assert_eq!(doc.text(), "{\n  \"a\": 9,\n  \"b\": 9\n}");

        doc.set_cursor_utf16(0).unwrap();
        doc.add_cursor_utf16(2).unwrap();
        assert_eq!(doc.cursor_count(), 2);
        doc.insert_at_all_cursors("!").unwrap();
        assert!(doc.text().starts_with("!{\n! "));
        assert_eq!(filter_command_palette("theme").len(), 2);
    }

    #[test]
    fn editor_document_moves_cursor_with_arrows_and_selects_text() {
        let mut doc = EditorDocument::from_text("hello\nworld").unwrap();
        doc.move_cursor_horizontal(2, true);
        assert_eq!(doc.selected_text(), "he");

        doc.move_cursor_vertical(1, true);
        assert_eq!(doc.selected_text(), "hello\nwo");

        doc.move_cursor_horizontal(1, false);
        assert!(doc.selection_bytes().is_none());

        doc.select_all();
        assert_eq!(doc.selected_text(), "hello\nworld");

        doc.select_word_at_line_byte_col(1, 2);
        assert_eq!(doc.selected_text(), "world");

        doc.insert_or_replace_selection("rust").unwrap();
        assert_eq!(doc.text(), "hello\nrust");
        assert_eq!(doc.max_line_chars(), 5);

        let custom = SuiteTheme::from_json_str("{\n  \"background\": \"#112233\"\n}").unwrap();
        assert_eq!(custom.background, RgbaColor::new(0x11, 0x22, 0x33, 255));

        let mut mgr = super::EditorManager::new();
        let tab1 = mgr.create_document("hello", "plaintext").unwrap();
        let tab2 = mgr.create_document("world", "plaintext").unwrap();
        assert_eq!(mgr.document_count(), 2);
        assert_eq!(mgr.active_id(), Some(tab2));
        assert!(mgr.switch_document(tab1));
        assert_eq!(mgr.active_document().unwrap().text(), "hello");
    }

    #[test]
    fn code_folding_hides_lines_and_supports_fallback_and_brackets() {
        let mut doc = EditorDocument::from_text("fn main() {\n  let x = 1;\n  let y = 2;\n}\nlet after = 3;").unwrap();
        assert!(doc.toggle_fold(0));
        assert_eq!(doc.visible_line_indices(), vec![0, 4]);
        assert_eq!(doc.visual_row_to_doc_line(1), 4);
        assert_eq!(doc.doc_line_to_visual_row(4), 1);

        let frame = doc.build_render_frame(0.0, 0.0, 500.0, 1.0);
        assert_eq!(frame.total_lines, 2);
        assert_eq!(frame.lines.len(), 2);
        assert_eq!(frame.lines[1].line_number, 5);

        doc.add_custom_fold_range(1, 2);
        assert!(doc.fold_ranges().contains(&(1, 2)));
        doc.clear_custom_folds();

        let mut bracket_doc = EditorDocument::from_text("a(b[c])").unwrap();
        bracket_doc.move_cursor_to_line_byte_col(0, 1).unwrap();
        assert_eq!(bracket_doc.matching_bracket_positions(), vec![(0, 1), (0, 6)]);

        bracket_doc.select_word_at_line_byte_col(0, 2);
        bracket_doc.move_selection_endpoint_to_line_byte_col(true, 0, 0);
        assert_eq!(bracket_doc.selected_text(), "a(b");
    }

    #[test]
    fn toggle_comment_paired_wrap_goto_line_and_latex_indent() {
        let mut doc = EditorDocument::from_text("\\begin{itemize}\n\\item One\n\\end{itemize}").unwrap();
        doc.move_cursor_to_line_byte_col(0, 15).unwrap();
        assert_eq!(doc.auto_indent_for_newline(), "  ");

        doc.go_to_line(1);
        assert_eq!(doc.cursor_line_col(), (1, 0));

        doc.toggle_line_comment("%").unwrap();
        assert_eq!(doc.text(), "\\begin{itemize}\n% \\item One\n\\end{itemize}");
        doc.toggle_line_comment("%").unwrap();
        assert_eq!(doc.text(), "\\begin{itemize}\n\\item One\n\\end{itemize}");

        let mut wrap_doc = EditorDocument::from_text("alpha").unwrap();
        wrap_doc.set_selection_utf16(0, 5).unwrap();
        wrap_doc.insert_paired_or_wrap("{", "}").unwrap();
        assert_eq!(wrap_doc.text(), "{alpha}");
        assert_eq!(wrap_doc.unmatched_bracket_position(), None);

        let mut broken = EditorDocument::from_text("{alpha").unwrap();
        broken.move_cursor_to_line_byte_col(0, 0).unwrap();
        assert_eq!(broken.unmatched_bracket_position(), Some((0, 0)));
    }
}
