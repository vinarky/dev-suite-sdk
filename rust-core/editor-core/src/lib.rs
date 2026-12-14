pub use shared_abi::NativeHandle;

use ropey::Rope;
use std::fmt;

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

#[cfg(test)]
mod tests {
    use super::{BufferError, NativeHandle, TextBuffer};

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
}
