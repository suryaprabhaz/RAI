//! Minimal, dependency-free MCP (Model Context Protocol) client over stdio.
//!
//! Each configured server is launched as a child process and spoken to with
//! newline-delimited JSON-RPC 2.0: `initialize`, `notifications/initialized`,
//! `tools/list` and `tools/call`. Nothing is installed or downloaded
//! automatically; the user adds servers explicitly in Settings.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;
use uuid::Uuid;

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct McpServerConfig {
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpToolInfo {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub input_schema: Value,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpToolView {
    pub name: String,
    pub description: String,
    pub read_only: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerView {
    pub id: String,
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub enabled: bool,
    /// "connected" | "idle" | "disabled" | "error"
    pub status: String,
    pub error: Option<String>,
    pub tools: Vec<McpToolView>,
}

pub struct McpClient {
    pub config: McpServerConfig,
    stdin: Mutex<ChildStdin>,
    pending: Arc<Mutex<HashMap<u64, mpsc::Sender<Value>>>>,
    next_id: AtomicU64,
    child: Mutex<Child>,
    alive: Arc<AtomicBool>,
    pub tools: Vec<McpToolInfo>,
}

// A broken server can keep stdout open without ever writing a delimiter.
// Stop the connection on oversized frames rather than parsing a truncated tail.
const MAX_FRAME_BYTES: u64 = 8 * 1024 * 1024;

fn read_frame(reader: &mut impl BufRead, line: &mut String, limit: u64) -> std::io::Result<bool> {
    line.clear();
    let bytes = reader.take(limit + 1).read_line(line)?;
    if bytes as u64 > limit {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "MCP frame exceeds the size limit",
        ));
    }
    Ok(bytes != 0)
}

// Servers can send their own requests with IDs matching our in-flight calls.
fn response_id(value: &Value) -> Option<u64> {
    if value.get("method").is_some()
        || value.get("result").is_some() == value.get("error").is_some()
    {
        return None;
    }
    value.get("id")?.as_u64()
}

impl McpClient {
    fn start(config: &McpServerConfig) -> Result<Self, String> {
        let mut command = Command::new(&config.command);
        command
            .args(&config.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // CREATE_NO_WINDOW so console servers do not flash a window.
            command.creation_flags(0x0800_0000);
        }
        let mut child = command.spawn().map_err(|e| {
            format!(
                "Could not start MCP server \"{}\" ({}): {e}",
                config.name, config.command
            )
        })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "The MCP server has no input pipe.".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "The MCP server has no output pipe.".to_string())?;
        let pending: Arc<Mutex<HashMap<u64, mpsc::Sender<Value>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let alive = Arc::new(AtomicBool::new(true));
        let reader_pending = pending.clone();
        let reader_alive = alive.clone();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            while let Ok(true) = read_frame(&mut reader, &mut line, MAX_FRAME_BYTES) {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
                    continue;
                };
                // Responses carry a numeric id; notifications (no id) are ignored.
                if let Some(id) = response_id(&value) {
                    let sender = reader_pending.lock().ok().and_then(|mut map| map.remove(&id));
                    if let Some(sender) = sender {
                        let _ = sender.send(value);
                    }
                }
            }
            reader_alive.store(false, Ordering::SeqCst);
            // Dropping the senders wakes any callers still waiting.
            if let Ok(mut map) = reader_pending.lock() {
                map.clear();
            }
        });
        let mut client = Self {
            config: config.clone(),
            stdin: Mutex::new(stdin),
            pending,
            next_id: AtomicU64::new(1),
            child: Mutex::new(child),
            alive,
            tools: Vec::new(),
        };

        client.request(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": "RAI Desktop", "version": env!("CARGO_PKG_VERSION") }
            }),
            Duration::from_secs(20),
        )?;
        client.notify("notifications/initialized", json!({}))?;

        let mut tools: Vec<McpToolInfo> = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..8 {
            let mut params = json!({});
            if let Some(next) = &cursor {
                params["cursor"] = json!(next);
            }
            let result = client.request("tools/list", params, Duration::from_secs(20))?;
            if let Some(array) = result.get("tools").and_then(|v| v.as_array()) {
                for tool in array {
                    let Some(name) = tool.get("name").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    let description = tool
                        .get("description")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let read_only = tool
                        .pointer("/annotations/readOnlyHint")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let mut input_schema = tool
                        .get("inputSchema")
                        .cloned()
                        .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
                    if !input_schema.is_object() {
                        input_schema = json!({ "type": "object", "properties": {} });
                    }
                    tools.push(McpToolInfo {
                        name: name.to_string(),
                        description,
                        read_only,
                        input_schema,
                    });
                }
            }
            cursor = result
                .get("nextCursor")
                .and_then(|v| v.as_str())
                .map(str::to_owned);
            if cursor.is_none() {
                break;
            }
        }
        client.tools = tools;
        Ok(client)
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    fn write_message(&self, message: &Value) -> Result<(), String> {
        let mut stdin = self
            .stdin
            .lock()
            .map_err(|_| "The MCP connection is unavailable.".to_string())?;
        let line = serde_json::to_string(message).map_err(|e| e.to_string())?;
        writeln!(stdin, "{line}")
            .and_then(|_| stdin.flush())
            .map_err(|e| format!("Could not write to MCP server \"{}\": {e}", self.config.name))
    }

    fn notify(&self, method: &str, params: Value) -> Result<(), String> {
        self.write_message(&json!({ "jsonrpc": "2.0", "method": method, "params": params }))
    }

    fn request(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (sender, receiver) = mpsc::channel::<Value>();
        {
            // Register under the same lock that the reader clears on EOF.
            let mut pending = self.pending.lock()
                .map_err(|_| "The MCP connection is unavailable.".to_string())?;
            if !self.is_alive() {
                return Err(format!("MCP server '{}' is not running.", self.config.name));
            }
            pending.insert(id, sender);
        }
        let message = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        if let Err(err) = self.write_message(&message) {
            if let Ok(mut map) = self.pending.lock() {
                map.remove(&id);
            }
            return Err(err);
        }
        match receiver.recv_timeout(timeout) {
            Ok(mut response) => {
                if let Some(error) = response.get("error") {
                    let message = error
                        .get("message")
                        .and_then(|v| v.as_str())
                        .unwrap_or("unknown error");
                    return Err(format!(
                        "MCP server \"{}\" returned an error: {message}",
                        self.config.name
                    ));
                }
                Ok(response["result"].take())
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Ok(mut map) = self.pending.lock() {
                    map.remove(&id);
                }
                Err(format!(
                    "MCP server \"{}\" did not answer \"{method}\" in time.",
                    self.config.name
                ))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(format!(
                "MCP server \"{}\" closed its output unexpectedly.",
                self.config.name
            )),
        }
    }

    pub fn call_tool(&self, tool: &str, arguments: Value) -> Result<String, String> {
        let result = self.request(
            "tools/call",
            json!({ "name": tool, "arguments": arguments }),
            Duration::from_secs(120),
        )?;
        let is_error = result
            .get("isError")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let mut parts: Vec<String> = Vec::new();
        if let Some(content) = result.get("content").and_then(|v| v.as_array()) {
            for item in content {
                match item.get("type").and_then(|v| v.as_str()) {
                    Some("text") => {
                        if let Some(text) = item.get("text").and_then(|v| v.as_str()) {
                            parts.push(text.to_string());
                        }
                    }
                    Some("image") => parts.push("[image content omitted]".into()),
                    Some("audio") => parts.push("[audio content omitted]".into()),
                    Some("resource") => {
                        if let Some(text) = item.pointer("/resource/text").and_then(|v| v.as_str()) {
                            parts.push(text.to_string());
                        } else if let Some(uri) = item.pointer("/resource/uri").and_then(|v| v.as_str()) {
                            parts.push(format!("[resource: {uri}]"));
                        }
                    }
                    Some("resource_link") => {
                        if let Some(uri) = item.get("uri").and_then(|v| v.as_str()) {
                            parts.push(format!("[resource link: {uri}]"));
                        }
                    }
                    _ => {}
                }
            }
        }
        if parts.is_empty() {
            let compact = serde_json::to_string(&result).unwrap_or_default();
            parts.push(compact);
        }
        let mut text = parts.join("\n");
        if text.chars().count() > 12_000 {
            text = text.chars().take(12_000).collect::<String>() + "\n…[truncated]";
        }
        if is_error {
            return Err(if text.trim().is_empty() {
                "The MCP tool reported an error.".into()
            } else {
                text
            });
        }
        Ok(text)
    }
}

impl Drop for McpClient {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::SeqCst);
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[derive(Clone)]
pub struct McpCatalogTool {
    pub server_id: String,
    pub server_name: String,
    pub tool: McpToolInfo,
}

pub struct McpManager {
    config_path: PathBuf,
    clients: Mutex<HashMap<String, Arc<McpClient>>>,
    errors: Mutex<HashMap<String, String>>,
}

impl McpManager {
    pub fn new(config_path: PathBuf) -> Self {
        Self {
            config_path,
            clients: Mutex::new(HashMap::new()),
            errors: Mutex::new(HashMap::new()),
        }
    }

    pub fn load_configs(&self) -> Result<Vec<McpServerConfig>, String> {
        if !self.config_path.exists() {
            return Ok(Vec::new());
        }
        let bytes = fs::read(&self.config_path).map_err(|e| e.to_string())?;
        if bytes.iter().all(|b| b.is_ascii_whitespace()) {
            return Ok(Vec::new());
        }
        let mut configs: Vec<McpServerConfig> = serde_json::from_slice(&bytes)
            .map_err(|e| format!("mcp.json is not valid: {e}"))?;
        for config in &mut configs {
            if config.id.trim().is_empty() {
                config.id = Uuid::new_v4().to_string();
            }
        }
        Ok(configs)
    }

    fn save_configs(&self, configs: &[McpServerConfig]) -> Result<(), String> {
        if let Some(parent) = self.config_path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let serialized = serde_json::to_vec_pretty(configs).map_err(|e| e.to_string())?;
        fs::write(&self.config_path, serialized).map_err(|e| e.to_string())
    }

    fn take_client(&self, id: &str) -> Option<Arc<McpClient>> {
        self.clients.lock().ok().and_then(|mut map| map.remove(id))
    }

    /// Starts (or reuses) a connection to one configured server.
    pub fn connect(&self, config: &McpServerConfig) -> Result<Arc<McpClient>, String> {
        if let Some(existing) = self
            .clients
            .lock()
            .ok()
            .and_then(|map| map.get(&config.id).cloned())
        {
            if existing.is_alive()
                && existing.config.command == config.command
                && existing.config.args == config.args
            {
                return Ok(existing);
            }
            self.take_client(&config.id);
        }
        match McpClient::start(config) {
            Ok(client) => {
                let client = Arc::new(client);
                if let Ok(mut map) = self.clients.lock() {
                    map.insert(config.id.clone(), client.clone());
                }
                if let Ok(mut errors) = self.errors.lock() {
                    errors.remove(&config.id);
                }
                Ok(client)
            }
            Err(err) => {
                if let Ok(mut errors) = self.errors.lock() {
                    errors.insert(config.id.clone(), err.clone());
                }
                Err(err)
            }
        }
    }

    pub fn views(&self) -> Vec<McpServerView> {
        let configs = self.load_configs().unwrap_or_default();
        let clients = self.clients.lock().ok();
        let errors = self.errors.lock().ok();
        configs
            .into_iter()
            .map(|config| {
                let client = clients
                    .as_ref()
                    .and_then(|map| map.get(&config.id).cloned())
                    .filter(|client| client.is_alive());
                let error = errors
                    .as_ref()
                    .and_then(|map| map.get(&config.id).cloned());
                let (status, tools) = match (&client, config.enabled) {
                    (Some(client), _) => (
                        "connected".to_string(),
                        client
                            .tools
                            .iter()
                            .map(|tool| McpToolView {
                                name: tool.name.clone(),
                                description: tool.description.clone(),
                                read_only: tool.read_only,
                            })
                            .collect(),
                    ),
                    (None, false) => ("disabled".to_string(), Vec::new()),
                    (None, true) if error.is_some() => ("error".to_string(), Vec::new()),
                    (None, true) => ("idle".to_string(), Vec::new()),
                };
                let error = if status == "error" { error } else { None };
                McpServerView {
                    id: config.id,
                    name: config.name,
                    command: config.command,
                    args: config.args,
                    enabled: config.enabled,
                    status,
                    error,
                    tools,
                }
            })
            .collect()
    }

    /// Creates or updates a server and tries to connect when it is enabled.
    pub fn save_server(
        &self,
        id: Option<String>,
        name: &str,
        command: &str,
        args: Vec<String>,
        enabled: bool,
    ) -> Result<Vec<McpServerView>, String> {
        let name = name.trim();
        let command = command.trim();
        if name.is_empty() {
            return Err("Give the MCP server a name.".into());
        }
        if command.is_empty() {
            return Err("Enter the command that starts the MCP server.".into());
        }
        if command.chars().count() > 260 || name.chars().count() > 80 {
            return Err("The server name or command is too long.".into());
        }
        if args.len() > 40 {
            return Err("Too many server arguments (limit 40).".into());
        }
        let mut configs = self.load_configs()?;
        let target_id = match id {
            Some(existing) if !existing.trim().is_empty() => {
                self.take_client(&existing);
                if let Ok(mut errors) = self.errors.lock() {
                    errors.remove(&existing);
                }
                existing
            }
            _ => Uuid::new_v4().to_string(),
        };
        let config = McpServerConfig {
            id: target_id.clone(),
            name: name.to_string(),
            command: command.to_string(),
            args,
            enabled,
        };
        if let Some(slot) = configs.iter_mut().find(|item| item.id == target_id) {
            *slot = config.clone();
        } else {
            configs.push(config.clone());
        }
        self.save_configs(&configs)?;
        if enabled {
            // Connection errors are recorded by `connect` and surfaced in the view.
            let _ = self.connect(&config);
        } else if let Ok(mut errors) = self.errors.lock() {
            errors.remove(&target_id);
        }
        Ok(self.views())
    }

    pub fn remove_server(&self, id: &str) -> Result<Vec<McpServerView>, String> {
        self.take_client(id);
        if let Ok(mut errors) = self.errors.lock() {
            errors.remove(id);
        }
        let mut configs = self.load_configs()?;
        configs.retain(|item| item.id != id);
        self.save_configs(&configs)?;
        Ok(self.views())
    }

    pub fn refresh_server(&self, id: &str) -> Result<Vec<McpServerView>, String> {
        self.take_client(id);
        if let Ok(mut errors) = self.errors.lock() {
            errors.remove(id);
        }
        if let Some(config) = self.load_configs()?.into_iter().find(|item| item.id == id) {
            if config.enabled {
                let _ = self.connect(&config);
            }
        }
        Ok(self.views())
    }

    /// Connects every enabled server that has not been tried yet. Called before
    /// an agent task starts so freshly enabled servers become available.
    pub fn ensure_enabled_connected(&self) {
        let Ok(configs) = self.load_configs() else {
            return;
        };
        for config in configs.into_iter().filter(|item| item.enabled) {
            let already = self
                .clients
                .lock()
                .ok()
                .map(|map| map.contains_key(&config.id))
                .unwrap_or(false);
            let failed = self
                .errors
                .lock()
                .ok()
                .map(|map| map.contains_key(&config.id))
                .unwrap_or(false);
            if !already && !failed {
                let _ = self.connect(&config);
            }
        }
    }

    pub fn catalog(&self) -> Vec<McpCatalogTool> {
        let Ok(clients) = self.clients.lock() else {
            return Vec::new();
        };
        let mut tools = Vec::new();
        for client in clients.values() {
            if !client.is_alive() {
                continue;
            }
            for tool in &client.tools {
                tools.push(McpCatalogTool {
                    server_id: client.config.id.clone(),
                    server_name: client.config.name.clone(),
                    tool: tool.clone(),
                });
            }
        }
        tools
    }

    pub fn call_tool(&self, server_id: &str, tool: &str, arguments: Value) -> Result<String, String> {
        let client = self
            .clients
            .lock()
            .ok()
            .and_then(|map| map.get(server_id).cloned())
            .ok_or_else(|| "That MCP server is not connected.".to_string())?;
        client.call_tool(tool, arguments)
    }
}

/// Splits an argument string like `-y "@scope/server" --flag=1` into argv.
pub fn parse_args(input: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut has_token = false;
    let mut quote: Option<char> = None;
    let mut chars = input.chars().peekable();
    while let Some(character) = chars.next() {
        match quote {
            Some(active) => {
                if character == active {
                    quote = None;
                } else if character == '\\' && active == '"' {
                    // Only \" and \\ are escapes inside double quotes; other
                    // backslashes (Windows paths) are kept verbatim.
                    match chars.peek() {
                        Some(&'"') | Some(&'\\') => {
                            if let Some(next) = chars.next() {
                                current.push(next);
                            }
                        }
                        _ => current.push('\\'),
                    }
                } else {
                    current.push(character);
                }
            }
            None => match character {
                '"' | '\'' => {
                    quote = Some(character);
                    has_token = true;
                }
                '\\' => {
                    // Outside quotes backslashes are literal so paths such as
                    // C:\Users\me survive intact.
                    current.push('\\');
                    has_token = true;
                }
                c if c.is_whitespace() => {
                    if has_token {
                        args.push(std::mem::take(&mut current));
                        has_token = false;
                    }
                }
                other => {
                    current.push(other);
                    has_token = true;
                }
            },
        }
    }
    if has_token {
        args.push(current);
    }
    args
}

#[allow(dead_code)]
pub fn config_path_for(data_dir: &Path) -> PathBuf {
    data_dir.join("mcp.json")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn bounded_frames_reuse_buffer_and_reject_oversized_input() {
        let mut reader = &b"abc\nd\n12345"[..];
        let mut line = String::new();
        assert!(read_frame(&mut reader, &mut line, 4).unwrap());
        assert_eq!(line, "abc\n");
        assert!(read_frame(&mut reader, &mut line, 4).unwrap());
        assert_eq!(line, "d\n");
        let error = read_frame(&mut reader, &mut line, 4).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert!(!read_frame(&mut reader, &mut line, 4).unwrap());
    }

    #[test]
    fn server_requests_cannot_resolve_client_calls() {
        assert_eq!(response_id(&json!({"id":1,"method":"ping"})), None);
        assert_eq!(response_id(&json!({"id":1,"result":null})), Some(1));
        assert_eq!(response_id(&json!({"id":1,"error":{}})), Some(1));
        assert_eq!(response_id(&json!({"id":1,"error":{},"result":{}})), None);
    }

    #[test]
    fn argument_parser_respects_quotes_and_escapes() {
        assert_eq!(
            parse_args(r#"-y "@modelcontextprotocol/server-filesystem" C:\Users\me "My Docs""#),
            vec![
                "-y",
                "@modelcontextprotocol/server-filesystem",
                r"C:\Users\me",
                "My Docs"
            ]
        );
        assert_eq!(
            parse_args(r#"--pattern "a \"quoted\" word" --flag=1"#),
            vec!["--pattern", "a \"quoted\" word", "--flag=1"]
        );
        assert!(parse_args("   ").is_empty());
    }

    #[test]
    fn manager_persists_server_configuration() {
        let dir = std::env::temp_dir().join(format!("rai-mcp-test-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let manager = McpManager::new(dir.join("mcp.json"));
        assert!(manager.views().is_empty());
        let views = manager
            .save_server(None, "Files", "npx", vec!["-y".into(), "server".into()], false)
            .unwrap();
        assert_eq!(views.len(), 1);
        assert_eq!(views[0].status, "disabled");
        assert_eq!(manager.load_configs().unwrap()[0].args.len(), 2);
        let id = views[0].id.clone();
        let views = manager.remove_server(&id).unwrap();
        assert!(views.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    /// Spawns a tiny real stdio MCP server in Python to exercise the full
    /// handshake, tools/list pagination-free path and tools/call flow.
    #[test]
    fn stdio_client_completes_handshake_lists_and_calls_tools() {
        let python = Command::new("python").arg("--version").output();
        if python.is_err() {
            eprintln!("skipping: python is not available");
            return;
        }
        let dir = std::env::temp_dir().join(format!("rai-mcp-server-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let script = dir.join("server.py");
        fs::write(
            &script,
            r#"
import json, sys
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    ident = msg.get("id")
    if ident is None:
        continue
    if method == "initialize":
        result = {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}}, "serverInfo": {"name": "mock", "version": "1.0"}}
    elif method == "tools/list":
        result = {"tools": [
            {"name": "echo", "description": "Echoes text back", "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}}, "annotations": {"readOnlyHint": True}},
            {"name": "fail", "description": "Always fails", "inputSchema": {"type": "object", "properties": {}}}
        ]}
    elif method == "tools/call":
        name = msg["params"]["name"]
        args = msg["params"].get("arguments", {})
        if name == "echo":
            result = {"content": [{"type": "text", "text": "echo: " + str(args.get("text", ""))}], "isError": False}
        else:
            result = {"content": [{"type": "text", "text": "boom"}], "isError": True}
    else:
        result = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": ident, "result": result}) + "\n")
    sys.stdout.flush()
"#,
        )
        .unwrap();
        let manager = McpManager::new(dir.join("mcp.json"));
        let views = manager
            .save_server(
                None,
                "Mock",
                "python",
                vec!["-u".into(), script.to_string_lossy().into_owned()],
                true,
            )
            .unwrap();
        assert_eq!(views[0].status, "connected", "error: {:?}", views[0].error);
        assert_eq!(views[0].tools.len(), 2);
        assert!(views[0].tools[0].read_only);
        assert!(!views[0].tools[1].read_only);

        let catalog = manager.catalog();
        assert_eq!(catalog.len(), 2);
        let started = Instant::now();
        let echoed = manager
            .call_tool(&views[0].id, "echo", json!({ "text": "hello RAI" }))
            .unwrap();
        assert_eq!(echoed, "echo: hello RAI");
        assert!(started.elapsed() < Duration::from_secs(5));
        let failed = manager.call_tool(&views[0].id, "fail", json!({})).unwrap_err();
        assert!(failed.contains("boom"));

        let _ = manager.remove_server(&views[0].id);
        let _ = fs::remove_dir_all(&dir);
    }
}
