mod agent;
mod changes;
mod lines;
mod computer;
mod mcp;
mod uia;
mod chatgpt;

use chrono::Utc;
use futures_util::StreamExt;
use keyring::Entry;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tauri::{Emitter, Manager, State, Window};
use tauri_plugin_opener::OpenerExt;
use uuid::Uuid;

// Process-wide safety and generation flags.
static EMERGENCY_STOP: AtomicBool = AtomicBool::new(false);
static CANCEL_REQUESTED: AtomicBool = AtomicBool::new(false);
static GENERATION_BUSY: AtomicBool = AtomicBool::new(false);

/// Window bounds captured before entering floating overlay mode so the main
/// window returns to the size and position the user left it at.
#[derive(Clone, Copy)]
struct SavedBounds {
    inner_size: tauri::PhysicalSize<u32>,
    outer_position: tauri::PhysicalPosition<i32>,
}

static FLOATING_BOUNDS: Mutex<Option<SavedBounds>> = Mutex::new(None);

const FLOAT_WIDTH: f64 = 300.0;
const FLOAT_HEIGHT: f64 = 180.0;

const KEY_SERVICE: &str = "RAI Desktop";
const MAX_ATTACHMENT_BYTES: u64 = 2_000_000;
const MAX_MEMORY_CHARS: usize = 500;
const STOPPED_MESSAGE: &str = "Generation stopped.";

#[derive(Clone)]
struct AppState {
    data_dir: PathBuf,
            agent: Arc<agent::AgentRuntime>,
}

/// Ensures only one reply is generated at a time and resets the cancel flag
/// for every new generation. Dropping the guard releases the busy flag.
struct GenerationGuard;

impl GenerationGuard {
    fn acquire() -> Result<Self, String> {
        if EMERGENCY_STOP.load(Ordering::SeqCst) {
            return Err("Emergency stop is active. Reset it before continuing.".into());
        }
        if GENERATION_BUSY
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err("RAI is already working on a reply. Wait for it to finish or stop it first.".into());
        }
        CANCEL_REQUESTED.store(false, Ordering::SeqCst);
        Ok(Self)
    }
}

impl Drop for GenerationGuard {
    fn drop(&mut self) {
        GENERATION_BUSY.store(false, Ordering::SeqCst);
    }
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Settings {
    provider: String,
    model: String,
    base_url: String,
    theme: String,
    send_on_enter: bool,
    #[serde(default = "default_language")]
    language: String,
    #[serde(default)]
    auto_speak: bool,
    #[serde(default)]
    wake_mode: bool,
}

fn default_language() -> String {
    "en-IN".into()
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            provider: "gemini".into(),
            model: "gemini-3.5-flash-lite".into(),
            base_url: "https://generativelanguage.googleapis.com/v1beta".into(),
            theme: "dark".into(),
            send_on_enter: true,
            language: default_language(),
            auto_speak: false,
            wake_mode: false,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SettingsView {
    #[serde(flatten)]
    settings: Settings,
    has_api_key: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Conversation {
    id: String,
    title: String,
    updated_at: String,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Message {
    id: String,
    role: String,
    /// Full context sent to the model. For user messages with attachments this
    /// contains the extracted attachment text.
    content: String,
    /// Clean text shown in the UI. Older rows have `None`; fall back to `content`.
    display_content: Option<String>,
    created_at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SendRequest {
    conversation_id: String,
    content: String,
    attachment_context: Option<String>,
    #[serde(default)]
    language: Option<String>,
}

fn settings_path(state: &AppState) -> PathBuf {
    state.data_dir.join("settings.json")
}

fn db_path(state: &AppState) -> PathBuf {
    state.data_dir.join("rai.sqlite3")
}

fn read_settings(state: &AppState) -> Result<Settings, String> {
    let path = settings_path(state);
    if !path.exists() {
        return Ok(Settings::default());
    }
    let data = fs::read(path).map_err(|e| e.to_string())?;
    serde_json::from_slice(&data).map_err(|e| format!("Invalid RAI settings: {e}"))
}

/// Saves a provider API key in Windows Credential Manager under RAI's service.
pub(crate) fn store_api_key(provider: &str, key: &str) -> Result<(), String> {
    let key = key.trim();
    if key.is_empty() {
        return Ok(());
    }
    let specific = format!("{provider}-api-key");
    let entry = Entry::new(KEY_SERVICE, &specific).map_err(|e| e.to_string())?;
    entry.set_password(key).map_err(|e| e.to_string())?;
    Ok(())
}

/// Whether a key is stored for `provider` (specific entry or the shared fallback).
#[tauri::command]
fn has_saved_api_key(provider: String) -> Result<bool, String> {
    let provider = provider.trim().to_ascii_lowercase();
    if provider.is_empty() {
        return Ok(false);
    }
    Ok(api_key_for(&provider)?.is_some())
}

/// Stored API keys are never returned to the frontend; only presence checks.
fn api_key_for(provider: &str) -> Result<Option<String>, String> {
    let specific = format!("{}-api-key", provider);
    if let Ok(entry) = Entry::new(KEY_SERVICE, &specific) {
        if let Ok(value) = entry.get_password() {
            return Ok(Some(value));
        }
    }
    let entry = Entry::new(KEY_SERVICE, "provider-api-key").map_err(|e| e.to_string())?;
    match entry.get_password() {
        Ok(value) => Ok(Some(value)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

fn is_local_endpoint(base_url: &str) -> bool {
    match reqwest::Url::parse(base_url.trim()) {
        Ok(url) => matches!(
            url.host_str(),
            Some("localhost") | Some("127.0.0.1") | Some("[::1]")
        ),
        Err(_) => false,
    }
}

fn provider_needs_key(provider: &str, base_url: &str) -> bool {
    if provider == "ollama" || provider == "lmstudio" {
        return false;
    }
    !is_local_endpoint(base_url)
}

fn open_database(state: &AppState) -> Result<Connection, String> {
    let connection = Connection::open(db_path(state)).map_err(|e| e.to_string())?;
    connection
        .busy_timeout(Duration::from_secs(5))
        .map_err(|e| e.to_string())?;
    // Foreign keys are a per-connection setting in SQLite. Enable them for
    // every connection so conversation deletion cascades to messages.
    connection
        .execute_batch("PRAGMA foreign_keys=ON;")
        .map_err(|e| e.to_string())?;
    Ok(connection)
}

fn initialize_database(state: &AppState) -> Result<(), String> {
    let connection = open_database(state)?;
    connection
        .execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE IF NOT EXISTS conversations (
                id TEXT PRIMARY KEY, title TEXT NOT NULL, updated_at TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS messages (
                id TEXT PRIMARY KEY, conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
                role TEXT NOT NULL CHECK(role IN ('user','assistant','system')),
                content TEXT NOT NULL, display_content TEXT, created_at TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS memories (
                id TEXT PRIMARY KEY, content TEXT NOT NULL, created_at TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_messages_conversation_created
                ON messages(conversation_id, created_at);",
        )
        .map_err(|e| e.to_string())?;

    let has_display_content = {
        let mut statement = connection
            .prepare("PRAGMA table_info(messages)")
            .map_err(|e| e.to_string())?;
        let columns = statement
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(|e| e.to_string())?;
        let mut found = false;
        for column in columns {
            if column.map_err(|e| e.to_string())? == "display_content" {
                found = true;
                break;
            }
        }
        found
    };
    if !has_display_content {
        connection
            .execute("ALTER TABLE messages ADD COLUMN display_content TEXT", [])
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn now() -> String {
    Utc::now().to_rfc3339()
}

#[tauri::command]
fn get_settings(state: State<AppState>) -> Result<SettingsView, String> {
    let settings = read_settings(&state)?;
    let has_api_key = api_key_for(&settings.provider)?.is_some();
    Ok(SettingsView {
        settings,
        has_api_key,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaveSettingsRequest {
    settings: Settings,
    api_key: Option<String>,
}

#[tauri::command]
fn save_settings(request: SaveSettingsRequest, state: State<AppState>) -> Result<(), String> {
    let serialized = serde_json::to_vec_pretty(&request.settings).map_err(|e| e.to_string())?;
    fs::write(settings_path(&state), serialized).map_err(|e| e.to_string())?;
    if let Some(key) = request.api_key {
        if !key.trim().is_empty() {
            store_api_key(&request.settings.provider, &key)?;
        }
    }
    Ok(())
}

#[tauri::command]
fn list_conversations(state: State<AppState>) -> Result<Vec<Conversation>, String> {
    let connection = open_database(&state)?;
    let mut statement = connection
        .prepare("SELECT id, title, updated_at FROM conversations ORDER BY updated_at DESC")
        .map_err(|e| e.to_string())?;
    let conversations = statement
        .query_map([], |row| {
            Ok(Conversation {
                id: row.get(0)?,
                title: row.get(1)?,
                updated_at: row.get(2)?,
            })
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(conversations)
}

#[tauri::command]
fn create_conversation(state: State<AppState>) -> Result<Conversation, String> {
    let conversation = Conversation {
        id: Uuid::new_v4().to_string(),
        title: "New conversation".into(),
        updated_at: now(),
    };
    let connection = open_database(&state)?;
    connection
        .execute(
            "INSERT INTO conversations (id, title, updated_at) VALUES (?1, ?2, ?3)",
            params![conversation.id, conversation.title, conversation.updated_at],
        )
        .map_err(|e| e.to_string())?;
    Ok(conversation)
}

fn messages_for(state: &AppState, conversation_id: &str) -> Result<Vec<Message>, String> {
    let connection = open_database(state)?;
    let mut statement = connection
        .prepare(
            "SELECT id, role, content, display_content, created_at
             FROM messages WHERE conversation_id=?1 ORDER BY created_at, rowid",
        )
        .map_err(|e| e.to_string())?;
    let messages = statement
        .query_map([conversation_id], |row| {
            Ok(Message {
                id: row.get(0)?,
                role: row.get(1)?,
                content: row.get(2)?,
                display_content: row.get(3)?,
                created_at: row.get(4)?,
            })
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(messages)
}

#[tauri::command]
fn get_messages(conversation_id: String, state: State<AppState>) -> Result<Vec<Message>, String> {
    messages_for(&state, &conversation_id)
}

#[tauri::command]
fn delete_conversation(conversation_id: String, state: State<AppState>) -> Result<(), String> {
    open_database(&state)?
        .execute("DELETE FROM conversations WHERE id=?1", [conversation_id])
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenameConversationRequest {
    title: String,
}

fn apply_rename(connection: &Connection, conversation_id: &str, title: &str) -> Result<(), String> {
    let affected = connection
        .execute(
            "UPDATE conversations SET title=?1 WHERE id=?2",
            params![title, conversation_id],
        )
        .map_err(|e| e.to_string())?;
    if affected == 0 {
        return Err(format!("Conversation {} was not found.", conversation_id));
    }
    Ok(())
}

#[tauri::command]
fn rename_conversation(
    conversation_id: String,
    request: RenameConversationRequest,
    state: State<AppState>,
) -> Result<(), String> {
    let title = request.title.trim();
    if title.is_empty() {
        return Err("Conversation title cannot be empty.".into());
    }
    if title.chars().count() > 120 {
        return Err("Conversation title is too long (max 120 characters).".into());
    }
    let connection = open_database(&state)?;
    apply_rename(&connection, &conversation_id, title)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AttachmentRequest {
    path: String,
}

#[tauri::command]
fn read_text_attachment(request: AttachmentRequest) -> Result<String, String> {
    let path = Path::new(&request.path);
    let metadata = fs::metadata(path).map_err(|_| "The selected file is unavailable.".to_string())?;
    if metadata.len() > MAX_ATTACHMENT_BYTES {
        return Err("Attachments are limited to 2 MB of plain text.".into());
    }
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_lowercase();
    if ![
        "txt", "md", "csv", "json", "log", "rs", "py", "ts", "tsx", "js", "jsx", "html", "css",
        "toml", "yaml", "yml", "sql", "xml",
    ]
    .contains(&extension.as_str())
    {
        return Err("RAI currently accepts plain-text and source-code attachments only.".into());
    }
    fs::read_to_string(path).map_err(|_| "The file is not valid UTF-8 text.".into())
}

fn save_message(
    connection: &Connection,
    conversation_id: &str,
    role: &str,
    content: &str,
    display_content: Option<&str>,
) -> Result<(), String> {
    connection
        .execute(
            "INSERT INTO messages (id, conversation_id, role, content, display_content, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                Uuid::new_v4().to_string(),
                conversation_id,
                role,
                content,
                display_content,
                now()
            ],
        )
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn title_for(content: &str) -> String {
    let clean = content.trim();
    let mut title: String = clean.chars().take(64).collect();
    if clean.chars().count() > 64 {
        title.push('—');
    }
    if title.is_empty() {
        "New conversation".into()
    } else {
        title
    }
}

fn touch_conversation(connection: &Connection, conversation_id: &str, prompt: &str) -> Result<(), String> {
    connection
        .execute(
            "UPDATE conversations
             SET title=CASE WHEN title='New conversation' OR title='' THEN ?1 ELSE title END,
                 updated_at=?2
             WHERE id=?3",
            params![title_for(prompt), now(), conversation_id],
        )
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Persists an approved local action exchange (for example opening Notepad)
/// so it stays in conversation history like any other turn.
#[tauri::command]
fn record_local_exchange(
    conversation_id: String,
    user_content: String,
    assistant_content: String,
    state: State<AppState>,
) -> Result<(), String> {
    let user = user_content.trim();
    let assistant = assistant_content.trim();
    if user.is_empty() || assistant.is_empty() {
        return Err("Nothing to save.".into());
    }
    let connection = open_database(&state)?;
    let transaction = connection.unchecked_transaction().map_err(|e| e.to_string())?;
    save_message(&transaction, &conversation_id, "user", user, Some(user))?;
    save_message(&transaction, &conversation_id, "assistant", assistant, None)?;
    touch_conversation(&transaction, &conversation_id, user)?;
    transaction.commit().map_err(|e| e.to_string())?;
    Ok(())
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct StreamEvent {
    conversation_id: String,
    delta: String,
}

fn http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("RAI Desktop/0.2")
        .build()
        .map_err(|e| format!("Could not initialise the HTTP client: {e}"))
}

fn normalize_turns(messages: &[Message]) -> Vec<(String, String)> {
    let mut turns: Vec<(String, String)> = Vec::new();
    for message in messages {
        if message.role != "user" && message.role != "assistant" {
            continue;
        }
        if let Some((role, content)) = turns.last_mut() {
            if role == &message.role {
                content.push_str("\n\n");
                content.push_str(&message.content);
                continue;
            }
        }
        turns.push((message.role.clone(), message.content.clone()));
    }
    // Anthropic expects the first turn to be from the user.
    while turns.first().map(|(role, _)| role == "assistant").unwrap_or(false) {
        turns.remove(0);
    }
    turns
}

fn handle_sse_line<F>(line: &str, on_data: &mut F) -> Result<bool, String>
where
    F: FnMut(&serde_json::Value) -> Result<(), String>,
{
    let Some(data) = line.strip_prefix("data:") else {
        return Ok(false);
    };
    let data = data.trim();
    if data == "[DONE]" {
        return Ok(true);
    }
    if data.is_empty() {
        return Ok(false);
    }
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(data) {
        on_data(&value)?;
    }
    Ok(false)
}

/// Reads an SSE response as bytes and decodes complete lines only, so
/// multi-byte UTF-8 characters split across network chunks are never corrupted.
async fn consume_sse<F>(response: reqwest::Response, mut on_data: F) -> Result<(), String>
where
    F: FnMut(&serde_json::Value) -> Result<(), String>,
{
    let mut stream = response.bytes_stream();
    let mut lines = lines::Lines::default();
    loop {
        if CANCEL_REQUESTED.load(Ordering::SeqCst) {
            return Err(STOPPED_MESSAGE.into());
        }
        // Poll in short slices so Stop takes effect within ~200 ms even when
        // the provider has stalled and is not sending any bytes.
        let next = match tokio::time::timeout(Duration::from_millis(200), stream.next()).await {
            Ok(item) => item,
            Err(_) => continue,
        };
        let Some(chunk) = next else { break };
        let bytes = chunk.map_err(|e| format!("The connection was interrupted: {e}"))?;
        if lines.push(&bytes, |line| handle_sse_line(line, &mut on_data))? {
            return Ok(());
        }
    }
    // Process the final event even when the server omits its newline.
    lines.push(b"\n", |line| handle_sse_line(line, &mut on_data))?;
    if CANCEL_REQUESTED.load(Ordering::SeqCst) {
        return Err(STOPPED_MESSAGE.into());
    }
    Ok(())
}

/// Awaits the provider response while honouring cancellation, so pressing
/// Stop does not have to wait for a slow provider to send headers.
async fn send_with_cancel(
    request: reqwest::RequestBuilder,
) -> Result<reqwest::Response, String> {
    let mut pending = Box::pin(request.send());
    loop {
        if CANCEL_REQUESTED.load(Ordering::SeqCst) {
            return Err(STOPPED_MESSAGE.into());
        }
        match tokio::time::timeout(Duration::from_millis(150), &mut pending).await {
            Ok(result) => {
                return result.map_err(|e| format!("Could not reach the AI provider: {e}"))
            }
            Err(_) => continue,
        }
    }
}

async fn provider_error(mut response: reqwest::Response) -> String {
    let status = response.status();
    let mut preview = Vec::new();
    while preview.len() < 2400 {
        let Ok(Some(chunk)) = response.chunk().await else { break };
        let count = chunk.len().min(2400 - preview.len());
        preview.extend_from_slice(&chunk[..count]);
    }
    let body = String::from_utf8_lossy(&preview);
    let snippet: String = body.trim().chars().take(600).collect();
    if snippet.is_empty() {
        format!("The provider returned HTTP {status}.")
    } else {
        format!("The provider returned HTTP {status}: {snippet}")
    }
}

fn emit_delta(
    window: &Window,
    conversation_id: &str,
    answer: &mut String,
    delta: &str,
) -> Result<(), String> {
    if delta.is_empty() {
        return Ok(());
    }
    answer.push_str(delta);
    window
        .emit(
            "rai://stream",
            StreamEvent {
                conversation_id: conversation_id.into(),
                delta: delta.into(),
            },
        )
        .map_err(|e| e.to_string())
}

async fn stream_openai(
    window: &Window,
    settings: &Settings,
    key: &str,
    conversation_id: &str,
    messages: &[Message],
    system_prompt: Option<&str>,
) -> Result<String, String> {
    let endpoint = format!("{}/chat/completions", settings.base_url.trim_end_matches('/'));
    let mut api_messages: Vec<serde_json::Value> = Vec::new();
    if let Some(system) = system_prompt {
        if !system.trim().is_empty() {
            api_messages.push(serde_json::json!({ "role": "system", "content": system }));
        }
    }
    for message in messages {
        if message.role == "user" || message.role == "assistant" {
            api_messages.push(serde_json::json!({
                "role": message.role, "content": message.content
            }));
        }
    }
    let mut request = http_client()?
        .post(endpoint)
        .json(&serde_json::json!({
            "model": settings.model,
            "messages": api_messages,
            "stream": true
        }));
    if !key.is_empty() {
        request = request.bearer_auth(key);
    }
    let response = send_with_cancel(request).await?;
    if !response.status().is_success() {
        return Err(provider_error(response).await);
    }
    let mut answer = String::new();
    consume_sse(response, |value| {
        if let Some(delta) = value
            .pointer("/choices/0/delta/content")
            .and_then(|v| v.as_str())
        {
            emit_delta(window, conversation_id, &mut answer, delta)?;
        }
        Ok(())
    })
    .await?;
    Ok(answer)
}

async fn stream_chatgpt(
    window: &Window,
    settings: &Settings,
    token: &str,
    conversation_id: &str,
    messages: &[Message],
    system_prompt: Option<&str>,
) -> Result<String, String> {
    let mut input = Vec::new();
    if let Some(system) = system_prompt.filter(|value| !value.trim().is_empty()) {
        input.push(serde_json::json!({ "role": "developer", "content": system }));
    }
    for message in messages {
        if message.role == "user" || message.role == "assistant" {
            input.push(serde_json::json!({ "role": message.role, "content": message.content }));
        }
    }
    let response = send_with_cancel(
        http_client()?
            .post("https://api.openai.com/v1/responses")
            .bearer_auth(token)
            .json(&serde_json::json!({
                "model": settings.model,
                "input": input,
                "store": false,
                "stream": true
            })),
    )
    .await?;
    if !response.status().is_success() {
        return Err(provider_error(response).await);
    }
    let mut answer = String::new();
    consume_sse(response, |value| {
        match value.get("type").and_then(|v| v.as_str()) {
            Some("response.output_text.delta") => {
                if let Some(delta) = value.get("delta").and_then(|v| v.as_str()) {
                    emit_delta(window, conversation_id, &mut answer, delta)?;
                }
            }
            Some("response.failed") => return Err("ChatGPT response failed.".into()),
            _ => {}
        }
        Ok(())
    })
    .await?;
    Ok(answer)
}

async fn stream_anthropic(
    window: &Window,
    settings: &Settings,
    key: &str,
    conversation_id: &str,
    messages: &[Message],
    system_prompt: Option<&str>,
) -> Result<String, String> {
    let base = if settings.base_url.trim().is_empty() {
        "https://api.anthropic.com/v1"
    } else {
        settings.base_url.trim_end_matches('/')
    };
    let endpoint = format!("{base}/messages");
    let api_messages: Vec<serde_json::Value> = normalize_turns(messages)
        .into_iter()
        .map(|(role, content)| serde_json::json!({ "role": role, "content": content }))
        .collect();
    if api_messages.is_empty() {
        return Err("There is no message to send.".into());
    }
    let mut body = serde_json::json!({
        "model": settings.model,
        "max_tokens": 4096,
        "stream": true,
        "messages": api_messages
    });
    if let Some(system) = system_prompt {
        if !system.trim().is_empty() {
            body["system"] = serde_json::json!(system);
        }
    }
    let request = http_client()?
        .post(&endpoint)
        .header("x-api-key", key)
        .header("anthropic-version", "2023-06-01")
        .header("content-type", "application/json")
        .json(&body);
    let response = send_with_cancel(request).await?;
    if !response.status().is_success() {
        return Err(provider_error(response).await);
    }
    let mut answer = String::new();
    consume_sse(response, |value| {
        if value.get("type").and_then(|v| v.as_str()) == Some("content_block_delta") {
            if let Some(delta) = value.pointer("/delta/text").and_then(|v| v.as_str()) {
                emit_delta(window, conversation_id, &mut answer, delta)?;
            }
        }
        Ok(())
    })
    .await?;
    Ok(answer)
}

async fn stream_gemini(
    window: &Window,
    settings: &Settings,
    key: &str,
    conversation_id: &str,
    messages: &[Message],
    system_prompt: Option<&str>,
) -> Result<String, String> {
    let base = if settings.base_url.trim().is_empty() {
        "https://generativelanguage.googleapis.com/v1beta"
    } else {
        settings.base_url.trim_end_matches('/')
    };
    let model = settings.model.trim().trim_start_matches("models/");
    let endpoint = format!("{base}/models/{model}:streamGenerateContent?alt=sse");
    let contents: Vec<serde_json::Value> = normalize_turns(messages)
        .into_iter()
        .map(|(role, content)| {
            serde_json::json!({
                "role": if role == "assistant" { "model" } else { "user" },
                "parts": [{ "text": content }]
            })
        })
        .collect();
    if contents.is_empty() {
        return Err("There is no message to send.".into());
    }
    let mut body = serde_json::json!({ "contents": contents });
    if let Some(system) = system_prompt {
        if !system.trim().is_empty() {
            body["systemInstruction"] = serde_json::json!({ "parts": [{ "text": system }] });
        }
    }
    // The API key travels in a header, never in the URL, so it cannot leak
    // through network error messages or logs.
    let request = http_client()?
        .post(&endpoint)
        .header("x-goog-api-key", key)
        .json(&body);
    let response = send_with_cancel(request).await?;
    if !response.status().is_success() {
        return Err(provider_error(response).await);
    }
    let mut answer = String::new();
    consume_sse(response, |value| {
        if let Some(parts) = value
            .pointer("/candidates/0/content/parts")
            .and_then(|v| v.as_array())
        {
            for part in parts {
                if let Some(delta) = part.get("text").and_then(|v| v.as_str()) {
                    emit_delta(window, conversation_id, &mut answer, delta)?;
                }
            }
        }
        Ok(())
    })
    .await?;
    Ok(answer)
}

fn build_system_prompt(state: &AppState, language: Option<&str>) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Ok(connection) = open_database(state) {
        if let Ok(mut statement) =
            connection.prepare("SELECT content FROM memories ORDER BY created_at DESC LIMIT 8")
        {
            let memories: Vec<String> = statement
                .query_map([], |row| row.get::<_, String>(0))
                .ok()
                .into_iter()
                .flatten()
                .filter_map(Result::ok)
                .collect();
            if !memories.is_empty() {
                parts.push(format!(
                    "Long-term notes the user asked RAI to remember. Use them only when relevant:\n- {}",
                    memories.join("\n- ")
                ));
            }
        }
    }
    if let Some(language) = language {
        let language = language.trim();
        if !language.is_empty() {
            parts.push(format!(
                "Reply in {language} unless the user explicitly asks for another language."
            ));
        }
    }
    parts.join("\n\n")
}

async fn generate_answer(
    window: &Window,
    settings: &Settings,
    key: &str,
    conversation_id: &str,
    messages: &[Message],
    system_prompt: Option<&str>,
) -> Result<String, String> {
    match settings.provider.as_str() {
        "chatgpt" => stream_chatgpt(window, settings, key, conversation_id, messages, system_prompt).await,
        "anthropic" => {
            stream_anthropic(window, settings, key, conversation_id, messages, system_prompt).await
        }
        "gemini" => stream_gemini(window, settings, key, conversation_id, messages, system_prompt).await,
        _ => stream_openai(window, settings, key, conversation_id, messages, system_prompt).await,
    }
}

fn ensure_provider_ready(settings: &Settings, key: &str) -> Result<(), String> {
    if settings.provider == "chatgpt" {
        if key.is_empty() {
            return Err("Sign in with ChatGPT in Settings before sending a message.".into());
        }
        return Ok(());
    }
    if key.is_empty() && provider_needs_key(&settings.provider, &settings.base_url) {
        return Err(
            "Add an API key in Settings before sending a message, or switch to a local model.".into(),
        );
    }
    if settings.model.trim().is_empty() {
        return Err("Choose a model in Settings before sending a message.".into());
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ComputerAction {
    action_type: String,
    x: Option<i32>,
    y: Option<i32>,
    text: Option<String>,
    dry_run: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ComputerActionResult {
    executed: bool,
    dry_run: bool,
    summary: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MemoryItem {
    id: String,
    content: String,
    created_at: String,
}

#[tauri::command]
fn list_memories(state: State<AppState>) -> Result<Vec<MemoryItem>, String> {
    let connection = open_database(&state)?;
    let mut statement = connection
        .prepare("SELECT id, content, created_at FROM memories ORDER BY created_at DESC LIMIT 50")
        .map_err(|e| e.to_string())?;
    let rows = statement
        .query_map([], |row| {
            Ok(MemoryItem {
                id: row.get(0)?,
                content: row.get(1)?,
                created_at: row.get(2)?,
            })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
}

#[tauri::command]
fn save_memory(content: String, state: State<AppState>) -> Result<MemoryItem, String> {
    let clean = content.trim().to_owned();
    if clean.is_empty() {
        return Err("Memory cannot be empty.".into());
    }
    if clean.chars().count() > MAX_MEMORY_CHARS {
        return Err(format!(
            "Memories are limited to {MAX_MEMORY_CHARS} characters."
        ));
    }
    let item = MemoryItem {
        id: Uuid::new_v4().to_string(),
        content: clean,
        created_at: now(),
    };
    let connection = open_database(&state)?;
    connection
        .execute(
            "INSERT INTO memories (id, content, created_at) VALUES (?1, ?2, ?3)",
            params![item.id, item.content, item.created_at],
        )
        .map_err(|e| e.to_string())?;
    Ok(item)
}

#[tauri::command]
fn delete_memory(id: String, state: State<AppState>) -> Result<(), String> {
    let connection = open_database(&state)?;
    connection
        .execute("DELETE FROM memories WHERE id=?1", params![id])
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
fn get_active_window() -> Result<String, String> {
    let active = computer::active_window()?;
    Ok(active.title)
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
struct LocalIntentPreview {
    kind: String,
    label: String,
    detail: String,
    caution: Option<String>,
}

#[derive(Clone, Debug)]
enum LocalIntent {
    Launch {
        target: String,
        label: String,
        caution: Option<String>,
    },
    Search {
        query: String,
    },
    Media {
        action: String,
    },
}

fn parse_local_intent(command: &str) -> Option<LocalIntent> {
    let lower = command.trim().to_lowercase();
    let apps: [(&str, &str, &str, Option<&str>); 13] = [
        ("notepad", "notepad.exe", "Notepad", None),
        ("calculator", "calc.exe", "Calculator", None),
        ("calc", "calc.exe", "Calculator", None),
        ("file explorer", "explorer.exe", "File Explorer", None),
        ("explorer", "explorer.exe", "File Explorer", None),
        ("cmd", "cmd.exe", "Command Prompt", Some("Opens a command-line window. RAI will not type commands into it; you stay in control.")),
        ("powershell", "powershell.exe", "PowerShell", Some("Opens a PowerShell window. RAI will not type commands into it; you stay in control.")),
        ("terminal", "wt.exe", "Windows Terminal", Some("Opens a terminal window. RAI will not type commands into it; you stay in control.")),
        ("chrome", "chrome.exe", "Google Chrome", None),
        ("edge", "msedge.exe", "Microsoft Edge", None),
        ("vs code", "code", "Visual Studio Code", None),
        ("vscode", "code", "Visual Studio Code", None),
        ("settings", "ms-settings:", "Windows Settings", None),
    ];
    for (keyword, target, label, caution) in apps {
        if lower.contains(&format!("open {keyword}")) || lower.contains(&format!("launch {keyword}")) {
            return Some(LocalIntent::Launch {
                target: target.into(),
                label: label.into(),
                caution: caution.map(str::to_owned),
            });
        }
    }
    if let Some(rest) = lower.strip_prefix("search ").or_else(|| lower.strip_prefix("google ")) {
        let query = command.trim()[command.trim().len() - rest.trim().len()..].trim().to_owned();
        if !query.is_empty() {
            return Some(LocalIntent::Search { query });
        }
    }
    if lower.contains("mute volume") || lower == "mute" {
        return Some(LocalIntent::Media { action: "mute".into() });
    }
    if lower.contains("volume up") {
        return Some(LocalIntent::Media { action: "up".into() });
    }
    if lower.contains("volume down") {
        return Some(LocalIntent::Media { action: "down".into() });
    }
    None
}

impl LocalIntent {
    fn preview(&self) -> LocalIntentPreview {
        match self {
            LocalIntent::Launch { label, caution, .. } => LocalIntentPreview {
                kind: "launch".into(),
                label: format!("Open {label}"),
                detail: format!("{label} will open on this PC."),
                caution: caution.clone(),
            },
            LocalIntent::Search { query } => LocalIntentPreview {
                kind: "search".into(),
                label: "Search the web".into(),
                detail: format!("Open your default browser and search Google for \"{query}\"."),
                caution: Some("Your search text is sent to Google in the browser.".into()),
            },
            LocalIntent::Media { action } => {
                let label = match action.as_str() {
                    "mute" => "Mute audio",
                    "up" => "Turn volume up",
                    _ => "Turn volume down",
                };
                LocalIntentPreview {
                    kind: "media".into(),
                    label: label.into(),
                    detail: "Adjust the system volume.".into(),
                    caution: None,
                }
            }
        }
    }
}

fn build_search_url(query: &str) -> Result<String, String> {
    reqwest::Url::parse_with_params("https://www.google.com/search", &[("q", query)])
        .map(|url| url.to_string())
        .map_err(|e| e.to_string())
}

/// Looks up whether a typed command maps to a built-in local action. This is
/// side-effect free: the UI shows an approval card before anything runs.
#[tauri::command]
fn plan_local_intent(command: String) -> Result<LocalIntentPreview, String> {
    parse_local_intent(&command)
        .map(|intent| intent.preview())
        .ok_or_else(|| "NO_LOCAL_INTENT".into())
}

/// Executes a built-in local action only after explicit user approval.
fn approve_local_intent(command: &str, approved: bool) -> Result<LocalIntent, String> {
    if !approved {
        return Err("This action needs your approval before RAI can run it.".into());
    }
    if EMERGENCY_STOP.load(Ordering::SeqCst) {
        return Err("Emergency stop is active. Reset emergency stop before running actions.".into());
    }
    parse_local_intent(command).ok_or_else(|| "That local action is no longer available.".to_string())
}

#[tauri::command]
fn execute_local_intent(
    app: tauri::AppHandle,
    command: String,
    approved: bool,
) -> Result<String, String> {
    let intent = approve_local_intent(&command, approved)?;
    match intent {
        LocalIntent::Launch { target, label, .. } => {
            // Only hard-coded executable names and URIs from parse_local_intent
            // reach this point; user input never becomes part of the command.
            Command::new("cmd")
                .args(["/C", "start", "", &target])
                .spawn()
                .map_err(|e| e.to_string())?;
            Ok(format!("Opened {label}."))
        }
        LocalIntent::Search { query } => {
            let url = build_search_url(&query)?;
            app.opener()
                .open_url(url.as_str(), None::<&str>)
                .map_err(|e| e.to_string())?;
            Ok(format!("Searching Google for {query}."))
        }
        LocalIntent::Media { action } => {
            let key_code = match action.as_str() {
                "mute" => 173,
                "up" => 175,
                _ => 174,
            };
            Command::new("powershell")
                .args([
                    "-NoProfile",
                    "-Command",
                    &format!("(New-Object -ComObject WScript.Shell).SendKeys([char]{key_code})"),
                ])
                .spawn()
                .map_err(|e| e.to_string())?;
            let summary = match action.as_str() {
                "mute" => "Toggled mute.",
                "up" => "Volume increased.",
                _ => "Volume decreased.",
            };
            Ok(summary.into())
        }
    }
}

#[tauri::command]
fn set_floating_mode(window: Window, floating: bool, dismiss: Option<bool>) -> Result<(), String> {
    if floating {
        if let Ok(mut guard) = FLOATING_BOUNDS.lock() {
            if guard.is_none() {
                let inner_size = window.inner_size().map_err(|e| e.to_string())?;
                let outer_position = window.outer_position().map_err(|e| e.to_string())?;
                *guard = Some(SavedBounds {
                    inner_size,
                    outer_position,
                });
            }
        }
        window.set_always_on_top(true).map_err(|e| e.to_string())?;
        window.set_skip_taskbar(true).map_err(|e| e.to_string())?;
        window.set_decorations(false).map_err(|e| e.to_string())?;
        // WebView2 can otherwise paint its default opaque surface over the
        // desktop even though the Tauri window is marked transparent.
        window
            .set_background_color(Some(tauri::window::Color(0, 0, 0, 0)))
            .map_err(|e| e.to_string())?;
        window
            .set_min_size(Some(tauri::Size::Logical(tauri::LogicalSize::new(
                FLOAT_WIDTH,
                FLOAT_HEIGHT,
            ))))
            .map_err(|e| e.to_string())?;
        window
            .set_size(tauri::Size::Logical(tauri::LogicalSize::new(
                FLOAT_WIDTH,
                FLOAT_HEIGHT,
            )))
            .map_err(|e| e.to_string())?;
        // Park the overlay near the top-center of the monitor it came from.
        if let Ok(Some(monitor)) = window.current_monitor() {
            let scale = monitor.scale_factor();
            let monitor_size = monitor.size();
            let monitor_pos = monitor.position();
            let width = (FLOAT_WIDTH * scale).round() as i32;
            let x = monitor_pos.x + ((monitor_size.width as i32 - width) / 2).max(0);
            let y = monitor_pos.y + (28.0 * scale).round() as i32;
            let _ = window.set_position(tauri::PhysicalPosition::new(x, y));
        }
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    } else {
        let saved = FLOATING_BOUNDS.lock().ok().and_then(|mut guard| guard.take());
        window.set_always_on_top(false).map_err(|e| e.to_string())?;
        window.set_skip_taskbar(false).map_err(|e| e.to_string())?;
        if let Some(saved) = saved {
            window
                .set_size(tauri::Size::Physical(saved.inner_size))
                .map_err(|e| e.to_string())?;
            window
                .set_position(tauri::Position::Physical(saved.outer_position))
                .map_err(|e| e.to_string())?;
        } else {
            window
                .set_size(tauri::Size::Logical(tauri::LogicalSize::new(1240.0, 800.0)))
                .map_err(|e| e.to_string())?;
        }
        window
            .set_min_size(Some(tauri::Size::Logical(tauri::LogicalSize::new(920.0, 620.0))))
            .map_err(|e| e.to_string())?;
        if dismiss.unwrap_or(false) {
            let _ = window.hide();
        } else {
            let _ = window.show();
            let _ = window.unminimize();
            let _ = window.set_focus();
        }
    }
    Ok(())
}

#[tauri::command]
fn show_window(window: Window) -> Result<(), String> {
    let _ = window.show();
    let _ = window.unminimize();
    let _ = window.set_focus();
    Ok(())
}

#[tauri::command]
fn trigger_emergency_stop() -> bool {
    EMERGENCY_STOP.store(true, Ordering::SeqCst);
    CANCEL_REQUESTED.store(true, Ordering::SeqCst);
    true
}

#[tauri::command]
fn reset_emergency_stop() -> bool {
    EMERGENCY_STOP.store(false, Ordering::SeqCst);
    CANCEL_REQUESTED.store(false, Ordering::SeqCst);
    false
}

#[tauri::command]
fn cancel_generation() -> bool {
    CANCEL_REQUESTED.store(true, Ordering::SeqCst);
    GENERATION_BUSY.load(Ordering::SeqCst)
}

#[tauri::command]
fn capture_screen() -> Result<String, String> {
    use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
    let capture = computer::capture_screen(computer::AGENT_SCREENSHOT_MAX_WIDTH)?;
    Ok(BASE64.encode(&capture.png))
}

fn pointer_coordinates(action: &ComputerAction) -> Result<(i32, i32), String> {
    let x = action.x.ok_or_else(|| "Pointer actions need an x coordinate.".to_string())?;
    let y = action.y.ok_or_else(|| "Pointer actions need a y coordinate.".to_string())?;
    if !(0..=100_000).contains(&x) || !(0..=100_000).contains(&y) {
        return Err("Pointer coordinates are out of range.".into());
    }
    Ok((x, y))
}

fn escape_send_keys(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '+' | '^' | '%' | '~' | '(' | ')' | '{' | '}' | '[' | ']' => {
                escaped.push('{');
                escaped.push(character);
                escaped.push('}');
            }
            '\n' => escaped.push_str("{ENTER}"),
            '\r' => {}
            '\t' => escaped.push_str("{TAB}"),
            other => escaped.push(other),
        }
    }
    escaped
}

#[tauri::command]
fn execute_computer_action(action: ComputerAction) -> Result<ComputerActionResult, String> {
    if EMERGENCY_STOP.load(Ordering::SeqCst) {
        return Err("Emergency stop is active. Reset emergency stop before running computer actions.".into());
    }
    let summary = match action.action_type.as_str() {
        "click" | "double_click" | "right_click" | "move" => {
            let (x, y) = pointer_coordinates(&action)?;
            let verb = match action.action_type.as_str() {
                "click" => "Left-click",
                "double_click" => "Double-click",
                "right_click" => "Right-click",
                _ => "Move cursor",
            };
            format!("{verb} at ({x}, {y})")
        }
        "type_text" => {
            let text = action.text.as_deref().unwrap_or("");
            if text.is_empty() {
                return Err("There is no text to type.".into());
            }
            if text.chars().count() > 10_000 {
                return Err("Typed text is limited to 10,000 characters.".into());
            }
            format!("Type text ({} chars)", text.chars().count())
        }
        other => return Err(format!("Unsupported action type: {other}")),
    };
    if action.dry_run {
        return Ok(ComputerActionResult {
            executed: false,
            dry_run: true,
            summary: format!("[DRY RUN] {summary}"),
        });
    }
    let (x, y) = (action.x.unwrap_or(0), action.y.unwrap_or(0));
    let ps_script = match action.action_type.as_str() {
        "click" | "double_click" | "right_click" | "move" => {
            let click_calls = match action.action_type.as_str() {
                "click" => "[Win32]::mouse_event(0x02, 0, 0, 0, 0); [Win32]::mouse_event(0x04, 0, 0, 0, 0);",
                "double_click" => "[Win32]::mouse_event(0x02, 0, 0, 0, 0); [Win32]::mouse_event(0x04, 0, 0, 0, 0); Start-Sleep -Milliseconds 60; [Win32]::mouse_event(0x02, 0, 0, 0, 0); [Win32]::mouse_event(0x04, 0, 0, 0, 0);",
                "right_click" => "[Win32]::mouse_event(0x08, 0, 0, 0, 0); [Win32]::mouse_event(0x10, 0, 0, 0, 0);",
                _ => "",
            };
            format!(
                "Add-Type -TypeDefinition 'using System; using System.Runtime.InteropServices; public class Win32 {{ [DllImport(\"user32.dll\")] public static extern bool SetCursorPos(int X, int Y); [DllImport(\"user32.dll\")] public static extern void mouse_event(int dwFlags, int dx, int dy, int cButtons, int dwExtraInfo); }}'; \
                 [Win32]::SetCursorPos({x}, {y}) | Out-Null; {click_calls}"
            )
        }
        "type_text" => {
            let escaped = escape_send_keys(action.text.as_deref().unwrap_or("")).replace('\'', "''");
            format!("Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.SendKeys]::SendWait('{escaped}')")
        }
        _ => unreachable!(),
    };
    let output = Command::new("powershell")
        .args(["-NoProfile", "-Command", &ps_script])
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    Ok(ComputerActionResult {
        executed: true,
        dry_run: false,
        summary,
    })
}

#[tauri::command]
fn open_external_url(app: tauri::AppHandle, url: String) -> Result<(), String> {
    let parsed = reqwest::Url::parse(url.trim()).map_err(|_| "That link is not valid.".to_string())?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Err("Only http and https links can be opened.".into());
    }
    app.opener()
        .open_url(parsed.as_str(), None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn send_message(
    request: SendRequest,
    window: Window,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let _guard = GenerationGuard::acquire()?;
    let settings = read_settings(&state)?;
    let key = if settings.provider == "chatgpt" {
        chatgpt::access_token_async().await?.unwrap_or_default()
    } else {
        api_key_for(&settings.provider)?.unwrap_or_default()
    };
    ensure_provider_ready(&settings, &key)?;
    let clean = request.content.trim();
    if clean.is_empty() {
        return Err("Write a message first.".into());
    }
    let full_prompt = match request.attachment_context.as_deref().map(str::trim) {
        Some(text) if !text.is_empty() => format!("{clean}\n\nAttached text:\n```text\n{text}\n```"),
        _ => clean.to_owned(),
    };
    let connection = open_database(&state)?;
    save_message(&connection, &request.conversation_id, "user", &full_prompt, Some(clean))?;
    touch_conversation(&connection, &request.conversation_id, clean)?;
    drop(connection);

    let messages = messages_for(&state, &request.conversation_id)?;
    let system_prompt = build_system_prompt(&state, request.language.as_deref().or(Some(&settings.language)));
    let answer = generate_answer(
        &window,
        &settings,
        &key,
        &request.conversation_id,
        &messages,
        Some(&system_prompt),
    )
    .await?;
    if answer.trim().is_empty() {
        return Err("The provider completed without returning text.".into());
    }
    let connection = open_database(&state)?;
    save_message(&connection, &request.conversation_id, "assistant", &answer, None)?;
    connection
        .execute(
            "UPDATE conversations SET updated_at=?1 WHERE id=?2",
            params![now(), request.conversation_id],
        )
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Re-asks the model for the last turn. Replaces the previous assistant reply
/// only after a new reply has fully arrived, or retries when the last turn is a
/// user message whose request failed.
#[tauri::command]
async fn regenerate_reply(
    conversation_id: String,
    language: Option<String>,
    window: Window,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let _guard = GenerationGuard::acquire()?;
    let settings = read_settings(&state)?;
    let key = if settings.provider == "chatgpt" {
        chatgpt::access_token_async().await?.unwrap_or_default()
    } else {
        api_key_for(&settings.provider)?.unwrap_or_default()
    };
    ensure_provider_ready(&settings, &key)?;
    let mut messages = messages_for(&state, &conversation_id)?;
    let previous_assistant_id = match messages.last() {
        Some(message) if message.role == "assistant" => Some(message.id.clone()),
        _ => None,
    };
    if let Some(id) = &previous_assistant_id {
        messages.retain(|message| &message.id != id);
    }
    if !messages.iter().any(|message| message.role == "user") {
        return Err("There is nothing to regenerate yet.".into());
    }
    let system_prompt = build_system_prompt(&state, language.as_deref().or(Some(&settings.language)));
    let answer = generate_answer(
        &window,
        &settings,
        &key,
        &conversation_id,
        &messages,
        Some(&system_prompt),
    )
    .await?;
    if answer.trim().is_empty() {
        return Err("The provider completed without returning text.".into());
    }
    let connection = open_database(&state)?;
    let transaction = connection.unchecked_transaction().map_err(|e| e.to_string())?;
    if let Some(id) = previous_assistant_id {
        transaction
            .execute("DELETE FROM messages WHERE id=?1", params![id])
            .map_err(|e| e.to_string())?;
    }
    save_message(&transaction, &conversation_id, "assistant", &answer, None)?;
    transaction
        .execute(
            "UPDATE conversations SET updated_at=?1 WHERE id=?2",
            params![now(), conversation_id],
        )
        .map_err(|e| e.to_string())?;
    transaction.commit().map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(windows)]
mod hotkey {
    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct Msg {
        hwnd: isize,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        pt: Point,
        private: u32,
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterHotKey(hwnd: isize, id: i32, modifiers: u32, vk: u32) -> i32;
        fn UnregisterHotKey(hwnd: isize, id: i32) -> i32;
        fn GetMessageW(msg: *mut Msg, hwnd: isize, min: u32, max: u32) -> i32;
    }

    const WM_HOTKEY: u32 = 0x0312;
    const MOD_ALT: u32 = 0x0001;
    const MOD_CONTROL: u32 = 0x0002;
    const MOD_SHIFT: u32 = 0x0004;
    const MOD_NOREPEAT: u32 = 0x4000;
    const VK_SPACE: u32 = 0x20;

    /// Registers a system-wide shortcut on a dedicated message-loop thread.
    /// Returns the shortcut label that was actually registered (empty if none).
    pub fn spawn<F: Fn() + Send + 'static>(on_press: F) -> String {
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || {
            let candidates: [(&str, u32); 3] = [
                ("Ctrl+Shift+Space", MOD_CONTROL | MOD_SHIFT),
                ("Ctrl+Alt+Space", MOD_CONTROL | MOD_ALT),
                ("Ctrl+Shift+Alt+Space", MOD_CONTROL | MOD_SHIFT | MOD_ALT),
            ];
            let mut registered = String::new();
            for (label, modifiers) in candidates {
                let ok = unsafe { RegisterHotKey(0, 1, modifiers | MOD_NOREPEAT, VK_SPACE) } != 0;
                if ok {
                    registered = label.to_string();
                    break;
                }
            }
            let _ = tx.send(registered.clone());
            if registered.is_empty() {
                return;
            }
            let mut msg: Msg = unsafe { std::mem::zeroed() };
            loop {
                let r = unsafe { GetMessageW(&mut msg, 0, 0, 0) };
                if r <= 0 {
                    break;
                }
                if msg.message == WM_HOTKEY {
                    on_press();
                }
            }
            unsafe {
                UnregisterHotKey(0, 1);
            }
        });
        rx.recv_timeout(std::time::Duration::from_millis(800))
            .unwrap_or_default()
    }
}

#[cfg(not(windows))]
mod hotkey {
    pub fn spawn<F: Fn() + Send + 'static>(_on_press: F) -> String {
        String::new()
    }
}

// Label of the system-wide shortcut that was successfully registered.
struct HotkeyLabel(String);

#[tauri::command]
fn get_hotkey(state: State<'_, HotkeyLabel>) -> String {
    state.0.clone()
}

pub fn run() {
    computer::init_process();
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let data_dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
            fs::create_dir_all(&data_dir).map_err(|e| e.to_string())?;
            let agent = agent::AgentRuntime::new(data_dir.clone())?;
            let state = AppState { data_dir, agent };
            initialize_database(&state).map_err(|e| e.to_string())?;
            app.manage(state);
            // The floating overlay is drawn entirely by the webview; strip any
            // legacy DWM blur from the main window so Windows never blurs the
            // desktop behind it.
            #[cfg(windows)]
            if let Some(window) = app.get_webview_window("main") {
                if let Ok(hwnd) = window.hwnd() {
                    computer::disable_window_blur(hwnd.0 as isize);
                }
                let decoder = png::Decoder::new(std::io::Cursor::new(include_bytes!("../icons/icon.png").as_slice()));
                if let Ok(mut reader) = decoder.read_info() {
                    let mut buf = vec![0; reader.output_buffer_size().unwrap_or(0)];
                    if let Ok(info) = reader.next_frame(&mut buf) {
                        buf.truncate(info.buffer_size());
                        let _ = window.set_icon(tauri::image::Image::new_owned(buf, info.width, info.height));
                    }
                }
            }
            let handle = app.handle().clone();
            let label = hotkey::spawn(move || {
                let _ = handle.emit("rai://hotkey", ());
            });
            app.manage(HotkeyLabel(label));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_settings,
            save_settings,
            list_conversations,
            create_conversation,
            get_messages,
            delete_conversation,
            rename_conversation,
            read_text_attachment,
            send_message,
            regenerate_reply,
            cancel_generation,
            record_local_exchange,
            plan_local_intent,
            execute_local_intent,
            capture_screen,
            execute_computer_action,
            trigger_emergency_stop,
            reset_emergency_stop,
            show_window,
            list_memories,
            save_memory,
            delete_memory,
            get_active_window,
            set_floating_mode,
            open_external_url,
            get_hotkey,
            agent::start_agent_task,
            agent::respond_agent_approval,
            agent::cancel_agent_task,
            agent::list_agent_tasks,
            agent::get_agent_task,
            agent::delete_agent_task,
            agent::clear_agent_tasks,
            agent::list_audit_log,
            agent::get_agent_settings,
            agent::save_agent_settings,
            agent::mcp_list_servers,
            agent::mcp_save_server,
            agent::mcp_remove_server,
            agent::mcp_refresh_server,
            agent::mcp_call_tool,
            has_saved_api_key
            ,agent::steer_agent_task
            ,agent::export_agent_task
            ,chatgpt::chatgpt_status
             ,chatgpt::chatgpt_login
             ,chatgpt::chatgpt_logout
        ])
        .run(tauri::generate_context!())
        .expect("error while running RAI");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_state() -> AppState {
        let path = std::env::temp_dir().join(format!("rai-test-{}", Uuid::new_v4()));
        fs::create_dir_all(&path).unwrap();
        let agent = agent::AgentRuntime::new(path.clone()).unwrap();
        let state = AppState {
            data_dir: path,
            agent,
        };
        initialize_database(&state).unwrap();
        state
    }

    #[test]
    fn conversation_messages_round_trip_in_local_sqlite() {
        let state = test_state();
        let conversation_id = Uuid::new_v4().to_string();
        {
            let connection = open_database(&state).unwrap();
            connection
                .execute(
                    "INSERT INTO conversations (id, title, updated_at) VALUES (?1, ?2, ?3)",
                    params![conversation_id, "Test", now()],
                )
                .unwrap();
            save_message(
                &connection,
                &conversation_id,
                "user",
                "Hello RAI",
                Some("Hello RAI"),
            )
            .unwrap();
        }

        let messages = messages_for(&state, &conversation_id).unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].content, "Hello RAI");
        assert_eq!(messages[0].display_content.as_deref(), Some("Hello RAI"));
        drop(messages);
        fs::remove_dir_all(state.data_dir).unwrap();
    }

    #[test]
    fn renaming_conversation_updates_title() {
        let state = test_state();
        let conversation_id = Uuid::new_v4().to_string();
        {
            let connection = open_database(&state).unwrap();
            connection
                .execute(
                    "INSERT INTO conversations (id, title, updated_at) VALUES (?1, ?2, ?3)",
                    params![conversation_id, "Old title", now()],
                )
                .unwrap();
        }
        let connection = open_database(&state).unwrap();
        apply_rename(&connection, &conversation_id, "New title").unwrap();
        let mut statement = connection
            .prepare("SELECT title FROM conversations WHERE id=?1")
            .unwrap();
        let mut rows = statement
            .query_map([conversation_id.as_str()], |row| row.get::<_, String>(0))
            .unwrap();
        let title = rows
            .next()
            .unwrap()
            .unwrap();
        assert_eq!(title, "New title");
        drop(rows);
        drop(statement);
        let unknown = apply_rename(&connection, "missing-id", "Nope");
        assert!(unknown.is_err());
        drop(connection);
        fs::remove_dir_all(state.data_dir).unwrap();
    }

    #[test]
    fn deleting_conversation_cascades_to_messages() {
        let state = test_state();
        let conversation_id = Uuid::new_v4().to_string();
        {
            let connection = open_database(&state).unwrap();
            connection
                .execute(
                    "INSERT INTO conversations (id, title, updated_at) VALUES (?1, ?2, ?3)",
                    params![conversation_id, "Delete me", now()],
                )
                .unwrap();
            save_message(&connection, &conversation_id, "user", "Hello", None).unwrap();
            connection
                .execute("DELETE FROM conversations WHERE id=?1", params![conversation_id])
                .unwrap();
        }
        let count: i64 = open_database(&state)
            .unwrap()
            .query_row("SELECT COUNT(*) FROM messages", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);
        fs::remove_dir_all(state.data_dir).unwrap();
    }

    #[test]
    fn attachment_reader_rejects_non_text_extensions() {
        let state = test_state();
        let file = state.data_dir.join("unsafe.exe");
        fs::write(&file, "not an executable").unwrap();
        let error = read_text_attachment(AttachmentRequest {
            path: file.to_string_lossy().into_owned(),
        })
        .unwrap_err();
        assert!(error.contains("plain-text"));
        fs::remove_dir_all(state.data_dir).unwrap();
    }

    #[test]
    fn local_intents_are_parsed_without_side_effects() {
        let notepad = parse_local_intent("Open Notepad").expect("notepad intent");
        assert_eq!(notepad.preview().kind, "launch");
        assert!(notepad.preview().label.contains("Notepad"));

        let search = parse_local_intent("search rust ownership & lifetimes").expect("search intent");
        match search {
            LocalIntent::Search { query } => {
                assert_eq!(query, "rust ownership & lifetimes");
                let url = build_search_url(&query).unwrap();
                assert!(url.starts_with("https://www.google.com/search?q="));
                assert!(url.contains("%26"));
                assert!(!url.contains(" & "));
            }
            _ => panic!("expected search intent"),
        }
        assert!(parse_local_intent("write me a poem").is_none());
    }

    #[test]
    fn local_intent_execution_requires_approval() {
        let error = approve_local_intent("open notepad", false).unwrap_err();
        assert!(error.contains("approval"));
        assert!(approve_local_intent("write me a poem", true).is_err());
    }

    #[test]
    fn normalized_turns_merge_consecutive_roles() {
        let messages = vec![
            Message {
                id: "1".into(),
                role: "assistant".into(),
                content: "orphan".into(),
                display_content: None,
                created_at: now(),
            },
            Message {
                id: "2".into(),
                role: "user".into(),
                content: "first".into(),
                display_content: None,
                created_at: now(),
            },
            Message {
                id: "3".into(),
                role: "user".into(),
                content: "second".into(),
                display_content: None,
                created_at: now(),
            },
        ];
        let turns = normalize_turns(&messages);
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].0, "user");
        assert_eq!(turns[0].1, "first\n\nsecond");
    }

    #[test]
    fn saved_model_survives_reload() {
        let state = test_state();
        let mut settings = Settings::default();
        settings.provider = "openai".into();
        settings.model = "meta/llama-3.3-70b-instruct".into();
        fs::write(settings_path(&state), serde_json::to_vec(&settings).unwrap()).unwrap();
        let saved = read_settings(&state).unwrap();
        assert_eq!(saved.provider, settings.provider);
        assert_eq!(saved.model, settings.model);
    }

    #[test]
    fn local_endpoints_do_not_require_api_keys() {
        assert!(is_local_endpoint("http://[::1]:8000/v1"));
        assert!(!is_local_endpoint("http://0.0.0.0"));
        assert!(!provider_needs_key("ollama", "http://127.0.0.1:11434/v1"));
        assert!(!provider_needs_key("lmstudio", "http://localhost:1234/v1"));
        assert!(!provider_needs_key("openai", "http://127.0.0.1:8000/v1"));
        assert!(provider_needs_key("gemini", "https://generativelanguage.googleapis.com/v1beta"));
    }

    #[test]
    fn emergency_stop_blocks_computer_actions_until_reset() {
        assert!(trigger_emergency_stop());
        let result = execute_computer_action(ComputerAction {
            action_type: "move".into(),
            x: Some(100),
            y: Some(100),
            text: None,
            dry_run: true,
        });
        assert!(result.is_err());
        assert!(!reset_emergency_stop());
        let result = execute_computer_action(ComputerAction {
            action_type: "move".into(),
            x: Some(100),
            y: Some(100),
            text: None,
            dry_run: true,
        });
        assert!(result.unwrap().dry_run);
    }
}
