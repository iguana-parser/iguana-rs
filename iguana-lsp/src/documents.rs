use std::io;
use std::path::{Path, PathBuf};

use iguana_lsp::analysis::Analysis;
use iguana_runtime::input::read_to_string;
use lsp_types::{Position, Uri};
use rustc_hash::FxHashMap;

/// A map from the paths of the open documents to their analyses. A document
/// without an analysis is out of sync: the server skipped a notification
/// about it, so the text it has is older than the text in the editor.
#[derive(Default)]
pub struct DocumentStore {
    open: FxHashMap<PathBuf, Option<Analysis>>,
}

/// The absolute path of the file `uri`, with the escapes of the URI decoded:
/// `%20` in the URI is a space in the path. The server works with files only,
/// so a URI with another scheme, with a host other than `localhost`, or with
/// a relative path is an error.
///
/// A Windows path is returned as written in the URI, both a path with a drive
/// (`/c:/grammar.iggy`) and a network path (`//host/share/grammar.iggy`). The
/// server cannot read a file with a drive from disk, and it does not refuse a
/// network path.
pub fn file_path(uri: &Uri) -> io::Result<PathBuf> {
    let is_file = uri
        .scheme()
        .is_some_and(|scheme| scheme.eq_lowercase("file"));
    let is_local = uri.authority().is_none_or(|authority| {
        let host = authority.as_str();
        host.is_empty() || host.eq_ignore_ascii_case("localhost")
    });
    if !is_file || !is_local || !uri.path().is_absolute() {
        return Err(io::Error::other("the document is not a local file"));
    }
    match uri.path().as_estr().decode().into_string() {
        Ok(path) => Ok(PathBuf::from(path.into_owned())),
        Err(error) => Err(io::Error::new(io::ErrorKind::InvalidData, error)),
    }
}

impl DocumentStore {
    pub fn set(&mut self, path: PathBuf, analysis: Analysis) {
        self.open.insert(path, Some(analysis));
    }

    /// Records that the server does not have the text of `path` that the
    /// editor has. Requests for the document fail until `set` gives it its
    /// text again.
    pub fn set_out_of_sync(&mut self, path: PathBuf) {
        self.open.insert(path, None);
    }

    /// Records that the server skipped a change to a document it could not
    /// identify, which can be any of the open documents.
    pub fn set_all_out_of_sync(&mut self) {
        for analysis in self.open.values_mut() {
            *analysis = None;
        }
    }

    pub fn close(&mut self, path: &Path) {
        self.open.remove(path);
    }

    /// Calls `f` with the analysis of `path`. A file the client has not
    /// opened is read and analyzed for this call only, because the server
    /// does not hear about later changes to the file. The call fails for a
    /// document that is out of sync, because an answer from its old text can
    /// be wrong for the text in the editor.
    pub fn with_analysis<T>(&self, path: &Path, f: impl FnOnce(&Analysis) -> T) -> io::Result<T> {
        match self.open.get(path) {
            Some(Some(analysis)) => Ok(f(analysis)),
            Some(None) => Err(io::Error::other(
                "the server does not have the current text of the document",
            )),
            None => {
                let source = read_to_string(path)?;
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
