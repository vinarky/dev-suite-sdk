pub use shared_abi::NativeHandle;

use ropey::Rope;
use std::fmt;
use tree_sitter::{InputEdit, Parser, Point, Tree};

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
        let Some(edit) = self.undo_stack.pop() else {
            return false;
        };

        self.apply_edit(&edit, false);
        self.redo_stack.push(edit);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(edit) = self.redo_stack.pop() else {
            return false;
        };

        self.apply_edit(&edit, true);
        self.undo_stack.push(edit);
        true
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum HighlightKind {
    Key = 1,
    String = 2,
    Number = 3,
    Constant = 4,
    Comment = 5,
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
    pub fn new() -> Result<Self, SyntaxError> {
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_json::LANGUAGE.into())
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
        BufferError, HighlightKind, NativeHandle, SyntaxError, SyntaxHighlighter, TextBuffer,
    };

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
}
