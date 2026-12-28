//! Autonomous desktop agent runtime: public types, shared task state, the
//! SQLite-backed runtime and the Tauri commands the UI calls.

pub mod providers;
pub mod runner;
pub mod safety;
pub mod store;
pub mod tools;

use crate::mcp::{parse_args, McpManager, McpServerView};
pub use providers::ModelTarget;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, State};
use tokio::sync::oneshot;

pub const MAX_INPUT_CHARS: usize = 10_000;
pub const AGENT_EVENT: &str = "rai://agent";

// ---------------------------------------------------------------------------
// Conversation + tool types shared by the runner and model clients
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
    /// Gemini 3 thought signature that must be echoed back with the call.
    pub signature: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

#[derive(Clone, Debug)]
pub enum Msg {
    System(String),
    User {
        text: String,
        images: Vec<(String, String)>,
    },
    Assistant {
        text: String,
        tool_calls: Vec<ToolCall>,
    },
    ToolResult {
        call_id: String,
        name: String,
        text: String,
        images: Vec<(String, String)>,
    },
}

#[derive(Clone, Debug)]
pub struct McpBinding {
    pub exposed_name: String,
    pub server_id: String,
    pub tool_name: String,
    pub read_only: bool,
    pub def: ToolDef,
}

// ---------------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------------

fn default_true() -> bool {
    true
}

fn default_approval_mode() -> String {
    "ask".into()
}

fn default_max_steps() -> u32 {
    20
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgentConfig {
    /// Use the provider/model selected for chat instead of the fields below.
    #[serde(default = "default_true")]
    pub use_chat_model: bool,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub base_url: String,
    /// "ask" (approve each consequential action) or "auto" (run without prompts;
    /// hard-blocked actions stay blocked).
    #[serde(default = "default_approval_mode")]
    pub approval_mode: String,
    #[serde(default = "default_max_steps")]
    pub max_steps: u32,
    /// Send screenshots to the model. Turn off for text-only models.
    #[serde(default = "default_true")]
    pub send_screenshots: bool,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            use_chat_model: true,
            provider: String::new(),
            model: String::new(),
            base_url: String::new(),
            approval_mode: default_approval_mode(),
            max_steps: default_max_steps(),
            send_screenshots: true,
        }
    }
}

impl AgentConfig {
    pub fn normalized(mut self) -> Self {
        self.provider = self.provider.trim().to_ascii_lowercase();
        self.model = self.model.trim().to_string();
        self.base_url = self.base_url.trim().trim_end_matches('/').to_string();
        self.approval_mode = if self.approval_mode == "auto" {
            "auto".into()
        } else {
            "ask".into()
        };
        self.max_steps = self.max_steps.clamp(1, 40);
        self
    }
}

// ---------------------------------------------------------------------------
// Tasks, events, audit
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentTask {
    pub id: String,
    pub goal: String,
    pub status: String,
    pub answer: Option<String>,
    pub error: Option<String>,
    pub provider: String,
    pub model: String,
    pub steps: u32,
    pub created_at: String,
    pub updated_at: String,
    pub finished_at: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentEvent {
    pub task_id: String,
    pub seq: u32,
    pub kind: String,
    pub label: String,
    pub detail: Option<String>,
    pub state: Option<String>,
    pub step: u32,
    pub data: Option<Value>,
    pub at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditEntry {
    pub id: i64,
    pub task_id: Option<String>,
    pub tool: String,
    pub summary: String,
    pub risk: String,
    pub decision: String,
    pub detail: Option<String>,
    pub created_at: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentTaskDetail {
    pub task: AgentTask,
    pub events: Vec<AgentEvent>,
    pub running: bool,
}

// ---------------------------------------------------------------------------
// Live task state
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
pub struct ScreenView {
    pub image_width: u32,
    pub image_height: u32,
    pub screen_width: u32,
    pub screen_height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalDecision {
    Approve,
    Reject,
    ApproveAll,
}

pub struct PendingApproval {
    pub action_id: u64,
    pub tx: oneshot::Sender<ApprovalDecision>,
}

pub struct TaskHandle {
    pub id: String,
    cancelled: AtomicBool,
    cancel_reason: Mutex<Option<String>>,
    pub approve_all: AtomicBool,
    pub pending: Mutex<Option<PendingApproval>>,
    view: Mutex<Option<ScreenView>>,
    /// Mid-task user instructions waiting to be merged into the conversation,
    /// in the order they arrived (BUADive-style steering).
    steering: Mutex<Vec<String>>,
    /// Tiny grayscale snapshot of the last screenshot, for local change
    /// detection between captures.
    pub screen_grid: Mutex<Option<crate::changes::ChangeGrid>>,
    seq: AtomicU32,
    action_seq: AtomicU64,
    pub steps: AtomicU32,
}

impl TaskHandle {
    pub fn new(id: &str, approve_all: bool) -> Self {
        Self {
            id: id.to_string(),
            cancelled: AtomicBool::new(false),
            cancel_reason: Mutex::new(None),
            approve_all: AtomicBool::new(approve_all),
            pending: Mutex::new(None),
            view: Mutex::new(None),
            steering: Mutex::new(Vec::new()),
            screen_grid: Mutex::new(None),
            seq: AtomicU32::new(0),
            action_seq: AtomicU64::new(1),
            steps: AtomicU32::new(0),
        }
    }

    /// Queues a mid-task instruction. The runner folds it into the
    /// conversation at the next step so the user can change the plan while
    /// the agent works.
    pub fn push_steering(&self, text: &str) {
        if let Ok(mut guard) = self.steering.lock() {
            guard.push(text.to_string());
        }
    }

    /// Drains queued instructions, oldest first.
    pub fn take_steering(&self) -> Vec<String> {
        self.steering
            .lock()
            .map(|mut guard| std::mem::take(&mut *guard))
            .unwrap_or_default()
    }

    /// Marks the task cancelled and drops any pending approval so the runner
    /// wakes up immediately.
    pub fn cancel(&self, reason: &str) {
        if let Ok(mut guard) = self.cancel_reason.lock() {
            if guard.is_none() {
                *guard = Some(reason.to_string());
            }
        }
        self.cancelled.store(true, Ordering::SeqCst);
        self.clear_pending();
    }

    pub fn clear_pending(&self) {
        if let Ok(mut guard) = self.pending.lock() {
            guard.take();
        }
    }

    /// Returns why the task must stop, if the user cancelled it or the global
    /// emergency stop is active.
    pub fn stop_reason(&self) -> Option<String> {
        if crate::EMERGENCY_STOP.load(Ordering::SeqCst) {
            return Some(
                "Emergency stop is active. Reset emergency stop before continuing.".into(),
            );
        }
        if self.cancelled.load(Ordering::SeqCst) {
            let stored = self
                .cancel_reason
                .lock()
                .ok()
                .and_then(|guard| guard.clone());
            return Some(stored.unwrap_or_else(|| "Task cancelled.".into()));
        }
        None
    }

    pub fn is_stopped(&self) -> bool {
        self.stop_reason().is_some()
    }

    pub fn screen_view(&self) -> Option<ScreenView> {
        self.view.lock().ok().and_then(|guard| *guard)
    }

    pub fn set_screen_view(&self, view: ScreenView) {
        if let Ok(mut guard) = self.view.lock() {
            *guard = Some(view);
        }
    }

    pub fn next_seq(&self) -> u32 {
        self.seq.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn next_action_id(&self) -> u64 {
        self.action_seq.fetch_add(1, Ordering::SeqCst)
    }
}

// ---------------------------------------------------------------------------
// Runtime
// ---------------------------------------------------------------------------

pub struct AgentRuntime {
    pub data_dir: PathBuf,
    pub mcp: Arc<McpManager>,
    tasks: Mutex<HashMap<String, Arc<TaskHandle>>>,
    config: Mutex<AgentConfig>,
}

impl AgentRuntime {
    pub fn new(data_dir: PathBuf) -> Result<Arc<Self>, String> {
        store::init(&data_dir)?;
        store::mark_interrupted(&data_dir)?;
        let config = load_config(&data_dir);
        let mcp = Arc::new(McpManager::new(data_dir.join("mcp.json")));
        Ok(Arc::new(Self {
            data_dir,
            mcp,
            tasks: Mutex::new(HashMap::new()),
            config: Mutex::new(config),
        }))
    }

    pub fn config(&self) -> AgentConfig {
        self.config
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }

    pub fn save_config(&self, config: AgentConfig) -> Result<AgentConfig, String> {
        let config = config.normalized();
        let path = self.data_dir.join("agent-settings.json");
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let bytes = serde_json::to_vec_pretty(&config).map_err(|e| e.to_string())?;
        fs::write(&path, bytes).map_err(|e| e.to_string())?;
        if let Ok(mut guard) = self.config.lock() {
            *guard = config.clone();
        }
        Ok(config)
    }

    pub fn register(&self, handle: Arc<TaskHandle>) {
        if let Ok(mut guard) = self.tasks.lock() {
            guard.insert(handle.id.clone(), handle);
        }
    }

    pub fn unregister(&self, id: &str) {
        if let Ok(mut guard) = self.tasks.lock() {
            guard.remove(id);
        }
    }

    pub fn handle(&self, id: &str) -> Result<Arc<TaskHandle>, String> {
        self.tasks
            .lock()
            .ok()
            .and_then(|guard| guard.get(id).cloned())
            .ok_or_else(|| "That agent task is not running.".to_string())
    }

    pub fn is_running(&self, id: &str) -> bool {
        self.tasks
            .lock()
            .ok()
            .map(|guard| guard.contains_key(id))
            .unwrap_or(false)
    }

    pub fn has_active_task(&self) -> bool {
        self.tasks
            .lock()
            .ok()
            .map(|guard| !guard.is_empty())
            .unwrap_or(false)
    }
}

fn load_config(data_dir: &std::path::Path) -> AgentConfig {
    let path = data_dir.join("agent-settings.json");
    fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<AgentConfig>(&bytes).ok())
        .unwrap_or_default()
        .normalized()
}

// ---------------------------------------------------------------------------
// Event emission
// ---------------------------------------------------------------------------

/// Persists an event (without heavy base64 payloads) and pushes it live to the
/// frontend. Sequence numbers are assigned here.
#[allow(clippy::too_many_arguments)]
pub fn emit_event(
    app: &AppHandle,
    runtime: &AgentRuntime,
    handle: &TaskHandle,
    kind: &str,
    label: &str,
    detail: Option<&str>,
    state: Option<&str>,
    data: Option<Value>,
) -> AgentEvent {
    let event = AgentEvent {
        task_id: handle.id.clone(),
        seq: handle.next_seq(),
        kind: kind.to_string(),
        label: label.to_string(),
        detail: detail.map(str::to_owned),
        state: state.map(str::to_owned),
        step: handle.steps.load(Ordering::SeqCst),
        data,
        at: chrono::Utc::now().to_rfc3339(),
    };
    let mut persisted = event.clone();
    if let Some(Value::Object(map)) = persisted.data.as_mut() {
        map.remove("image");
    }
    let _ = store::append_event(&runtime.data_dir, &persisted);
    let _ = app.emit(AGENT_EVENT, &event);
    event
}

/// Resolves the model the agent should use for a task.
pub fn resolve_target(state: &crate::AppState, config: &AgentConfig) -> Result<ModelTarget, String> {
    let (provider, model, base_url) = if config.use_chat_model {
        let chat = crate::read_settings(state)?;
        (chat.provider, chat.model, chat.base_url)
    } else {
        (config.provider.clone(), config.model.clone(), config.base_url.clone())
    };
    let provider = provider.trim().to_ascii_lowercase();
    let model = model.trim().to_string();
    if model.is_empty() {
        return Err("Choose a model for the agent in Settings before starting a task.".into());
    }
    let base_url = if base_url.trim().is_empty() {
        providers::default_base_url(&provider).to_string()
    } else {
        base_url.trim().trim_end_matches('/').to_string()
    };
    let api_key = crate::api_key_for(&provider)?.unwrap_or_default();
    if api_key.trim().is_empty() && crate::provider_needs_key(&provider, &base_url) {
        return Err(format!(
            "Add an API key for {provider} in Settings, or switch the agent to a local model."
        ));
    }
    Ok(ModelTarget {
        provider,
        model,
        base_url,
        api_key,
    })
}

// ---------------------------------------------------------------------------
// Tauri commands: agent tasks
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartAgentRequest {
    pub goal: String,
    #[serde(default)]
    pub approve_all: bool,
    #[serde(default = "default_agent_language")]
    pub language: String,
}

fn default_agent_language() -> String {
    "en-IN".into()
}

#[tauri::command]
pub fn start_agent_task(
    app: AppHandle,
    state: State<'_, crate::AppState>,
    request: StartAgentRequest,
) -> Result<AgentTask, String> {
    if crate::EMERGENCY_STOP.load(Ordering::SeqCst) {
        return Err("Emergency stop is active. Reset it before starting an agent task.".into());
    }
    let goal = request.goal.trim().to_string();
    if goal.is_empty() {
        return Err("Describe what you want the agent to do.".into());
    }
    if goal.chars().count() > 4000 {
        return Err("Keep the goal under 4,000 characters.".into());
    }
    let runtime = state.agent.clone();
    if runtime.has_active_task() {
        return Err("Another agent task is still running. Stop it before starting a new one.".into());
    }
    let config = runtime.config();
    let target = resolve_target(&state, &config)?;
    let timestamp = chrono::Utc::now().to_rfc3339();
    let task = AgentTask {
        id: uuid::Uuid::new_v4().to_string(),
        goal: goal.clone(),
        status: "queued".into(),
        answer: None,
        error: None,
        provider: target.provider.clone(),
        model: target.model.clone(),
        steps: 0,
        created_at: timestamp.clone(),
        updated_at: timestamp,
        finished_at: None,
    };
    store::insert_task(&runtime.data_dir, &task)?;
    let approve_all = request.approve_all || config.approval_mode == "auto";
    let handle = Arc::new(TaskHandle::new(&task.id, approve_all));
    runtime.register(handle.clone());
    let spawn_app = app.clone();
    let spawn_runtime = runtime.clone();
    tauri::async_runtime::spawn(async move {
        runner::run_task(
            spawn_app,
            spawn_runtime,
            handle,
            target,
            config,
            goal,
            request.language,
        )
        .await;
    });
    Ok(task)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalResponse {
    pub task_id: String,
    pub action_id: u64,
    pub decision: String,
}

#[tauri::command]
pub fn respond_agent_approval(
    state: State<'_, crate::AppState>,
    response: ApprovalResponse,
) -> Result<(), String> {
    let handle = state.agent.handle(&response.task_id)?;
    let decision = match response.decision.as_str() {
        "approve" => ApprovalDecision::Approve,
        "approve_all" => ApprovalDecision::ApproveAll,
        "reject" => ApprovalDecision::Reject,
        other => return Err(format!("Unknown approval decision: {other}")),
    };
    let mut guard = handle
        .pending
        .lock()
        .map_err(|_| "The approval channel is unavailable.".to_string())?;
    let pending = guard
        .as_ref()
        .ok_or_else(|| "That approval request is no longer active.".to_string())?;
    if pending.action_id != response.action_id {
        return Err("That approval request is no longer active.".to_string());
    }
    let pending = guard.take().expect("checked above");
    if decision == ApprovalDecision::ApproveAll {
        handle.approve_all.store(true, Ordering::SeqCst);
    }
    pending
        .tx
        .send(decision)
        .map_err(|_| "The task stopped before your decision arrived.".to_string())
}

#[tauri::command]
pub fn cancel_agent_task(state: State<'_, crate::AppState>, task_id: String) -> Result<(), String> {
    if let Ok(handle) = state.agent.handle(&task_id) {
        handle.cancel("Cancelled by user.");
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SteerAgentRequest {
    pub task_id: String,
    pub text: String,
}

/// Sends a mid-task instruction to a running agent task ("actually, make it
/// about ownership"). The instruction is queued and merged into the
/// conversation at the next step.
#[tauri::command]
pub fn steer_agent_task(
    state: State<'_, crate::AppState>,
    request: SteerAgentRequest,
) -> Result<(), String> {
    if crate::EMERGENCY_STOP.load(Ordering::SeqCst) {
        return Err("Emergency stop is active. Reset it before steering a task.".into());
    }
    let text = request.text.trim().to_string();
    if text.is_empty() {
        return Err("Type the instruction you want to send to the running task.".into());
    }
    if text.chars().count() > 1000 {
        return Err("Keep mid-task instructions under 1,000 characters.".into());
    }
    let handle = state.agent.handle(&request.task_id)?;
    handle.push_steering(&text);
    Ok(())
}

/// Renders a finished or running task with its timeline as Markdown for
/// export. Pure function so the format is unit-tested.
pub fn build_export_markdown(task: &AgentTask, events: &[AgentEvent]) -> String {
    let mut out = String::new();
    out.push_str("# RAI agent task\n\n");
    out.push_str(&format!("- **Goal:** {}\n", task.goal));
    out.push_str(&format!("- **Status:** {}\n", task.status));
    out.push_str(&format!(
        "- **Model:** {} · {}\n",
        if task.provider.is_empty() { "unknown" } else { &task.provider },
        if task.model.is_empty() { "unknown" } else { &task.model }
    ));
    out.push_str(&format!("- **Steps:** {}\n", task.steps));
    out.push_str(&format!("- **Created:** {}\n", task.created_at));
    if let Some(finished) = &task.finished_at {
        out.push_str(&format!("- **Finished:** {finished}\n"));
    }
    if let Some(answer) = &task.answer {
        out.push_str(&format!("\n## Result\n\n{answer}\n"));
    }
    if let Some(error) = &task.error {
        out.push_str(&format!("\n## Error\n\n{error}\n"));
    }
    if !events.is_empty() {
        out.push_str("\n## Timeline\n\n");
        for event in events {
            let state = event.state.as_deref().unwrap_or("");
            let detail = event.detail.as_deref().unwrap_or("");
            let label = if detail.is_empty() {
                event.label.clone()
            } else {
                format!("{} — {}", event.label, detail)
            };
            out.push_str(&format!(
                "- `{}` **{}** [{}]{}\n",
                event.at,
                label,
                if state.is_empty() { &event.kind } else { state },
                if event.step > 0 { format!(" (step {})", event.step) } else { String::new() }
            ));
        }
    }
    out
}

#[tauri::command]
pub fn export_agent_task(
    state: State<'_, crate::AppState>,
    task_id: String,
    path: String,
) -> Result<String, String> {
    let task = store::get_task(&state.agent.data_dir, &task_id)?
        .ok_or_else(|| "That agent task could not be found.".to_string())?;
    let events = store::list_events(&state.agent.data_dir, &task_id)?;
    let markdown = build_export_markdown(&task, &events);
    let path = path.trim();
    if path.is_empty() {
        return Err("Choose where to save the export.".into());
    }
    let destination = std::path::Path::new(path);
    let file_name = destination
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "The export path is not valid.".to_string())?;
    if !file_name.to_ascii_lowercase().ends_with(".md") {
        return Err("Exports are saved as Markdown (.md) files.".into());
    }
    std::fs::write(destination, markdown.as_bytes()).map_err(|e| format!("Could not write the export: {e}"))?;
    Ok(destination.to_string_lossy().into_owned())
}

#[tauri::command]
pub fn list_agent_tasks(
    state: State<'_, crate::AppState>,
    limit: Option<u32>,
) -> Result<Vec<AgentTask>, String> {
    store::list_tasks(&state.agent.data_dir, limit.unwrap_or(30))
}

#[tauri::command]
pub fn get_agent_task(
    state: State<'_, crate::AppState>,
    task_id: String,
) -> Result<AgentTaskDetail, String> {
    let task = store::get_task(&state.agent.data_dir, &task_id)?
        .ok_or_else(|| "That agent task could not be found.".to_string())?;
    let events = store::list_events(&state.agent.data_dir, &task_id)?;
    Ok(AgentTaskDetail {
        task,
        events,
        running: state.agent.is_running(&task_id),
    })
}

#[tauri::command]
pub fn delete_agent_task(state: State<'_, crate::AppState>, task_id: String) -> Result<(), String> {
    if state.agent.is_running(&task_id) {
        return Err("Stop the task before deleting it.".into());
    }
    store::delete_task(&state.agent.data_dir, &task_id)
}

#[tauri::command]
pub fn clear_agent_tasks(state: State<'_, crate::AppState>) -> Result<(), String> {
    if state.agent.has_active_task() {
        return Err("Stop the running task before clearing history.".into());
    }
    store::clear_tasks(&state.agent.data_dir)
}

#[tauri::command]
pub fn list_audit_log(
    state: State<'_, crate::AppState>,
    limit: Option<u32>,
) -> Result<Vec<AuditEntry>, String> {
    store::list_audit(&state.agent.data_dir, limit.unwrap_or(100))
}

// ---------------------------------------------------------------------------
// Tauri commands: agent settings + MCP
// ---------------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentConfigView {
    #[serde(flatten)]
    pub config: AgentConfig,
    pub has_api_key: bool,
}

fn config_view(config: AgentConfig) -> Result<AgentConfigView, String> {
    let has_api_key = if config.provider.is_empty() {
        false
    } else {
        crate::api_key_for(&config.provider)?.is_some()
    };
    Ok(AgentConfigView {
        config,
        has_api_key,
    })
}

#[tauri::command]
pub fn get_agent_settings(state: State<'_, crate::AppState>) -> Result<AgentConfigView, String> {
    config_view(state.agent.config())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveAgentSettingsRequest {
    pub config: AgentConfig,
    #[serde(default)]
    pub api_key: Option<String>,
}

#[tauri::command]
pub fn save_agent_settings(
    state: State<'_, crate::AppState>,
    request: SaveAgentSettingsRequest,
) -> Result<AgentConfigView, String> {
    let config = state.agent.save_config(request.config)?;
    if let Some(key) = request.api_key.as_deref().map(str::trim) {
        if !key.is_empty() {
            if config.provider.is_empty() {
                return Err("Choose an agent provider before saving its API key.".into());
            }
            crate::store_api_key(&config.provider, key)?;
        }
    }
    config_view(config)
}

#[tauri::command]
pub fn mcp_list_servers(state: State<'_, crate::AppState>) -> Vec<McpServerView> {
    state.agent.mcp.views()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveMcpServerRequest {
    pub id: Option<String>,
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args_text: String,
    #[serde(default)]
    pub enabled: bool,
}

#[tauri::command]
pub fn mcp_save_server(
    state: State<'_, crate::AppState>,
    request: SaveMcpServerRequest,
) -> Result<Vec<McpServerView>, String> {
    let args = parse_args(&request.args_text);
    state.agent.mcp.save_server(
        request.id,
        &request.name,
        &request.command,
        args,
        request.enabled,
    )
}

#[tauri::command]
pub fn mcp_remove_server(
    state: State<'_, crate::AppState>,
    id: String,
) -> Result<Vec<McpServerView>, String> {
    state.agent.mcp.remove_server(&id)
}

#[tauri::command]
pub fn mcp_refresh_server(
    state: State<'_, crate::AppState>,
    id: String,
) -> Result<Vec<McpServerView>, String> {
    state.agent.mcp.refresh_server(&id)
}

#[tauri::command]
pub fn mcp_call_tool(
    state: State<'_, crate::AppState>,
    server_id: String,
    tool: String,
    arguments: Option<Value>,
) -> Result<String, String> {
    state
        .agent
        .mcp
        .call_tool(&server_id, &tool, arguments.unwrap_or_else(|| serde_json::json!({})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn config_normalization_clamps_values() {
        let config = AgentConfig {
            use_chat_model: false,
            provider: " Ollama ".into(),
            model: " qwen3 ".into(),
            base_url: " http://127.0.0.1:11434/v1/ ".into(),
            approval_mode: "whatever".into(),
            max_steps: 500,
            send_screenshots: false,
        }
        .normalized();
        assert_eq!(config.provider, "ollama");
        assert_eq!(config.model, "qwen3");
        assert_eq!(config.base_url, "http://127.0.0.1:11434/v1");
        assert_eq!(config.approval_mode, "ask");
        assert_eq!(config.max_steps, 40);

        let auto = AgentConfig {
            approval_mode: "auto".into(),
            max_steps: 0,
            ..AgentConfig::default()
        }
        .normalized();
        assert_eq!(auto.approval_mode, "auto");
        assert_eq!(auto.max_steps, 1);
    }

    #[test]
    fn steering_queue_orders_and_drains_instructions() {
        let handle = TaskHandle::new("task", false);
        assert!(handle.take_steering().is_empty());
        handle.push_steering("make it red");
        handle.push_steering("save to Desktop");
        let drained = handle.take_steering();
        assert_eq!(drained, vec!["make it red".to_string(), "save to Desktop".to_string()]);
        assert!(handle.take_steering().is_empty());
    }

    #[test]
    fn export_markdown_includes_goal_answer_and_timeline() {
        let task = AgentTask {
            id: "t1".into(),
            goal: "Open Notepad".into(),
            status: "done".into(),
            answer: Some("Opened Notepad.".into()),
            error: None,
            provider: "ollama".into(),
            model: "qwen3".into(),
            steps: 3,
            created_at: "2026-12-28T10:00:00Z".into(),
            updated_at: "2026-12-28T10:01:00Z".into(),
            finished_at: Some("2026-12-28T10:01:00Z".into()),
        };
        let events = vec![
            AgentEvent {
                task_id: "t1".into(),
                seq: 1,
                kind: "tool".into(),
                label: "Open Notepad".into(),
                detail: Some("Running…".into()),
                state: Some("done".into()),
                step: 1,
                data: None,
                at: "2026-12-28T10:00:30Z".into(),
            },
            AgentEvent {
                task_id: "t1".into(),
                seq: 2,
                kind: "answer".into(),
                label: "Task complete".into(),
                detail: Some("Opened Notepad.".into()),
                state: Some("done".into()),
                step: 3,
                data: None,
                at: "2026-12-28T10:01:00Z".into(),
            },
        ];
        let markdown = build_export_markdown(&task, &events);
        assert!(markdown.contains("# RAI agent task"));
        assert!(markdown.contains("**Goal:** Open Notepad"));
        assert!(markdown.contains("## Result"));
        assert!(markdown.contains("## Timeline"));
        assert!(markdown.contains("(step 1)"));
    }

    #[test]
    fn task_handle_cancel_wakes_pending_approval() {
        let handle = TaskHandle::new("task", false);
        let (tx, mut rx) = oneshot::channel();
        *handle.pending.lock().unwrap() = Some(PendingApproval { action_id: 1, tx });
        handle.cancel("Cancelled by user.");
        assert!(handle.is_stopped());
        assert!(handle.stop_reason().unwrap().contains("Cancelled"));
        // Dropping the pending approval closes the channel.
        assert!(rx.try_recv().is_err());
        assert!(handle.pending.lock().unwrap().is_none());
    }

    #[test]
    fn runtime_persists_agent_settings() {
        let dir = std::env::temp_dir().join(format!("rai-agent-runtime-{}", uuid::Uuid::new_v4()));
        let runtime = AgentRuntime::new(dir.clone()).unwrap();
        assert_eq!(runtime.config(), AgentConfig::default());
        let saved = runtime
            .save_config(AgentConfig {
                use_chat_model: false,
                provider: "ollama".into(),
                model: "qwen3".into(),
                base_url: "http://127.0.0.1:11434/v1".into(),
                approval_mode: "auto".into(),
                max_steps: 12,
                send_screenshots: false,
            })
            .unwrap();
        assert_eq!(saved.max_steps, 12);
        let reloaded = AgentRuntime::new(dir.clone()).unwrap();
        assert_eq!(reloaded.config(), saved);
        let raw: Value = serde_json::from_slice(&std::fs::read(dir.join("agent-settings.json")).unwrap()).unwrap();
        assert_eq!(raw["useChatModel"], json!(false));
        assert_eq!(raw["approvalMode"], json!("auto"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
