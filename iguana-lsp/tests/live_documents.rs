use std::{
    env, fs,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{self, Child, ChildStdin, ChildStdout, Command, Stdio},
    str::FromStr,
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use lsp_server::{ErrorCode, Message, Notification, Request, RequestId, Response};
use lsp_types::{
    Diagnostic, DidChangeTextDocumentParams, DidCloseTextDocumentParams, DidOpenTextDocumentParams,
    DocumentFormattingParams, FormattingOptions, GotoDefinitionParams, GotoDefinitionResponse,
    InitializeParams, InitializedParams, PartialResultParams, Position, PublishDiagnosticsParams,
    Range, ReferenceContext, ReferenceParams, TextDocumentContentChangeEvent,
    TextDocumentIdentifier, TextDocumentItem, TextDocumentPositionParams, TextEdit, Uri,
    VersionedTextDocumentIdentifier, WorkDoneProgressParams,
    notification::{
        DidChangeTextDocument, DidCloseTextDocument, DidOpenTextDocument, Exit, Initialized,
        Notification as _, PublishDiagnostics,
    },
    request::{Formatting, GotoDefinition, Initialize, References, Request as _, Shutdown},
};

struct LspProcess {
    child: Child,
    stdin: ChildStdin,
    /// The messages of the server, which a thread reads from its stdout.
    messages: Receiver<Message>,
}

/// How long a test waits for a message of the server before it fails.
const RECEIVE_TIMEOUT: Duration = Duration::from_secs(30);

/// Reads one message of the server, or `None` at the end of its output.
fn read_message(stdout: &mut BufReader<ChildStdout>) -> Option<Message> {
    let mut content_length = None;
    loop {
        let mut header = String::new();
        if stdout.read_line(&mut header).unwrap() == 0 {
            return None;
        }
        if header == "\r\n" {
            break;
        }
        if let Some(value) = header.strip_prefix("Content-Length:") {
            content_length = Some(value.trim().parse::<usize>().unwrap());
        }
    }

    let mut payload = vec![0; content_length.unwrap()];
    stdout.read_exact(&mut payload).unwrap();
    Some(serde_json::from_slice(&payload).unwrap())
}

impl LspProcess {
    fn start() -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_iguana-lsp"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let (sender, messages) = mpsc::channel();
        thread::spawn(move || {
            while let Some(message) = read_message(&mut stdout) {
                if sender.send(message).is_err() {
                    break;
                }
            }
        });
        let mut process = Self {
            child,
            stdin,
            messages,
        };

        process.request::<Initialize>(InitializeParams::default());
        process.notify::<Initialized>(InitializedParams {});
        process
    }

    fn send(&mut self, message: Message) {
        let payload = serde_json::to_vec(&message).unwrap();
        write!(self.stdin, "Content-Length: {}\r\n\r\n", payload.len()).unwrap();
        self.stdin.write_all(&payload).unwrap();
        self.stdin.flush().unwrap();
    }

    /// The next message of the server. A server that does not send one in
    /// time fails the test, so a request without a response cannot hang it.
    fn receive(&mut self) -> Message {
        self.messages
            .recv_timeout(RECEIVE_TIMEOUT)
            .expect("the server did not send a message in time")
    }

    fn receive_response(&mut self, id: &RequestId) -> Response {
        loop {
            match self.receive() {
                Message::Response(response) if response.id == *id => return response,
                Message::Notification(_) => {}
                other => panic!("unexpected server message: {other:?}"),
            }
        }
    }

    fn request<R: lsp_types::request::Request>(&mut self, params: R::Params) -> R::Result {
        let id = RequestId::from(1);
        self.send(Message::Request(Request::new(
            id.clone(),
            R::METHOD.to_string(),
            params,
        )));
        let response = self.receive_response(&id);
        serde_json::from_value(response.response_result.unwrap()).unwrap()
    }

    fn notify<N: lsp_types::notification::Notification>(&mut self, params: N::Params) {
        self.send(Message::Notification(Notification::new(
            N::METHOD.to_string(),
            params,
        )));
    }

    fn open(&mut self, uri: &Uri, text: &str) {
        self.notify::<DidOpenTextDocument>(DidOpenTextDocumentParams {
            text_document: TextDocumentItem::new(
                uri.clone(),
                "iggy".to_string(),
                1,
                text.to_string(),
            ),
        });
    }

    fn change(&mut self, uri: &Uri, text: &str) {
        self.notify::<DidChangeTextDocument>(DidChangeTextDocumentParams {
            text_document: VersionedTextDocumentIdentifier::new(uri.clone(), 2),
            content_changes: vec![TextDocumentContentChangeEvent {
                range: None,
                range_length: None,
                text: text.to_string(),
            }],
        });
    }

    fn close(&mut self, uri: &Uri) {
        self.notify::<DidCloseTextDocument>(DidCloseTextDocumentParams {
            text_document: TextDocumentIdentifier::new(uri.clone()),
        });
    }

    fn format(&mut self, uri: &Uri) -> Option<Vec<TextEdit>> {
        self.request::<Formatting>(DocumentFormattingParams {
            text_document: TextDocumentIdentifier::new(uri.clone()),
            options: FormattingOptions {
                tab_size: 2,
                insert_spaces: true,
                ..FormattingOptions::default()
            },
            work_done_progress_params: WorkDoneProgressParams::default(),
        })
    }

    fn definition(&mut self, uri: &Uri, position: Position) -> Option<Range> {
        let result = self.request::<GotoDefinition>(GotoDefinitionParams {
            text_document_position_params: TextDocumentPositionParams::new(
                TextDocumentIdentifier::new(uri.clone()),
                position,
            ),
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        });
        result.map(|result| match result {
            GotoDefinitionResponse::Scalar(location) => location.range,
            other => panic!("unexpected definition response: {other:?}"),
        })
    }

    fn references(&mut self, uri: &Uri, position: Position) -> Vec<Range> {
        let locations = self.request::<References>(ReferenceParams {
            text_document_position: TextDocumentPositionParams::new(
                TextDocumentIdentifier::new(uri.clone()),
                position,
            ),
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
            context: ReferenceContext {
                include_declaration: false,
            },
        });
        locations
            .unwrap_or_default()
            .into_iter()
            .map(|location| location.range)
            .collect()
    }

    fn receive_diagnostics(&mut self) -> Vec<Diagnostic> {
        match self.receive() {
            Message::Notification(notification)
                if notification.method == PublishDiagnostics::METHOD =>
            {
                let params: PublishDiagnosticsParams =
                    serde_json::from_value(notification.params).unwrap();
                params.diagnostics
            }
            other => panic!("unexpected server message: {other:?}"),
        }
    }

    fn shutdown(mut self) {
        self.request::<Shutdown>(());
        self.notify::<Exit>(());
        assert!(self.child.wait().unwrap().success());
    }
}

impl Drop for LspProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A file path under the temporary directory that does not exist yet, and its
/// URI.
fn temporary_file(name: &str) -> (PathBuf, Uri) {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = env::temp_dir().join(format!("iguana-lsp-{name}-{}-{unique}.iggy", process::id()));
    let uri = file_uri(&path, true);
    (path, uri)
}

/// The `file` URI of the Unix path `path`. Every byte of the path other than a letter, a
/// digit, `-`, `.`, `_`, `~`, and `/` is escaped, with uppercase or lowercase
/// hexadecimal digits.
fn file_uri(path: &Path, uppercase: bool) -> Uri {
    let mut uri = String::from("file://");
    for byte in path.to_str().unwrap().bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                uri.push(byte as char);
            }
            _ if uppercase => uri.push_str(&format!("%{byte:02X}")),
            _ => uri.push_str(&format!("%{byte:02x}")),
        }
    }
    Uri::from_str(&uri).unwrap()
}

/// The URI of a document that exists only in the editor.
fn editor_uri() -> Uri {
    Uri::from_str("file:///live-document.iggy").unwrap()
}

/// `A` refers to `B` on line 3, and the head of `B` is on line `5 + blank_lines`.
fn grammar_with_gap(blank_lines: usize) -> String {
    format!(
        "grammar T\n\nA\n  = B\n\n{}B\n  = \"x\"\n",
        "\n".repeat(blank_lines)
    )
}

#[test]
fn formatting_uses_text_from_the_latest_document_change() {
    let (path, uri) = temporary_file("live-document");
    let saved = "grammar Test\n\nA = \"a\"\n\nB = \"b\"\n";
    let live = "grammar Test\n\nA = \"a\"\n\n// middle comment\n\nB = \"😀\"";
    fs::write(&path, saved).unwrap();

    let mut server = LspProcess::start();
    server.open(&uri, saved);
    server.change(&uri, live);

    assert_eq!(
        server.format(&uri),
        Some(vec![TextEdit {
            range: Range::new(Position::new(0, 0), Position::new(6, 8)),
            new_text: "grammar Test\n\nA\n  = \"a\"\n\n// middle comment\n\nB\n  = \"😀\"\n"
                .to_string(),
        }])
    );

    server.shutdown();
    fs::remove_file(path).unwrap();
}

#[test]
fn unchanged_formatting_returns_no_edits() {
    let (path, uri) = temporary_file("unchanged-formatting");
    let source = "grammar Test\n\nS=(\"a\" // inside group\n| \"b\")\n";
    fs::write(&path, source).unwrap();

    let mut server = LspProcess::start();
    assert_eq!(server.format(&uri), Some(Vec::new()));

    server.shutdown();
    assert_eq!(fs::read_to_string(&path).unwrap(), source);
    fs::remove_file(path).unwrap();
}

#[test]
fn formatting_range_includes_a_trailing_newline() {
    let (path, uri) = temporary_file("trailing-newline");
    let source = "grammar Test\n\nS=\"a\"\n";
    fs::write(&path, source).unwrap();

    let mut server = LspProcess::start();
    assert_eq!(
        server.format(&uri),
        Some(vec![TextEdit {
            range: Range::new(Position::new(0, 0), Position::new(3, 0)),
            new_text: "grammar Test\n\nS\n  = \"a\"\n".to_string(),
        }])
    );

    server.shutdown();
    assert_eq!(fs::read_to_string(&path).unwrap(), source);
    fs::remove_file(path).unwrap();
}

#[test]
fn requests_answer_from_the_latest_document_change() {
    let uri = editor_uri();
    let reference = Position::new(3, 4);

    let mut server = LspProcess::start();
    server.open(&uri, &grammar_with_gap(0));
    assert_eq!(
        server.definition(&uri, reference).unwrap().start,
        Position::new(5, 0)
    );

    server.change(&uri, &grammar_with_gap(3));
    assert_eq!(
        server.definition(&uri, reference).unwrap().start,
        Position::new(8, 0)
    );
    assert_eq!(
        server.references(&uri, Position::new(8, 0))[0].start,
        reference
    );

    server.shutdown();
}

#[test]
fn closed_document_answers_from_the_file_on_disk() {
    let (path, uri) = temporary_file("closed-document");
    let reference = Position::new(3, 4);
    fs::write(&path, grammar_with_gap(3)).unwrap();

    let mut server = LspProcess::start();
    server.open(&uri, &grammar_with_gap(0));
    assert_eq!(
        server.definition(&uri, reference).unwrap().start,
        Position::new(5, 0)
    );

    server.close(&uri);
    assert_eq!(
        server.definition(&uri, reference).unwrap().start,
        Position::new(8, 0)
    );

    server.shutdown();
    fs::remove_file(path).unwrap();
}

#[test]
fn unopened_document_follows_the_file_on_disk() {
    let (path, uri) = temporary_file("unopened-document");
    let reference = Position::new(3, 4);
    fs::write(&path, grammar_with_gap(0)).unwrap();

    let mut server = LspProcess::start();
    assert_eq!(
        server.definition(&uri, reference).unwrap().start,
        Position::new(5, 0)
    );

    fs::write(&path, grammar_with_gap(3)).unwrap();
    assert_eq!(
        server.definition(&uri, reference).unwrap().start,
        Position::new(8, 0)
    );

    server.shutdown();
    fs::remove_file(path).unwrap();
}

#[test]
fn position_after_the_last_line_has_no_answer() {
    let uri = editor_uri();
    let source = grammar_with_gap(0);
    let after_last_line = Position::new(source.lines().count() as u32, 0);

    let mut server = LspProcess::start();
    server.open(&uri, &source);
    assert_eq!(server.definition(&uri, after_last_line), None);
    assert_eq!(server.references(&uri, after_last_line), vec![]);

    server.shutdown();
}

#[test]
fn diagnostics_follow_each_document_change() {
    let uri = editor_uri();

    let mut server = LspProcess::start();
    server.open(&uri, "grammar");
    let diagnostics = server.receive_diagnostics();
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].range.start, Position::new(0, 7));

    server.change(&uri, &grammar_with_gap(0));
    assert_eq!(server.receive_diagnostics(), vec![]);

    server.change(&uri, "grammar T\n\nA\n  = Missing\n");
    let diagnostics = server.receive_diagnostics();
    assert_eq!(diagnostics.len(), 1);
    assert!(diagnostics[0].message.contains("Missing"));

    server.shutdown();
}

#[test]
fn raw_newline_in_a_literal_publishes_a_parse_error() {
    let uri = editor_uri();

    let mut server = LspProcess::start();
    server.open(&uri, "grammar T\nS = \"abc\nx\"\n");
    let diagnostics = server.receive_diagnostics();
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].range.start, Position::new(1, 4));

    server.shutdown();
}

impl LspProcess {
    /// Sends a request with `params` as written and returns the code of the
    /// error in the response.
    fn error_code(&mut self, method: &str, params: serde_json::Value) -> i32 {
        let id = RequestId::from(2);
        self.send(Message::Request(Request::new(
            id.clone(),
            method.to_string(),
            params,
        )));
        self.receive_response(&id).response_result.unwrap_err().code
    }
}

#[test]
fn a_request_that_cannot_be_answered_gets_an_error_response() {
    let (_, missing_uri) = temporary_file("missing");
    let mut server = LspProcess::start();

    assert_eq!(
        server.error_code(Formatting::METHOD, serde_json::json!({ "textDocument": 7 })),
        ErrorCode::InvalidParams as i32
    );
    assert_eq!(
        server.error_code("iguana/unknown", serde_json::Value::Null),
        ErrorCode::MethodNotFound as i32
    );
    let params = DocumentFormattingParams {
        text_document: TextDocumentIdentifier::new(missing_uri),
        options: FormattingOptions::default(),
        work_done_progress_params: WorkDoneProgressParams::default(),
    };
    assert_eq!(
        server.error_code(Formatting::METHOD, serde_json::to_value(params).unwrap()),
        ErrorCode::RequestFailed as i32
    );

    server.shutdown();
}

#[test]
fn a_notification_with_unreadable_parameters_is_skipped() {
    let uri = editor_uri();
    let mut server = LspProcess::start();
    server.send(Message::Notification(Notification::new(
        DidOpenTextDocument::METHOD.to_string(),
        serde_json::json!({ "textDocument": 7 }),
    )));

    // The server is still running and answers from the next notification.
    server.open(&uri, "grammar Test\n\nA\n  = \"a\"\n");
    assert_eq!(server.format(&uri), Some(Vec::new()));

    server.shutdown();
}

#[test]
fn a_skipped_change_puts_the_document_out_of_sync() {
    let uri = editor_uri();
    let mut server = LspProcess::start();
    server.open(&uri, "grammar Test\n\nA = \"a\"\n");

    // A change without a version, which the server cannot read.
    server.send(Message::Notification(Notification::new(
        DidChangeTextDocument::METHOD.to_string(),
        serde_json::json!({
            "textDocument": { "uri": uri.as_str() },
            "contentChanges": [{ "text": "grammar Test\n\nA = \"b\"\n" }],
        }),
    )));
    let params = DocumentFormattingParams {
        text_document: TextDocumentIdentifier::new(uri.clone()),
        options: FormattingOptions::default(),
        work_done_progress_params: WorkDoneProgressParams::default(),
    };
    assert_eq!(
        server.error_code(Formatting::METHOD, serde_json::to_value(params).unwrap()),
        ErrorCode::RequestFailed as i32
    );

    // The next full text of the document puts it back in sync.
    server.change(&uri, "grammar Test\n\nA\n  = \"b\"\n");
    assert_eq!(server.format(&uri), Some(Vec::new()));

    server.shutdown();
}

impl LspProcess {
    /// Whether the server answers a formatting request for `uri` with the
    /// error of a document that is out of sync.
    fn refuses_to_format(&mut self, uri: &Uri) -> bool {
        let params = DocumentFormattingParams {
            text_document: TextDocumentIdentifier::new(uri.clone()),
            options: FormattingOptions::default(),
            work_done_progress_params: WorkDoneProgressParams::default(),
        };
        let id = RequestId::from(3);
        self.send(Message::Request(Request::new(
            id.clone(),
            Formatting::METHOD.to_string(),
            params,
        )));
        match self.receive_response(&id).response_result {
            Ok(_) => false,
            Err(error) => {
                assert!(
                    error
                        .message
                        .ends_with("the server does not have the current text of the document"),
                    "{}",
                    error.message
                );
                true
            }
        }
    }

    /// Sends a change that replaces the first character of `uri` with `text`.
    fn change_first_character(&mut self, uri: &Uri, text: &str) {
        self.notify::<DidChangeTextDocument>(DidChangeTextDocumentParams {
            text_document: VersionedTextDocumentIdentifier::new(uri.clone(), 3),
            content_changes: vec![TextDocumentContentChangeEvent {
                range: Some(Range::new(Position::new(0, 0), Position::new(0, 1))),
                range_length: None,
                text: text.to_string(),
            }],
        });
    }
}

const FORMATTED: &str = "grammar Test\n\nA\n  = \"a\"\n";

#[test]
fn an_open_notification_without_a_uri_leaves_the_open_documents_in_sync() {
    let first = editor_uri();
    let second = Uri::from_str("file:///second-live-document.iggy").unwrap();
    let mut server = LspProcess::start();
    server.open(&first, FORMATTED);
    server.open(&second, FORMATTED);

    server.send(Message::Notification(Notification::new(
        DidOpenTextDocument::METHOD.to_string(),
        serde_json::json!({ "textDocument": 7 }),
    )));

    assert_eq!(server.format(&first), Some(Vec::new()));
    assert_eq!(server.format(&second), Some(Vec::new()));
    server.shutdown();
}

#[test]
fn an_open_notification_the_server_cannot_read_puts_its_document_out_of_sync() {
    let first = editor_uri();
    // The file is on disk, so the server could answer from it if it did not
    // know that the editor has the document open.
    let (path, second) = temporary_file("unreadable-open");
    fs::write(&path, FORMATTED).unwrap();
    let mut server = LspProcess::start();
    server.open(&first, FORMATTED);

    // An open notification without the text of the document.
    server.send(Message::Notification(Notification::new(
        DidOpenTextDocument::METHOD.to_string(),
        serde_json::json!({ "textDocument": { "uri": second.as_str() } }),
    )));

    assert!(server.refuses_to_format(&second));
    assert_eq!(server.format(&first), Some(Vec::new()));
    server.shutdown();
    fs::remove_file(path).unwrap();
}

#[test]
fn a_change_without_a_uri_puts_every_open_document_out_of_sync() {
    let first = editor_uri();
    let second = Uri::from_str("file:///second-live-document.iggy").unwrap();
    let mut server = LspProcess::start();
    server.open(&first, FORMATTED);
    server.open(&second, FORMATTED);

    server.send(Message::Notification(Notification::new(
        DidChangeTextDocument::METHOD.to_string(),
        serde_json::json!({ "contentChanges": [{ "text": FORMATTED }] }),
    )));

    assert!(server.refuses_to_format(&first));
    assert!(server.refuses_to_format(&second));
    server.shutdown();
}

#[test]
fn a_change_with_a_range_puts_the_document_out_of_sync() {
    let uri = editor_uri();
    let mut server = LspProcess::start();
    server.open(&uri, FORMATTED);
    assert_eq!(server.format(&uri), Some(Vec::new()));

    server.change_first_character(&uri, "G");
    assert!(server.refuses_to_format(&uri));

    // A second change with a range does not put the document back in sync.
    server.change_first_character(&uri, "g");
    assert!(server.refuses_to_format(&uri));

    // The full text does.
    server.change(&uri, FORMATTED);
    assert_eq!(server.format(&uri), Some(Vec::new()));
    server.shutdown();
}

#[test]
fn closing_a_document_that_is_out_of_sync_answers_from_the_file_on_disk() {
    let (path, uri) = temporary_file("out-of-sync-closed");
    fs::write(&path, FORMATTED).unwrap();
    let mut server = LspProcess::start();
    server.open(&uri, FORMATTED);
    server.change_first_character(&uri, "G");
    assert!(server.refuses_to_format(&uri));

    server.close(&uri);
    assert_eq!(server.format(&uri), Some(Vec::new()));
    server.shutdown();
    fs::remove_file(path).unwrap();
}

/// A file path under the temporary directory with a space and a character
/// outside ASCII in its name. The file does not exist yet.
fn temporary_file_with_escapes() -> PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    env::temp_dir().join(format!("iguana lsp é-{}-{unique}.iggy", process::id()))
}

#[test]
fn an_unopened_file_with_escaped_characters_in_its_uri_is_read_from_disk() {
    let path = temporary_file_with_escapes();
    fs::write(&path, FORMATTED).unwrap();
    let uri = file_uri(&path, true);
    assert!(uri.as_str().contains("%20") && uri.as_str().contains("%C3%A9"));

    let mut server = LspProcess::start();
    assert_eq!(server.format(&uri), Some(Vec::new()));

    server.shutdown();
    fs::remove_file(path).unwrap();
}

#[test]
fn uris_that_escape_the_path_differently_are_one_document() {
    let path = temporary_file_with_escapes();
    fs::write(&path, FORMATTED).unwrap();
    let opened = file_uri(&path, true);
    let requested = file_uri(&path, false);
    assert_ne!(opened, requested);

    // The text in the editor is not formatted, and the file on disk is.
    let mut server = LspProcess::start();
    server.open(&opened, "grammar Test\n\nA = \"a\"\n");
    let edits = server.format(&requested).unwrap();
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].new_text, FORMATTED);

    // Closing the document by the other URI closes it.
    server.close(&requested);
    assert_eq!(server.format(&opened), Some(Vec::new()));

    server.shutdown();
    fs::remove_file(path).unwrap();
}

const UNFORMATTED: &str = "grammar Test\n\nA = \"a\"\n";

#[test]
fn a_document_that_is_not_a_local_file_is_refused() {
    let (path, file) = temporary_file("not-a-file");
    fs::write(&path, FORMATTED).unwrap();
    let mut server = LspProcess::start();

    // The path of the file in a URI of another kind, on another host, and as
    // a relative path, and a path that is not UTF-8.
    for uri in [
        file.as_str().replacen("file://", "git:", 1),
        file.as_str().replacen("file://", "file://host", 1),
        file.as_str().replacen("file:///", "file:", 1),
        "file:///tmp/%FF.iggy".to_string(),
    ] {
        // The open notification is skipped: the file keeps the text it has
        // on disk.
        server.open(&Uri::from_str(&uri).unwrap(), UNFORMATTED);
        assert_eq!(server.format(&file), Some(Vec::new()), "{uri}");

        let params = serde_json::json!({
            "textDocument": { "uri": uri },
            "options": { "tabSize": 2, "insertSpaces": true },
        });
        assert_eq!(
            server.error_code(Formatting::METHOD, params),
            ErrorCode::RequestFailed as i32,
            "{uri}"
        );
    }
    server.shutdown();
    fs::remove_file(path).unwrap();
}

#[test]
fn a_file_uri_with_the_host_localhost_is_the_local_file() {
    let (path, uri) = temporary_file("localhost");
    fs::write(&path, FORMATTED).unwrap();
    let with_host = uri.as_str().replacen("file://", "file://LocalHost", 1);
    let with_host = Uri::from_str(&with_host).unwrap();

    // The file is read from disk when it is not open.
    let mut server = LspProcess::start();
    assert_eq!(server.format(&with_host), Some(Vec::new()));

    // The text in the editor answers a request by the other URI.
    server.open(&with_host, UNFORMATTED);
    assert_eq!(server.format(&uri).unwrap().len(), 1);
    server.close(&uri);
    assert_eq!(server.format(&with_host), Some(Vec::new()));

    server.shutdown();
    fs::remove_file(path).unwrap();
}

#[test]
fn empty_and_dot_segments_in_a_path_do_not_change_the_document() {
    let (path, uri) = temporary_file("segments");
    fs::write(&path, FORMATTED).unwrap();
    let name = path.file_name().unwrap().to_str().unwrap();
    let mut server = LspProcess::start();
    for segment in ["./", "%2E/", "/"] {
        let variant = uri.as_str().replacen(name, &format!("{segment}{name}"), 1);
        let variant = Uri::from_str(&variant).unwrap();
        assert_ne!(variant, uri);

        // The file is read from disk when it is not open.
        assert_eq!(server.format(&variant), Some(Vec::new()));

        // The text in the editor answers a request by the other URI, and so
        // does a document that is out of sync.
        server.open(&uri, UNFORMATTED);
        assert_eq!(server.format(&variant).unwrap().len(), 1);
        server.change_first_character(&uri, "G");
        assert!(server.refuses_to_format(&variant));
        server.close(&variant);
        assert_eq!(server.format(&uri), Some(Vec::new()));
    }
    server.shutdown();
    fs::remove_file(path).unwrap();
}
