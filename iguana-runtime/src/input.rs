use std::hash::{Hash, Hasher};
use std::sync::OnceLock;
use std::{fs, io, path::Path};

/// A half-open range `[left_extent, right_extent)` of input indexes.
/// `left_extent` is inclusive, `right_extent` exclusive, so `right_extent - left_extent`
/// is the width and a span covering the whole input is `[0, Input::len())`.
#[derive(Debug, Clone, PartialEq, Eq, Copy, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Span {
    pub left_extent: u32,
    pub right_extent: u32,
}

impl Span {
    pub fn new(left_extent: u32, right_extent: u32) -> Self {
        Self {
            left_extent,
            right_extent,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.left_extent == self.right_extent
    }
}

impl Hash for Span {
    fn hash<H: Hasher>(&self, state: &mut H) {
        let combined = (self.left_extent as u64) << 32 | (self.right_extent as u64);
        state.write_u64(combined);
    }
}

/// Represents the input text to be parsed.
/// The maximum input size is bounded by u32 (~4GB).
#[derive(Debug)]
pub struct Input {
    source: Vec<char>,
    // The size of the source text in bytes.
    byte_len: u32,
    // line_starts[i] = start_offset at line i.
    // This table is not needed during parsing and is built on first use.
    // It is used by error reporting, the compiler's span table for attaching
    // comments and formatting, and the LSP server for line and column
    // information.
    line_starts: OnceLock<Vec<u32>>,
}

impl From<String> for Input {
    fn from(value: String) -> Self {
        Self::from(value.as_str())
    }
}

impl From<&str> for Input {
    fn from(value: &str) -> Self {
        assert!(
            value.len() <= u32::MAX as usize,
            "Input exceeds maximum size of {} bytes",
            u32::MAX
        );
        Input {
            source: value.chars().collect(),
            byte_len: value.len() as u32,
            line_starts: OnceLock::new(),
        }
    }
}

impl TryFrom<&Path> for Input {
    type Error = io::Error;

    fn try_from(path: &Path) -> Result<Self, Self::Error> {
        let input = read_to_string(path)?;
        Ok(Self::from(input))
    }
}

/// Reads the file at `path` into a string, without a leading byte order mark.
/// The file is read with `fs::read_to_string`, which returns an error if the
/// file is not valid UTF-8.
///
/// A UTF-8 file can start with the byte order mark U+FEFF. The mark is
/// uncommon in UTF-8 and has no meaning there, because UTF-8 has only one
/// byte order.
pub fn read_to_string(path: impl AsRef<Path>) -> io::Result<String> {
    let mut text = fs::read_to_string(path)?;
    if text.starts_with('\u{FEFF}') {
        text.drain(..'\u{FEFF}'.len_utf8());
    }
    Ok(text)
}

impl Input {
    /// Returns the number of characters in the input. A character is a
    /// Unicode code point and may take more than one byte in the source
    /// text. In the parser, an input index refers to a character position
    /// rather than a byte offset.
    pub fn len(&self) -> u32 {
        self.source.len() as u32
    }
    /// Returns the size of the source text in bytes. The input is built from
    /// a Rust string, which is encoded in UTF-8, and this method returns the
    /// length of that string.
    pub fn byte_len(&self) -> u32 {
        self.byte_len
    }
    pub fn is_empty(&self) -> bool {
        self.source.is_empty()
    }
    pub fn char_at(&self, index: u32) -> Option<char> {
        if index < self.len() {
            Some(self.source[index as usize])
        } else {
            None
        }
    }
    /// Returns the end of `literal`, a string of ASCII characters, if the
    /// input has it at `index`, or `None`.
    #[inline(always)]
    pub fn match_literal(&self, index: u32, literal: &[u8]) -> Option<u32> {
        self.match_literal_with_case(index, literal, false)
    }
    /// Returns the end of `literal`, a string of ASCII characters, if the
    /// input has it at `index` with ASCII letters in either case, or `None`.
    #[inline(always)]
    pub fn match_literal_ignore_ascii_case(&self, index: u32, literal: &[u8]) -> Option<u32> {
        self.match_literal_with_case(index, literal, true)
    }
    #[inline(always)]
    fn match_literal_with_case(
        &self,
        index: u32,
        literal: &[u8],
        ignore_ascii_case: bool,
    ) -> Option<u32> {
        let mut position = index;
        for &byte in literal {
            let c = self.char_at(position)?;
            let matches = if ignore_ascii_case {
                c.eq_ignore_ascii_case(&(byte as char))
            } else {
                c == byte as char
            };
            if !matches {
                return None;
            }
            position += 1;
        }
        Some(position)
    }
    /// Returns the text covered by `span`.
    ///
    /// # Panics
    /// Panics if the span extends past the end of the input.
    pub fn text(&self, span: Span) -> String {
        self.chars(span).iter().collect()
    }
    /// Returns the characters covered by `span`.
    ///
    /// # Panics
    /// Panics if the span extends past the end of the input.
    pub fn chars(&self, span: Span) -> &[char] {
        &self.source[span.left_extent as usize..span.right_extent as usize]
    }
    /// Start offset of each line.
    /// Builds the table on the first call.
    fn line_starts(&self) -> &[u32] {
        self.line_starts
            .get_or_init(|| Self::calc_line_starts(&self.source))
    }

    /// End offset (exclusive) of `line`: where the next line starts,
    /// or the end of the input for the last line.
    fn line_end_offset(&self, line: usize) -> u32 {
        self.line_starts()
            .get(line + 1)
            .copied()
            .unwrap_or(self.len())
    }

    /// Returns the offset (index from the beginning of input) for the given
    /// line/column, or `None` when the input does not have that position.
    pub fn offset(&self, line: u32, column: u32) -> Option<u32> {
        let offset = self.line_starts().get(line as usize)?.checked_add(column)?;
        (offset < self.line_end_offset(line as usize)).then_some(offset)
    }

    /// Returns the line and column corresponding to the given input index.
    /// The index must be less than or equal to the number of characters in
    /// the input. If it's equal to the number of characters, it represents EOF.
    pub fn line_column(&self, input_index: u32) -> (u32, u32) {
        let line_starts = self.line_starts();
        // Empty input has no lines, return origin.
        if line_starts.is_empty() {
            return (0, 0);
        }
        assert!(
            input_index <= self.len(),
            "input_index {} out of bounds (input length {})",
            input_index,
            self.len()
        );
        // The line whose start and end offsets contain the index.
        let line = line_starts.partition_point(|&start| start <= input_index) - 1;
        (line as u32, input_index - line_starts[line])
    }
    /// End offset (exclusive) of the line containing `input_index`, excluding a
    /// trailing newline. Clamps an error highlight to a single line.
    pub fn line_end(&self, input_index: u32) -> u32 {
        if self.is_empty() {
            return input_index;
        }
        let (line, _) = self.line_column(input_index);
        let end_offset = self.line_end_offset(line as usize);
        // A line that ends with \n has its end offset past the newline.
        if self.char_at(end_offset - 1) == Some('\n') {
            end_offset - 1
        } else {
            end_offset
        }
    }
    /// Returns the source line containing `input_index` followed by a caret line
    /// spanning `len` characters from the column, joined by a newline with no
    /// trailing newline, to let a caller embed it in a larger message. Empty
    /// input has no line to show and returns an empty string.
    pub fn line_and_caret(&self, input_index: u32, len: u32) -> String {
        if self.is_empty() {
            return String::new();
        }
        let (line, column) = self.line_column(input_index);
        let start_offset = self.line_starts()[line as usize];
        let line_str = self.text(Span::new(start_offset, self.line_end(input_index)));
        format!(
            "{}\n{}{}",
            line_str,
            " ".repeat(column as usize),
            "^".repeat(len as usize)
        )
    }

    /// Returns a vector `v`, where `v[i]` is the start offset (inclusive) of line
    /// `i`. A line ends where the next one starts, and the last line ends at
    /// the end of the input, so the end offsets are not stored. Empty input
    /// has no lines.
    fn calc_line_starts(chars: &[char]) -> Vec<u32> {
        if chars.is_empty() {
            return Vec::new();
        }
        let mut line_starts = vec![0];
        for (i, c) in chars.iter().enumerate() {
            // A newline at the end closes the last line rather than opening
            // an empty one after it.
            if *c == '\n' && i + 1 < chars.len() {
                line_starts.push(i as u32 + 1);
            }
        }
        line_starts
    }
}

#[cfg(test)]
mod tests {
    use crate::input::{Input, read_to_string};
    use std::fs;

    #[test]
    fn test_read_to_string_strips_leading_byte_order_mark() {
        let file = std::env::temp_dir().join(format!(
            "iguana-runtime-read-to-string-{}.txt",
            std::process::id()
        ));
        fs::write(&file, "\u{FEFF}a\u{FEFF}b").unwrap();
        assert_eq!(read_to_string(&file).unwrap(), "a\u{FEFF}b");
        fs::write(&file, "ab").unwrap();
        assert_eq!(read_to_string(&file).unwrap(), "ab");
        fs::remove_file(&file).unwrap();
    }

    #[test]
    fn test_offset_is_none_outside_the_input() {
        let input = Input::from("ab\nc\n");
        assert_eq!(input.offset(0, 1), Some(1));
        assert_eq!(input.offset(0, 2), Some(2));
        assert_eq!(input.offset(1, 0), Some(3));
        assert_eq!(input.offset(0, 3), None);
        assert_eq!(input.offset(1, 2), None);
        assert_eq!(input.offset(2, 0), None);
        assert_eq!(input.offset(0, u32::MAX), None);
        assert_eq!(Input::from("").offset(0, 0), None);
    }

    #[test]
    fn test_match_literal() {
        let input = Input::from("while While");
        assert_eq!(input.match_literal(0, b"while"), Some(5));
        assert_eq!(input.match_literal(0, b"whale"), None);
        assert_eq!(input.match_literal(6, b"while"), None);
        assert_eq!(input.match_literal_ignore_ascii_case(6, b"while"), Some(11));
        assert_eq!(input.match_literal(8, b"ileX"), None);
        assert_eq!(input.match_literal(3, b""), Some(3));
    }

    #[test]
    fn test_byte_len_counts_utf8_bytes() {
        let ascii = Input::from("abc\n");
        assert_eq!(ascii.len(), 4);
        assert_eq!(ascii.byte_len(), 4);

        // 'é' takes two bytes and '→' takes three.
        let input = Input::from("é→a");
        assert_eq!(input.len(), 3);
        assert_eq!(input.byte_len(), 6);

        let empty = Input::from("");
        assert_eq!(empty.len(), 0);
        assert_eq!(empty.byte_len(), 0);
    }

    #[test]
    fn test_line_column() {
        let input = Input::from("abc\nde");
        assert_eq!(input.line_column(0), (0, 0)); // 'a'
        assert_eq!(input.line_column(1), (0, 1)); // 'b'
        assert_eq!(input.line_column(2), (0, 2)); // 'c'
        assert_eq!(input.line_column(3), (0, 3)); // '\n'
        assert_eq!(input.line_column(4), (1, 0)); // 'd'
        assert_eq!(input.line_column(5), (1, 1)); // 'e'
    }

    #[test]
    #[should_panic(expected = "input_index 7 out of bounds")]
    fn test_line_column_out_of_bounds() {
        let input = Input::from("abc\nde");
        input.line_column(7);
    }

    #[test]
    fn test_line_column_line_ending_in_newline() {
        let input = Input::from("abc\n");
        assert_eq!(input.line_column(0), (0, 0)); // 'a'
        assert_eq!(input.line_column(1), (0, 1)); // 'b'
        assert_eq!(input.line_column(2), (0, 2)); // 'c'
        assert_eq!(input.line_column(3), (0, 3)); // '\n'
    }

    #[test]
    fn test_line_column_starting_with_newline() {
        let input = Input::from("\nabc");
        assert_eq!(input.line_column(0), (0, 0)); // '\n'
        assert_eq!(input.line_column(1), (1, 0)); // 'a'
        assert_eq!(input.line_column(2), (1, 1)); // 'b'
        assert_eq!(input.line_column(3), (1, 2)); // 'c'
    }

    #[test]
    fn test_line_column_consecutive_newlines() {
        let input = Input::from("a\n\nb");
        assert_eq!(input.line_column(0), (0, 0)); // 'a'
        assert_eq!(input.line_column(1), (0, 1)); // '\n'
        assert_eq!(input.line_column(2), (1, 0)); // '\n' (empty line)
        assert_eq!(input.line_column(3), (2, 0)); // 'b'
    }

    #[test]
    fn test_line_column_no_newlines() {
        let input = Input::from("abc");
        assert_eq!(input.line_column(0), (0, 0));
        assert_eq!(input.line_column(1), (0, 1));
        assert_eq!(input.line_column(2), (0, 2));
    }

    #[test]
    fn test_line_column_single_newline() {
        let input = Input::from("\n");
        assert_eq!(input.line_column(0), (0, 0));
    }
}
