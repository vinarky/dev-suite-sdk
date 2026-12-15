use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiagnosticSeverity {
    Error = 1,
    Warning = 2,
    Information = 3,
    Hint = 4,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticItem {
    pub line: usize,
    pub start_col: usize,
    pub end_col: usize,
    pub severity: DiagnosticSeverity,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompletionItem {
    pub label: String,
    pub detail: Option<String>,
}

pub fn encode_lsp_message(payload: &Value) -> String {
    let body = payload.to_string();
    format!("Content-Length: {}\r\n\r\n{}", body.len(), body)
}

pub fn read_lsp_message<R: BufRead>(reader: &mut R) -> io::Result<Option<Value>> {
    let mut content_length: Option<usize> = None;
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line)?;
        if read == 0 {
            return Ok(None);
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, val)) = trimmed.split_once(':') {
            if name.eq_ignore_ascii_case("Content-Length") {
                content_length = val.trim().parse::<usize>().ok();
            }
        }
    }

    let Some(len) = content_length else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "missing Content-Length header",
        ));
    };

    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    let parsed = serde_json::from_slice(&buf)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok(Some(parsed))
}

pub struct LspClient {
    child: Child,
    stdin: Arc<Mutex<ChildStdin>>,
    next_id: AtomicI64,
    diagnostics: Arc<Mutex<HashMap<String, Vec<DiagnosticItem>>>>,
}

impl LspClient {
    pub fn spawn(program: &str, args: &[&str]) -> io::Result<Self> {
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("missing LSP stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("missing LSP stdout"))?;

        let diagnostics = Arc::new(Mutex::new(HashMap::new()));
        let diag_clone = Arc::clone(&diagnostics);

        let _ = thread::Builder::new()
            .name("devsuite-lsp-reader".to_owned())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                while let Ok(Some(msg)) = read_lsp_message(&mut reader) {
                    handle_incoming_message(&msg, &diag_clone);
                }
            });

        Ok(Self {
            child,
            stdin: Arc::new(Mutex::new(stdin)),
            next_id: AtomicI64::new(1),
            diagnostics,
        })
    }

    pub fn initialize(&self, root_uri: &str) -> io::Result<i64> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let req = serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "initialize",
            "params": {
                "processId": std::process::id(),
                "rootUri": root_uri,
                "capabilities": {}
            }
        });
        self.send(&req)?;
        let initialized = serde_json::json!({
            "jsonrpc": "2.0",
            "method": "initialized",
            "params": {}
        });
        self.send(&initialized)?;
        Ok(id)
    }

    pub fn did_open(&self, uri: &str, language_id: &str, text: &str) -> io::Result<()> {
        let note = serde_json::json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": {
                    "uri": uri,
                    "languageId": language_id,
                    "version": 1,
                    "text": text
                }
            }
        });
        self.send(&note)
    }

    pub fn did_change(&self, uri: &str, version: i64, text: &str) -> io::Result<()> {
        let note = serde_json::json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didChange",
            "params": {
                "textDocument": { "uri": uri, "version": version },
                "contentChanges": [{ "text": text }]
            }
        });
        self.send(&note)
    }

    pub fn diagnostics_for(&self, uri: &str) -> Vec<DiagnosticItem> {
        self.diagnostics
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(uri)
            .cloned()
            .unwrap_or_default()
    }

    fn send(&self, payload: &Value) -> io::Result<()> {
        let frame = encode_lsp_message(payload);
        let mut guard = self
            .stdin
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.write_all(frame.as_bytes())?;
        guard.flush()
    }
}

impl Drop for LspClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn handle_incoming_message(
    msg: &Value,
    diagnostics: &Mutex<HashMap<String, Vec<DiagnosticItem>>>,
) {
    if msg.get("method").and_then(Value::as_str) != Some("textDocument/publishDiagnostics") {
        return;
    }
    let Some(params) = msg.get("params") else {
        return;
    };
    let Some(uri) = params.get("uri").and_then(Value::as_str) else {
        return;
    };
    let mut items = Vec::new();
    if let Some(arr) = params.get("diagnostics").and_then(Value::as_array) {
        for d in arr {
            let line = d
                .pointer("/range/start/line")
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize;
            let start_col = d
                .pointer("/range/start/character")
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize;
            let end_col = d
                .pointer("/range/end/character")
                .and_then(Value::as_u64)
                .unwrap_or(start_col as u64) as usize;
            let severity = match d.get("severity").and_then(Value::as_u64).unwrap_or(1) {
                2 => DiagnosticSeverity::Warning,
                3 => DiagnosticSeverity::Information,
                4 => DiagnosticSeverity::Hint,
                _ => DiagnosticSeverity::Error,
            };
            let message = d
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            items.push(DiagnosticItem {
                line,
                start_col,
                end_col,
                severity,
                message,
            });
        }
    }
    diagnostics
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(uri.to_owned(), items);
}

#[cfg(test)]
mod tests {
    use super::{
        encode_lsp_message, handle_incoming_message, read_lsp_message, DiagnosticSeverity,
    };
    use std::collections::HashMap;
    use std::io::Cursor;
    use std::sync::Mutex;

    #[test]
    fn encodes_and_decodes_json_rpc_content_length_frames() {
        let payload = serde_json::json!({
            "jsonrpc": "2.0",
            "method": "textDocument/publishDiagnostics",
            "params": {
                "uri": "file:///main.rs",
                "diagnostics": [{
                    "range": { "start": { "line": 3, "character": 4 }, "end": { "line": 3, "character": 9 } },
                    "severity": 2,
                    "message": "unused variable"
                }]
            }
        });

        let wire = encode_lsp_message(&payload);
        let mut cursor = Cursor::new(wire.into_bytes());
        let decoded = read_lsp_message(&mut cursor).unwrap().unwrap();
        assert_eq!(decoded, payload);

        let store = Mutex::new(HashMap::new());
        handle_incoming_message(&decoded, &store);
        let guard = store.lock().unwrap();
        let diags = guard.get("file:///main.rs").unwrap();
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].line, 3);
        assert_eq!(diags[0].severity, DiagnosticSeverity::Warning);
        assert_eq!(diags[0].message, "unused variable");
    }
}
