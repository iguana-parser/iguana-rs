use std::io;

use iguana_lsp::analysis::Analysis;
use iguana_runtime::input::read_to_string;
use lsp_types::{Position, Uri};
use rustc_hash::FxHashMap;

/// A map from open document URIs to their analyses. A document without an
/// analysis is out of sync: the server skipped a notification about it, so
/// the text it has is older than the text in the editor.
#[derive(Default)]
pub struct DocumentStore {
    open: FxHashMap<Uri, Option<Analysis>>,
}

impl DocumentStore {
    pub fn set(&mut self, uri: Uri, analysis: Analysis) {
        self.open.insert(uri, Some(analysis));
    }

    /// Records that the server does not have the text of `uri` that the editor
    /// has. Requests for the document fail until `set` gives it its text
    /// again.
    pub fn set_out_of_sync(&mut self, uri: Uri) {
        self.open.insert(uri, None);
    }

    /// Records that the server skipped a change to a document it could not
    /// identify, which can be any of the open documents.
    pub fn set_all_out_of_sync(&mut self) {
        for analysis in self.open.values_mut() {
            *analysis = None;
        }
    }

    pub fn close(&mut self, uri: &Uri) {
        self.open.remove(uri);
    }

    /// Calls `f` with the analysis of `uri`. A file the client has not opened
    /// is read and analyzed for this call only, because the server does not
    /// hear about later changes to the file. The call fails for a document
    /// that is out of sync, because an answer from its old text can be wrong
    /// for the text in the editor.
    pub fn with_analysis<T>(&self, uri: &Uri, f: impl FnOnce(&Analysis) -> T) -> io::Result<T> {
        match self.open.get(uri) {
            Some(Some(analysis)) => Ok(f(analysis)),
            Some(None) => Err(io::Error::other(
                "the server does not have the current text of the document",
            )),
            None => {
                let source = read_to_string(uri.path().as_str())?;
                Ok(f(&Analysis::new(&source)))
            }
        }
    }
}

/// The LSP position after the document's final character.
/// LSP character offsets use UTF-16 code units rather than UTF-8 bytes.
pub fn end_position(source: &str) -> Position {
    let line = source.chars().filter(|c| *c == '\n').count() as u32;
    let character = source.rsplit('\n').next().unwrap().encode_utf16().count() as u32;
    Position::new(line, character)
}
