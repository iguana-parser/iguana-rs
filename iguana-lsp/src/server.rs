use std::error::Error;
use std::path::PathBuf;

use crate::documents::{DocumentStore, end_position, file_path};
use iguana_lsp::analysis::Analysis;
use iguana_lsp::format::{format_source, line_width};
use lsp_server::{Connection, ErrorCode, Message, Notification, Request, Response};
use lsp_types::notification::{
    DidChangeTextDocument, DidCloseTextDocument, DidOpenTextDocument,
    Notification as LspNotification, PublishDiagnostics,
};
use lsp_types::request::{
    DocumentSymbolRequest, FoldingRangeRequest, Formatting, GotoDefinition, References,
    Request as LspRequest, SemanticTokensFullRequest,
};
use lsp_types::{
    Diagnostic, DocumentSymbolResponse, GotoDefinitionResponse, Location, Position,
    PublishDiagnosticsParams, Range, SemanticTokens, SemanticTokensResult, TextEdit, Uri,
};
use serde::{Serialize, de::DeserializeOwned};

/// Why a request has no result: the error code of the protocol and a message
/// for the client.
struct RequestError {
    code: ErrorCode,
    message: String,
}

pub fn main_loop(connection: Connection) -> Result<(), Box<dyn Error + Sync + Send>> {
    let mut documents = DocumentStore::default();
    for msg in &connection.receiver {
        match msg {
            Message::Request(req) => {
                if connection.handle_shutdown(&req)? {
                    return Ok(());
                }
                let id = req.id.clone();
                let response = match answer(&documents, req) {
                    Ok(result) => Response::new_ok(id, result),
                    Err(error) => Response::new_err(id, error.code as i32, error.message),
                };
                connection.sender.send(Message::Response(response))?;
            }
            // The server does not send requests, so it expects no responses.
            Message::Response(_) => {}
            Message::Notification(notif) => match notif.method.as_str() {
                DidOpenTextDocument::METHOD => {
                    let uri = document_uri(&notif.params);
                    let Some(params) = params::<DidOpenTextDocument>(notif) else {
                        // The client has the document open, and the server
                        // does not have its text. Without a URI, the
                        // notification is about a document that was not
                        // open, and the open documents keep their text.
                        if let Some(path) = uri.as_ref().and_then(document_path) {
                            documents.set_out_of_sync(path);
                        }
                        continue;
                    };
                    let uri = params.text_document.uri;
                    let Some(path) = document_path(&uri) else {
                        continue;
                    };
                    let analysis = Analysis::new(&params.text_document.text);
                    publish_diagnostics(&connection, uri, analysis.diagnostics())?;
                    documents.set(path, analysis);
                }
                DidChangeTextDocument::METHOD => {
                    let uri = document_uri(&notif.params);
                    let Some(params) = params::<DidChangeTextDocument>(notif) else {
                        // Without a URI, the change can be to any of the
                        // open documents.
                        match uri {
                            Some(uri) => {
                                if let Some(path) = document_path(&uri) {
                                    documents.set_out_of_sync(path);
                                }
                            }
                            None => documents.set_all_out_of_sync(),
                        }
                        continue;
                    };
                    let uri = params.text_document.uri;
                    let Some(path) = document_path(&uri) else {
                        continue;
                    };
                    match params.content_changes.into_iter().last() {
                        // The server asks the client for the full text of a
                        // changed document. A change with a range has only
                        // the text that replaces the range.
                        Some(change) if change.range.is_some() => {
                            eprintln!("skipped a change with a range to {}", uri.as_str());
                            documents.set_out_of_sync(path);
                        }
                        Some(change) => {
                            let analysis = Analysis::new(&change.text);
                            publish_diagnostics(&connection, uri, analysis.diagnostics())?;
                            documents.set(path, analysis);
                        }
                        None => {}
                    }
                }
                DidCloseTextDocument::METHOD => {
                    let Some(params) = params::<DidCloseTextDocument>(notif) else {
                        continue;
                    };
                    if let Some(path) = document_path(&params.text_document.uri) {
                        documents.close(&path);
                    }
                }
                _ => {}
            },
        }
    }
    Ok(())
}

/// The result of the request `req`, as JSON.
fn answer(documents: &DocumentStore, req: Request) -> Result<serde_json::Value, RequestError> {
    match req.method.as_str() {
        SemanticTokensFullRequest::METHOD => {
            let params = cast::<SemanticTokensFullRequest>(req)?;
            analyze(documents, &params.text_document.uri, |analysis| {
                SemanticTokensResult::Tokens(SemanticTokens {
                    result_id: None,
                    data: analysis.semantic_tokens().to_vec(),
                })
            })
        }
        Formatting::METHOD => {
            let params = cast::<Formatting>(req)?;
            let line_width = line_width(&params.options);
            analyze(documents, &params.text_document.uri, |analysis| {
                formatting_edits(analysis.source(), line_width)
            })
        }
        References::METHOD => {
            let params = cast::<References>(req)?;
            let uri = &params.text_document_position.text_document.uri;
            let position = params.text_document_position.position;
            let include_declaration = params.context.include_declaration;
            analyze(documents, uri, |analysis| {
                analysis
                    .references(position, include_declaration)
                    .into_iter()
                    .map(|range| Location::new(uri.clone(), range))
                    .collect::<Vec<_>>()
            })
        }
        GotoDefinition::METHOD => {
            let params = cast::<GotoDefinition>(req)?;
            let uri = &params.text_document_position_params.text_document.uri;
            let position = params.text_document_position_params.position;
            analyze(documents, uri, |analysis| {
                analysis
                    .definition(position)
                    .map(|range| GotoDefinitionResponse::Scalar(Location::new(uri.clone(), range)))
            })
        }
        DocumentSymbolRequest::METHOD => {
            let params = cast::<DocumentSymbolRequest>(req)?;
            analyze(documents, &params.text_document.uri, |analysis| {
                DocumentSymbolResponse::Nested(analysis.document_symbols().to_vec())
            })
        }
        FoldingRangeRequest::METHOD => {
            let params = cast::<FoldingRangeRequest>(req)?;
            analyze(documents, &params.text_document.uri, |analysis| {
                analysis.folding_ranges().to_vec()
            })
        }
        method => Err(RequestError {
            code: ErrorCode::MethodNotFound,
            message: format!("unknown request: {method}"),
        }),
    }
}

/// The answer computed from the analysis of `uri`, as JSON. The request fails
/// for a document that is not a file, for a file that the client has not
/// opened and the server cannot read, and for a document that is out of sync.
fn analyze<T: Serialize>(
    documents: &DocumentStore,
    uri: &Uri,
    answer: impl FnOnce(&Analysis) -> T,
) -> Result<serde_json::Value, RequestError> {
    let result = file_path(uri)
        .and_then(|path| documents.with_analysis(&path, answer))
        .map_err(|error| RequestError {
            code: ErrorCode::RequestFailed,
            message: format!("{}: {error}", uri.as_str()),
        })?;
    serde_json::to_value(&result).map_err(|error| RequestError {
        code: ErrorCode::InternalError,
        message: error.to_string(),
    })
}

/// The edits that replace `source` with its text formatted for lines of
/// `line_width` characters. The list is empty when the formatted text equals
/// `source`, and the result is `None` when `source` does not parse or is
/// ambiguous.
fn formatting_edits(source: &str, line_width: usize) -> Option<Vec<TextEdit>> {
    let formatted = format_source(source, line_width)?;
    if formatted == source {
        return Some(Vec::new());
    }
    Some(vec![TextEdit {
        range: Range {
            start: Position::new(0, 0),
            end: end_position(source),
        },
        new_text: formatted,
    }])
}

fn publish_diagnostics(
    connection: &Connection,
    uri: Uri,
    diagnostics: &[Diagnostic],
) -> Result<(), Box<dyn Error + Sync + Send>> {
    let params = PublishDiagnosticsParams {
        uri,
        diagnostics: diagnostics.to_vec(),
        version: None,
    };
    let notif = Notification {
        method: PublishDiagnostics::METHOD.to_string(),
        params: serde_json::to_value(params).unwrap(),
    };
    connection.sender.send(Message::Notification(notif))?;
    Ok(())
}

/// The parameters of the request `req` of kind `R`.
fn cast<R>(req: Request) -> Result<R::Params, RequestError>
where
    R: LspRequest,
    R::Params: DeserializeOwned,
{
    match req.extract(R::METHOD) {
        Ok((_, params)) => Ok(params),
        Err(error) => Err(RequestError {
            code: ErrorCode::InvalidParams,
            message: error.to_string(),
        }),
    }
}

/// The URI in the `textDocument` of the parameters of a notification, if the
/// parameters have one.
fn document_uri(params: &serde_json::Value) -> Option<Uri> {
    params.pointer("/textDocument/uri")?.as_str()?.parse().ok()
}

/// The path of the document `uri` of a notification. A notification has no
/// response, so one about a document that is not a file is reported on
/// stderr and skipped.
fn document_path(uri: &Uri) -> Option<PathBuf> {
    match file_path(uri) {
        Ok(path) => Some(path),
        Err(error) => {
            eprintln!("{}: {error}", uri.as_str());
            None
        }
    }
}

/// The parameters of the notification `notif` of kind `N`. A notification has
/// no response, so one with parameters that cannot be read is reported on
/// stderr and skipped.
fn params<N>(notif: Notification) -> Option<N::Params>
where
    N: LspNotification,
    N::Params: DeserializeOwned,
{
    match notif.extract(N::METHOD) {
        Ok(params) => Some(params),
        Err(error) => {
            eprintln!("{error}");
            None
        }
    }
}
