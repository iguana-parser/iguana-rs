use std::io::{self, Write};

/// A graph that can serialize itself to Graphviz DOT text.
pub trait ToDot {
    fn write_dot<W: Write>(&self, w: &mut W) -> io::Result<()>;
}

/// Escape a string for use inside a double-quoted DOT label.
pub(crate) fn escape_label(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}
