// Agent panel controller: autonomous task runner UI, approvals, history, MCP
// server settings and the local audit log. Kept separate from main.ts so the
// chat shell stays focused; all backend calls go through Tauri commands.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { escapeHtml, PROVIDERS, providerNeedsKey } from "./config";
import { icon } from "./icons";
import {
  approvalCardHtml,
  auditHtml,
  historyHtml,
  mcpListHtml,
  runEmptyHtml,
  runHeadHtml,
  timelineHtml,
  type AgentConfig,
  type AgentConfigView,
  type AgentEvent,
  type AgentTab,
  type AgentTask,
  type AgentTaskDetail,
  type AuditEntry,
  type McpServerView,
  type PendingApproval,
} from "./agent-panel";

type ToastTone = "info" | "ok" | "error";
type ToastFn = (text: string, tone?: ToastTone) => void;
type ShotImage = { image: string; width?: number; height?: number };
type ChatContext = { provider: string; model: string; baseUrl: string; hasApiKey: boolean; language: string };

type AgentView = {
  task: AgentTask | null;
  events: AgentEvent[];
  running: boolean;
  pending: PendingApproval | null;
  shotSeqs: Set<number>;
  images: Map<number, ShotImage>;
  currentShotSeq: number | null;
};

const MAX_LIVE_FRAMES = 4;
const AGENT_ACTIONS = new Set([
  "agent-tab",
  "agent-start",
  "agent-stop",
  "agent-approve",
  "agent-approve-all",
  "agent-reject",
  "agent-show-shot",
  "agent-select",
  "agent-delete",
  "agent-clear",
  "agent-refresh",
  "mcp-reset",
  "mcp-edit",
  "mcp-remove",
  "mcp-refresh",
  "audit-refresh",
]);

let toast: ToastFn = () => {};
let isEmergency: () => boolean = () => false;
let chat: ChatContext = { provider: "", model: "", baseUrl: "", hasApiKey: false, language: "en-IN" };

function emptyView(): AgentView {
  return {
    task: null,
    events: [],
    running: false,
    pending: null,
    shotSeqs: new Set<number>(),
    images: new Map<number, ShotImage>(),
    currentShotSeq: null,
  };
}

const A = {
  config: null as AgentConfigView | null,
  configError: "",
  configLoaded: false,
  tab: "run" as AgentTab,
  starting: false,
  stopping: false,
  responding: false,
  error: "",
  activeId: "",
  viewingId: "",
  live: emptyView(),
  viewed: emptyView(),
  early: new Map<string, AgentEvent[]>(),
  history: [] as AgentTask[],
  historyLoaded: false,
  historyError: "",
  mcp: [] as McpServerView[],
  mcpLoaded: false,
  mcpError: "",
  mcpBusy: "",
  audit: [] as AuditEntry[],
  auditLoaded: false,
  auditError: "",
  auditTimer: 0,
};

const sigs = {
  model: "",
  buttons: "",
  approval: "",
  head: "",
  shot: "",
  timeline: "",
  history: "",
  mcp: "",
  audit: "",
};

const $ = <T extends Element = HTMLElement>(selector: string): T | null =>
  document.querySelector<T>(selector);

function errorText(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

function num(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) ? value : undefined;
}

// ---------------------------------------------------------------------------
// View helpers
// ---------------------------------------------------------------------------

function displayView(): AgentView {
  if (!A.viewingId) return emptyView();
  if (A.viewingId === A.activeId) return A.live;
  return A.viewed;
}

function isViewingLive(): boolean {
  return Boolean(A.viewingId) && A.viewingId === A.activeId;
}

function viewFromDetail(detail: AgentTaskDetail): AgentView {
  const view = emptyView();
  view.task = detail.task;
  view.running = detail.running;
  for (const event of detail.events) applyEvent(view, event);
  if (!detail.running) view.pending = null;
  return view;
}

function pruneShots(view: AgentView, keep: number) {
  if (view.images.size <= keep) return;
  const removable = Array.from(view.images.keys()).filter((seq) => seq !== view.currentShotSeq);
  while (view.images.size > keep && removable.length) {
    const seq = removable.shift() as number;
    view.images.delete(seq);
    view.shotSeqs.delete(seq);
  }
}

function applyEvent(view: AgentView, event: AgentEvent) {
  const last = view.events[view.events.length - 1];
  if (last && last.seq >= event.seq) return;
  const image = event.data?.image;
  const stored: AgentEvent =
    typeof image === "string" && image
      ? { ...event, data: { ...(event.data ?? {}), image: undefined } }
      : event;
  view.events.push(stored);
  // The heavy base64 frame lives only in `images`, never duplicated in `events`.
  const full = event.data ?? null;
  if (event.kind === "screenshot") {
    if (typeof image === "string" && image) {
      view.shotSeqs.add(event.seq);
      view.images.set(event.seq, {
        image,
        width: num(full?.width),
        height: num(full?.height),
      });
      view.currentShotSeq = event.seq;
      pruneShots(view, MAX_LIVE_FRAMES);
    }
  } else if (event.kind === "approval") {
    const actionId = num(full?.actionId);
    const tool = typeof full?.tool === "string" ? full.tool : "";
    if (event.state === "pending" && actionId != null && tool) {
      view.pending = {
        taskId: event.taskId,
        actionId,
        tool,
        summary: event.label,
        args: full?.arguments,
      };
    } else if (view.pending && actionId === view.pending.actionId) {
      view.pending = null;
    }
  }
}

// ---------------------------------------------------------------------------
// Live events
// ---------------------------------------------------------------------------

function handleLiveEvent(event: AgentEvent) {
  if (!event || !event.taskId) return;
  // A task starts emitting events as soon as `start_agent_task` spawns it,
  // which can be before the invoke promise resolves with the new task id.
  // Buffer anything that belongs to the task being started so no early
  // screenshot or approval event is lost.
  if (A.starting && event.taskId !== A.activeId) {
    const list = A.early.get(event.taskId) ?? [];
    list.push(event);
    A.early.set(event.taskId, list);
    return;
  }
  if (!A.activeId) {
    void adoptTask(event.taskId);
    return;
  }
  if (event.taskId !== A.activeId) return;

  const view = A.live;
  applyEvent(view, event);

  const terminal =
    event.kind === "error" ||
    event.kind === "answer" ||
    (event.kind === "status" && event.state === "done");
  if (view.task) {
    view.task.steps = Math.max(view.task.steps, event.step);
    view.task.updatedAt = event.at || new Date().toISOString();
  }

  if (event.kind === "approval" && event.state === "pending") {
    const panel = $("#panel-agent");
    const visible = Boolean(panel && !panel.hidden);
    if (visible && !isViewingLive()) {
      // Bring the running task (and its approval card) into view.
      A.viewingId = A.activeId;
      toast("Agent needs approval to continue.", "info");
    } else if (!visible) {
      toast("Agent needs approval to continue — open the Agent panel.", "info");
    }
  }

  if (terminal) {
    view.running = false;
    view.pending = null;
    A.stopping = false;
    A.responding = false;
    if (view.task) {
      if (event.kind === "answer") {
        view.task.status = "done";
        view.task.answer = event.detail ?? null;
      } else if (event.kind === "error") {
        view.task.status = event.state === "cancelled" ? "cancelled" : "error";
        view.task.error = event.detail ?? event.label;
      } else {
        view.task.status = "done";
      }
      view.task.finishedAt = event.at || new Date().toISOString();
    }
    if (view.currentShotSeq != null) {
      const shot = view.images.get(view.currentShotSeq);
      view.images.clear();
      view.shotSeqs.clear();
      if (shot) {
        view.images.set(view.currentShotSeq, shot);
        view.shotSeqs.add(view.currentShotSeq);
      }
    }
    if (event.kind === "answer") {
      toast("Agent task complete.", "ok");
    } else if (event.kind === "error") {
      if (event.state === "cancelled") {
        toast(event.detail || "Agent task stopped.", "info");
      } else {
        toast(event.detail || "Agent task failed.", "error");
      }
    }
    void loadHistory();
    void loadAudit();
  } else if (event.kind === "tool" || event.kind === "approval") {
    scheduleAuditRefresh();
  }

  if (view.task) {
    const index = A.history.findIndex((task) => task.id === event.taskId);
    const copy = { ...view.task };
    if (index >= 0) A.history[index] = copy;
    else A.history.unshift(copy);
  }
  renderAll();
}

async function adoptTask(taskId: string) {
  if (A.activeId) return;
  try {
    const detail = await invoke<AgentTaskDetail>("get_agent_task", { taskId });
    if (A.activeId) return;
    const view = viewFromDetail(detail);
    if (detail.running) {
      A.activeId = taskId;
      A.live = view;
      A.live.running = true;
      if (!A.viewingId || A.viewingId === taskId) A.viewingId = taskId;
    } else if (A.viewingId === taskId) {
      A.viewed = view;
    }
    if (!A.history.some((task) => task.id === taskId)) A.history.unshift(detail.task);
    renderAll();
  } catch {
    // The task may have been deleted; the regular history refresh will settle it.
  }
}

// ---------------------------------------------------------------------------
// Render functions (each skips DOM work when its signature is unchanged)
// ---------------------------------------------------------------------------

function renderModelLine() {
  const el = $("#agent-model-line");
  if (!el) return;
  const openSettings = `<button type="button" class="link-btn" data-action="open-settings">Open settings</button>`;
  let html: string;
  if (A.configError) {
    html = `<span class="model-warn">${icon("alert", 12)}<span>${escapeHtml(A.configError)}</span>${openSettings}</span>`;
  } else if (!A.config) {
    html = `<span class="model-muted"><span class="spinner" aria-hidden="true"></span><span>Loading agent settings…</span></span>`;
  } else {
    const cfg = A.config;
    let provider: string;
    let model: string;
    let baseUrl: string;
    let hasKey: boolean;
    if (cfg.useChatModel) {
      provider = chat.provider;
      model = chat.model;
      baseUrl = chat.baseUrl;
      hasKey = chat.hasApiKey;
    } else {
      provider = cfg.provider;
      model = cfg.model;
      baseUrl = cfg.baseUrl;
      hasKey = cfg.hasApiKey;
    }
    const label = PROVIDERS[provider]?.label ?? (provider || "Agent");
    const mode = cfg.approvalMode === "auto" ? "Auto-run" : "Ask first";
    const vision = cfg.sendScreenshots ? "sees screen" : "text only";
    if (!provider || !model || !baseUrl) {
      html = `<span class="model-warn">${icon("alert", 12)}<span>No ${cfg.useChatModel ? "chat" : "agent"} model configured yet.</span>${openSettings}</span>`;
    } else if (providerNeedsKey(provider, baseUrl) && !hasKey) {
      html = `<span class="model-warn">${icon("alert", 12)}<span><strong>${escapeHtml(label)}</strong> · ${escapeHtml(model)} needs an API key.</span>${openSettings}</span>`;
    } else {
      html = `<span class="model-chip" title="${escapeHtml(baseUrl)}"><span class="status-dot ok" aria-hidden="true"></span><span><strong>${escapeHtml(label)}</strong> · ${escapeHtml(model)}</span></span>
        <span class="model-meta">${cfg.useChatModel ? "Chat model" : "Agent model"}</span>
        <span class="model-meta">${mode}</span>
        <span class="model-meta">${vision}</span>`;
    }
  }
  if (html === sigs.model) return;
  sigs.model = html;
  el.innerHTML = html;
}

function renderError() {
  const el = $("#agent-error");
  if (!el) return;
  el.hidden = !A.error;
  el.textContent = A.error;
}

function renderButtons() {
  const running = Boolean(A.activeId) && A.live.running;
  const emergency = isEmergency();
  const sig = `${running}|${A.starting}|${A.stopping}|${emergency}`;
  if (sig === sigs.buttons) return;
  sigs.buttons = sig;
  const startBtn = $<HTMLButtonElement>("#agent-start-btn");
  if (startBtn) {
    startBtn.disabled = A.starting || running || emergency;
    startBtn.title = emergency
      ? "Emergency stop is active."
      : running
        ? "An agent task is already running."
        : "";
    const label = startBtn.querySelector("span");
    if (label) label.textContent = A.starting ? "Starting…" : "Run task";
  }
  const stopBtn = $<HTMLButtonElement>("#agent-stop-btn");
  if (stopBtn) {
    stopBtn.hidden = !running;
    stopBtn.disabled = A.stopping;
    const label = stopBtn.querySelector("span");
    if (label) label.textContent = A.stopping ? "Stopping…" : "Stop";
  }
}

function renderApproval() {
  const el = $("#agent-approval-slot");
  if (!el) return;
  const pending = isViewingLive() ? A.live.pending : null;
  const sig = pending ? `${pending.actionId}|${pending.taskId}|${A.responding}` : "";
  if (sig === sigs.approval) return;
  sigs.approval = sig;
  if (!pending) {
    el.innerHTML = "";
    return;
  }
  el.innerHTML = approvalCardHtml(pending);
  if (A.responding) {
    el.querySelectorAll<HTMLButtonElement>("button").forEach((button) => {
      button.disabled = true;
    });
  }
}

function renderHead() {
  const el = $("#agent-run-head");
  if (!el) return;
  const view = displayView();
  const task = view.task;
  const sig = task
    ? `${task.id}|${task.status}|${task.steps}|${task.updatedAt}|${view.running}`
    : "empty";
  if (sig === sigs.head) return;
  sigs.head = sig;
  el.innerHTML = task ? runHeadHtml(task, view.running) : runEmptyHtml();
}

function renderShot() {
  const box = $("#agent-shot-box");
  if (!box) return;
  const view = displayView();
  const seq = view.currentShotSeq;
  const shot = seq != null ? view.images.get(seq) : undefined;
  const sig = `${A.viewingId}|${seq ?? ""}|${shot ? `${shot.image.length}:${shot.width ?? ""}x${shot.height ?? ""}` : ""}|${view.running}`;
  if (sig === sigs.shot) return;
  sigs.shot = sig;
  const img = $<HTMLImageElement>("#agent-shot-img");
  const empty = $("#agent-shot-empty");
  const caption = $("#agent-shot-caption");
  if (!shot) {
    box.hidden = true;
    if (img) {
      img.hidden = true;
      img.removeAttribute("src");
    }
    if (caption) caption.textContent = "";
    return;
  }
  box.hidden = false;
  if (img) {
    img.src = shot.image;
    img.alt = `Screen frame ${seq}`;
    img.hidden = false;
  }
  if (empty) empty.hidden = true;
  if (caption) {
    caption.textContent = `Frame ${seq}${shot.width && shot.height ? ` · ${shot.width}×${shot.height}` : ""}${
      view.running ? " · live" : ""
    }`;
  }
}

function renderTimeline() {
  const el = $("#agent-timeline");
  if (!el) return;
  const view = displayView();
  const sig = `${A.viewingId}|${view.task?.id ?? ""}|${view.events.length}|${
    view.events[view.events.length - 1]?.seq ?? 0
  }|${view.currentShotSeq ?? ""}|${view.shotSeqs.size}|${view.running ? "r" : ""}`;
  if (sig === sigs.timeline) return;
  sigs.timeline = sig;
  if (!view.task) {
    el.innerHTML = "";
    return;
  }
  if (!view.events.length && !view.running) {
    el.innerHTML = "";
    return;
  }
  el.innerHTML = timelineHtml(view.events, {
    shotSeqs: view.shotSeqs,
    currentShotSeq: view.currentShotSeq,
  });
}

function renderHistory() {
  const el = $("#agent-history");
  if (!el) return;
  let html: string;
  if (!A.historyLoaded) {
    html = `<div class="hist-empty"><span class="spinner" aria-hidden="true"></span><span>Loading tasks…</span></div>`;
  } else if (A.historyError) {
    html = `<div class="hist-empty">${escapeHtml(A.historyError)}</div>`;
  } else if (!A.history.length) {
    html = historyHtml([], "");
  } else {
    html = historyHtml(A.history, A.viewingId);
  }
  const sig = `${html}|${A.viewingId}`;
  if (sig === sigs.history) return;
  sigs.history = sig;
  el.innerHTML = html;
}

function renderMcp() {
  const el = $("#mcp-list");
  if (!el) return;
  let html: string;
  if (A.mcpError) {
    html = `<p class="form-error">${escapeHtml(A.mcpError)}</p>`;
  } else if (!A.mcpLoaded) {
    html = `<div class="mcp-empty-state"><span class="spinner" aria-hidden="true"></span><p>Loading MCP servers…</p></div>`;
  } else {
    html = mcpListHtml(A.mcp);
  }
  const sig = `${html}|${A.mcpBusy}`;
  if (sig === sigs.mcp) return;
  sigs.mcp = sig;
  el.innerHTML = html;
  el.classList.toggle("is-busy", Boolean(A.mcpBusy));
}

function renderAudit() {
  const el = $("#audit-list");
  if (!el) return;
  let html: string;
  if (!A.auditLoaded) {
    html = `<div class="audit-empty"><span class="spinner" aria-hidden="true"></span><p>Loading activity…</p></div>`;
  } else if (A.auditError) {
    html = `<div class="audit-empty">${icon("alert", 20)}<p>${escapeHtml(A.auditError)}</p></div>`;
  } else {
    html = auditHtml(A.audit);
  }
  if (html === sigs.audit) return;
  sigs.audit = html;
  el.innerHTML = html;
}

function renderAll() {
  renderModelLine();
  renderError();
  renderButtons();
  renderApproval();
  renderHead();
  renderShot();
  renderTimeline();
  renderHistory();
  renderMcp();
  renderAudit();
}

// ---------------------------------------------------------------------------
// Data loading
// ---------------------------------------------------------------------------

async function loadConfig() {
  try {
    A.config = await invoke<AgentConfigView>("get_agent_settings");
    A.configError = "";
    A.configLoaded = true;
  } catch (err) {
    A.configError = errorText(err);
  }
  renderModelLine();
}

async function loadHistory() {
  try {
    A.history = await invoke<AgentTask[]>("list_agent_tasks", { limit: 30 });
    A.historyError = "";
  } catch (err) {
    A.historyError = errorText(err);
  }
  A.historyLoaded = true;
  renderHistory();
}

async function loadHistoryAndAdopt() {
  await loadHistory();
  if (A.activeId) return;
  const running = A.history.find((task) => task.status === "running" || task.status === "queued");
  if (running) await adoptTask(running.id);
}

async function loadMcp() {
  try {
    A.mcp = await invoke<McpServerView[]>("mcp_list_servers");
    A.mcpError = "";
  } catch (err) {
    A.mcpError = errorText(err);
  }
  A.mcpLoaded = true;
  renderMcp();
}

async function loadAudit() {
  try {
    A.audit = await invoke<AuditEntry[]>("list_audit_log", { limit: 100 });
    A.auditError = "";
  } catch (err) {
    A.auditError = errorText(err);
  }
  A.auditLoaded = true;
  renderAudit();
}

function scheduleAuditRefresh() {
  if (A.auditTimer) window.clearTimeout(A.auditTimer);
  A.auditTimer = window.setTimeout(() => {
    A.auditTimer = 0;
    void loadAudit();
  }, 350);
}

// ---------------------------------------------------------------------------
// Task actions
// ---------------------------------------------------------------------------

async function startTask(goalOverride?: string) {
  if (A.starting) return;
  if (A.activeId && A.live.running) return;
  if (isEmergency()) {
    A.error = "Emergency stop is active. Reset it before starting an agent task.";
    renderError();
    return;
  }
  const goalEl = $<HTMLTextAreaElement>("#agent-goal");
  const goal = goalOverride?.trim() || (goalEl?.value.trim() ?? "");
  if (!goal) {
    A.error = "Describe what you want RAI to do first.";
    renderError();
    goalEl?.focus();
    return;
  }
  if (goal.length > 4000) {
    A.error = "Keep the goal under 4,000 characters.";
    renderError();
    goalEl?.focus();
    return;
  }
  const approveAll = $<HTMLInputElement>("#agent-approve-all")?.checked ?? false;
  A.error = "";
  renderError();
  A.starting = true;
  renderButtons();
  try {
    const task = await invoke<AgentTask>("start_agent_task", {
      request: { goal, approveAll, language: chat.language },
    });
    if (goalEl && goalEl.value.trim() === goal) goalEl.value = "";
    const approveEl = $<HTMLInputElement>("#agent-approve-all");
    if (approveEl) approveEl.checked = false;
    A.activeId = task.id;
    A.viewingId = task.id;
    A.viewed = emptyView();
    A.live = emptyView();
    A.live.task = task;
    A.live.running = true;
    A.stopping = false;
    A.responding = false;
    A.history = [task, ...A.history.filter((item) => item.id !== task.id)];
    A.historyLoaded = true;
    const buffered = A.early.get(task.id);
    A.early.delete(task.id);
    if (buffered) {
      for (const event of buffered) handleLiveEvent(event);
    }
    renderAll();
    scheduleAuditRefresh();
  } catch (err) {
    A.error = errorText(err);
    renderError();
  } finally {
    A.starting = false;
    renderButtons();
  }
}

/** Starts an autonomous task from another input surface, such as voice. */
export async function startAgentTaskFromText(goal: string): Promise<void> {
  await startTask(goal);
}

/** Sends a voice/text update to the currently running agent when possible. */
export async function steerRunningAgent(text: string): Promise<boolean> {
  if (!A.activeId || !A.live.running) return false;
  try {
    await invoke("steer_agent_task", {
      request: { taskId: A.activeId, text: text.trim() },
    });
    toast("Instruction added to the running task.", "info");
    return true;
  } catch (err) {
    toast(errorText(err), "error");
    return true;
  }
}

async function stopTask() {
  if (!A.activeId || !A.live.running || A.stopping) return;
  const id = A.activeId;
  A.stopping = true;
  renderButtons();
  try {
    await invoke("cancel_agent_task", { taskId: id });
    window.setTimeout(() => {
      if (A.activeId === id && A.live.running) {
        A.stopping = false;
        renderButtons();
      }
    }, 6000);
  } catch (err) {
    A.stopping = false;
    renderButtons();
    toast(errorText(err), "error");
  }
}

async function respondApproval(decision: "approve" | "approve_all" | "reject", actionId: number) {
  if (A.responding) return;
  const pending = A.live.pending;
  if (!pending || pending.actionId !== actionId || !A.activeId || !A.live.running) return;
  A.responding = true;
  renderApproval();
  try {
    await invoke("respond_agent_approval", {
      response: { taskId: A.activeId, actionId, decision },
    });
    if (A.live.pending && A.live.pending.actionId === actionId) A.live.pending = null;
  } catch (err) {
    toast(errorText(err), "error");
  } finally {
    A.responding = false;
    renderApproval();
  }
}

async function selectTask(id: string) {
  if (!id) return;
  if (id === A.activeId) {
    A.viewingId = id;
    renderAll();
    return;
  }
  if (id === A.viewingId && A.viewed.task) return;
  A.viewingId = id;
  A.viewed = emptyView();
  renderAll();
  try {
    const detail = await invoke<AgentTaskDetail>("get_agent_task", { taskId: id });
    if (A.viewingId !== id) return;
    const view = viewFromDetail(detail);
    if (detail.running) {
      A.activeId = id;
      A.live = view;
      A.live.running = true;
    } else {
      A.viewed = view;
    }
    renderAll();
  } catch (err) {
    if (A.viewingId === id) {
      A.viewingId = "";
      A.viewed = emptyView();
      toast(errorText(err), "error");
      renderAll();
    }
  }
}

async function deleteTask(id: string) {
  if (!id) return;
  try {
    await invoke("delete_agent_task", { taskId: id });
    if (A.viewingId === id) {
      A.viewingId = "";
      A.viewed = emptyView();
    }
    if (A.activeId === id) {
      A.activeId = "";
      A.live = emptyView();
    }
    A.history = A.history.filter((task) => task.id !== id);
    renderAll();
    void loadHistory();
  } catch (err) {
    toast(errorText(err), "error");
  }
}

async function clearHistory() {
  try {
    await invoke("clear_agent_tasks");
    A.history = [];
    if (A.viewingId && A.viewingId !== A.activeId) {
      A.viewingId = "";
      A.viewed = emptyView();
    }
    renderAll();
    toast("Task history cleared.");
  } catch (err) {
    toast(errorText(err), "error");
  }
}

// ---------------------------------------------------------------------------
// Tabs
// ---------------------------------------------------------------------------

function setTab(tab: AgentTab) {
  A.tab = tab;
  document.querySelectorAll<HTMLButtonElement>(".agent-tab").forEach((button) => {
    const active = button.dataset.tab === tab;
    button.classList.toggle("is-active", active);
    button.setAttribute("aria-selected", String(active));
    button.tabIndex = active ? 0 : -1;
  });
  document.querySelectorAll<HTMLElement>(".agent-tab-panel").forEach((panel) => {
    panel.hidden = panel.id !== `agent-tab-${tab}`;
  });
  if (tab === "run") {
    void loadHistoryAndAdopt();
  } else if (tab === "mcp") {
    void loadMcp();
  } else if (tab === "audit") {
    void loadAudit();
  }
}

// ---------------------------------------------------------------------------
// MCP server management
// ---------------------------------------------------------------------------

function showMcpError(message: string) {
  const el = $("#mcp-error");
  if (!el) return;
  el.hidden = !message;
  el.textContent = message;
}

function resetMcpForm() {
  const id = $<HTMLInputElement>("#mcp-id");
  if (id) id.value = "";
  const name = $<HTMLInputElement>("#mcp-name");
  if (name) name.value = "";
  const command = $<HTMLInputElement>("#mcp-command");
  if (command) command.value = "";
  const args = $<HTMLTextAreaElement>("#mcp-args");
  if (args) args.value = "";
  const enabled = $<HTMLInputElement>("#mcp-enabled");
  if (enabled) enabled.checked = true;
  const title = $("#mcp-form-title");
  if (title) title.textContent = "Add MCP server";
  const reset = $<HTMLButtonElement>("#mcp-reset");
  if (reset) reset.hidden = true;
  showMcpError("");
}

function quoteArg(value: string): string {
  return /[\s"']/.test(value) ? `"${value.replace(/\\/g, "\\\\").replace(/"/g, '\\"')}"` : value;
}

function editServer(id: string) {
  const server = A.mcp.find((item) => item.id === id);
  if (!server) return;
  const idEl = $<HTMLInputElement>("#mcp-id");
  if (idEl) idEl.value = server.id;
  const name = $<HTMLInputElement>("#mcp-name");
  if (name) name.value = server.name;
  const command = $<HTMLInputElement>("#mcp-command");
  if (command) command.value = server.command;
  const args = $<HTMLTextAreaElement>("#mcp-args");
  if (args) args.value = server.args.map(quoteArg).join(" ");
  const enabled = $<HTMLInputElement>("#mcp-enabled");
  if (enabled) enabled.checked = server.enabled;
  const title = $("#mcp-form-title");
  if (title) title.textContent = "Edit MCP server";
  const reset = $<HTMLButtonElement>("#mcp-reset");
  if (reset) reset.hidden = false;
  showMcpError("");
  const form = $("#mcp-form");
  form?.scrollIntoView({ block: "nearest", behavior: "smooth" });
  name?.focus({ preventScroll: true });
}

async function submitMcpForm() {
  if (A.mcpBusy) return;
  const id = $<HTMLInputElement>("#mcp-id")?.value.trim() ?? "";
  const name = $<HTMLInputElement>("#mcp-name")?.value.trim() ?? "";
  const command = $<HTMLInputElement>("#mcp-command")?.value.trim() ?? "";
  const argsText = $<HTMLTextAreaElement>("#mcp-args")?.value ?? "";
  const enabled = $<HTMLInputElement>("#mcp-enabled")?.checked ?? true;
  if (!name) {
    showMcpError("Give the MCP server a name.");
    $<HTMLInputElement>("#mcp-name")?.focus();
    return;
  }
  if (!command) {
    showMcpError("Enter the command that starts the MCP server.");
    $<HTMLInputElement>("#mcp-command")?.focus();
    return;
  }
  showMcpError("");
  A.mcpBusy = "form";
  renderMcp();
  const saveBtn = $<HTMLButtonElement>("#mcp-save-btn");
  if (saveBtn) saveBtn.disabled = true;
  try {
    const views = await invoke<McpServerView[]>("mcp_save_server", {
      request: { id: id || null, name, command, argsText, enabled },
    });
    A.mcp = views;
    A.mcpLoaded = true;
    A.mcpError = "";
    const saved = id
      ? views.find((item) => item.id === id)
      : views.find((item) => item.name === name && item.command === command);
    resetMcpForm();
    if (saved?.status === "error") {
      toast(`Saved, but could not connect: ${saved.error ?? "unknown error"}`, "error");
    } else {
      toast(id ? "MCP server updated." : "MCP server added.", "ok");
    }
  } catch (err) {
    showMcpError(errorText(err));
  } finally {
    A.mcpBusy = "";
    if (saveBtn) saveBtn.disabled = false;
    renderMcp();
  }
}

async function refreshServer(id: string) {
  if (A.mcpBusy) return;
  A.mcpBusy = id;
  renderMcp();
  try {
    A.mcp = await invoke<McpServerView[]>("mcp_refresh_server", { id });
    A.mcpError = "";
    const server = A.mcp.find((item) => item.id === id);
    if (server?.status === "error") {
      toast(`Could not connect: ${server.error ?? "unknown error"}`, "error");
    } else if (server?.status === "connected") {
      const count = server.tools.length;
      toast(`Connected to ${server.name} — ${count} ${count === 1 ? "tool" : "tools"}.`, "ok");
    } else if (server?.status === "disabled") {
      toast("This server is disabled. Edit it and enable it to connect.");
    }
  } catch (err) {
    toast(errorText(err), "error");
  } finally {
    A.mcpBusy = "";
    renderMcp();
  }
}

async function removeServer(id: string) {
  if (A.mcpBusy) return;
  A.mcpBusy = id;
  renderMcp();
  try {
    A.mcp = await invoke<McpServerView[]>("mcp_remove_server", { id });
    A.mcpError = "";
    const formId = $<HTMLInputElement>("#mcp-id")?.value.trim();
    if (formId === id) resetMcpForm();
    toast("MCP server removed.");
  } catch (err) {
    toast(errorText(err), "error");
  } finally {
    A.mcpBusy = "";
    renderMcp();
  }
}

// ---------------------------------------------------------------------------
// Action handling
// ---------------------------------------------------------------------------

async function handleAgentAction(action: string, target: HTMLElement): Promise<void> {
  switch (action) {
    case "agent-tab": {
      const tab = target.dataset.tab;
      if (tab === "run" || tab === "manual" || tab === "mcp" || tab === "audit") setTab(tab);
      break;
    }
    case "agent-start":
      await startTask();
      break;
    case "agent-stop":
      await stopTask();
      break;
    case "agent-approve":
    case "agent-approve-all":
    case "agent-reject": {
      const actionId = Number(target.dataset.actionId);
      if (!Number.isFinite(actionId) || actionId <= 0) break;
      const decision =
        action === "agent-approve" ? "approve" : action === "agent-approve-all" ? "approve_all" : "reject";
      await respondApproval(decision, actionId);
      break;
    }
    case "agent-show-shot": {
      const seq = Number(target.dataset.seq);
      const view = displayView();
      if (Number.isFinite(seq) && view.images.has(seq)) {
        view.currentShotSeq = seq;
        renderShot();
        renderTimeline();
      }
      break;
    }
    case "agent-select": {
      const id = target.dataset.id;
      if (id) await selectTask(id);
      break;
    }
    case "agent-delete": {
      const id = target.dataset.id;
      if (id) await deleteTask(id);
      break;
    }
    case "agent-clear":
      await clearHistory();
      break;
    case "agent-refresh":
      await loadHistory();
      scheduleAuditRefresh();
      break;
    case "audit-refresh":
      await loadAudit();
      break;
    case "mcp-reset":
      resetMcpForm();
      break;
    case "mcp-edit": {
      const id = target.dataset.id;
      if (id) editServer(id);
      break;
    }
    case "mcp-remove": {
      const id = target.dataset.id;
      if (id) await removeServer(id);
      break;
    }
    case "mcp-refresh": {
      const id = target.dataset.id;
      if (id) await refreshServer(id);
      break;
    }
    default:
      break;
  }
}

// ---------------------------------------------------------------------------
// Agent settings form (inside #settings-dialog)
// ---------------------------------------------------------------------------

function ensureProviderOption(select: HTMLSelectElement, value: string) {
  if (!value) return;
  if (!Array.from(select.options).some((option) => option.value === value)) {
    const option = document.createElement("option");
    option.value = value;
    option.textContent = PROVIDERS[value]?.label ?? value;
    select.appendChild(option);
  }
}

function populateAgentForm(view: AgentConfigView) {
  const useChat = $<HTMLInputElement>("#setting-agent-use-chat");
  if (useChat) useChat.checked = view.useChatModel;
  const providerSelect = $<HTMLSelectElement>("#setting-agent-provider");
  if (providerSelect) {
    if (view.provider) {
      ensureProviderOption(providerSelect, view.provider);
      providerSelect.value = view.provider;
    } else if (!providerSelect.value) {
      providerSelect.value = "gemini";
    }
  }
  const model = $<HTMLInputElement>("#setting-agent-model");
  if (model) model.value = view.model;
  const url = $<HTMLInputElement>("#setting-agent-url");
  if (url) url.value = view.baseUrl;
  const key = $<HTMLInputElement>("#setting-agent-key");
  if (key) {
    key.value = "";
    key.placeholder = view.hasApiKey ? "••••••••••••" : "Paste API key";
  }
  const approval = $<HTMLSelectElement>("#setting-agent-approval");
  if (approval) approval.value = view.approvalMode === "auto" ? "auto" : "ask";
  const steps = $<HTMLInputElement>("#setting-agent-steps");
  if (steps) steps.value = String(view.maxSteps);
  const vision = $<HTMLInputElement>("#setting-agent-vision");
  if (vision) vision.checked = view.sendScreenshots;
  syncAgentSettingsFields();
}

export function syncAgentSettingsFields() {
  const useChat = $<HTMLInputElement>("#setting-agent-use-chat")?.checked ?? true;
  const providerSelect = $<HTMLSelectElement>("#setting-agent-provider");
  const model = $<HTMLInputElement>("#setting-agent-model");
  const url = $<HTMLInputElement>("#setting-agent-url");
  const key = $<HTMLInputElement>("#setting-agent-key");
  for (const control of [providerSelect, model, url, key]) {
    if (control instanceof HTMLInputElement || control instanceof HTMLSelectElement) control.disabled = useChat;
  }
  const grid = $("#agent-settings-fields");
  if (grid) grid.classList.toggle("is-locked", useChat);
  const hint = $("#setting-agent-key-hint");
  if (hint) {
    if (useChat) {
      hint.textContent = "Uses the chat provider's key";
    } else {
      const provider = providerSelect?.value ?? "";
      const baseUrl = url?.value.trim() ?? "";
      if (provider && !providerNeedsKey(provider, baseUrl)) {
        hint.textContent = "Not needed for this provider";
      } else if (provider && A.config?.hasApiKey && A.config.provider === provider) {
        hint.textContent = "Saved — leave blank to keep it";
      } else {
        hint.textContent = "Stored in Windows Credential Manager";
      }
    }
  }
}

export async function loadAgentSettingsForm(): Promise<void> {
  try {
    A.config = await invoke<AgentConfigView>("get_agent_settings");
    A.configError = "";
    A.configLoaded = true;
    populateAgentForm(A.config);
  } catch (err) {
    A.configError = errorText(err);
    const hint = $("#setting-agent-key-hint");
    if (hint) hint.textContent = "Could not load agent settings";
  }
  renderModelLine();
}

function applyAgentProviderPreset() {
  const providerSelect = $<HTMLSelectElement>("#setting-agent-provider");
  const model = $<HTMLInputElement>("#setting-agent-model");
  const url = $<HTMLInputElement>("#setting-agent-url");
  if (!providerSelect || !model || !url) return;
  const provider = providerSelect.value;
  const preset = PROVIDERS[provider];
  if (preset && provider !== "custom") {
    model.value = preset.model;
    url.value = preset.baseUrl;
  } else if (provider === "custom" && !url.value.trim()) {
    url.value = "https://api.openai.com/v1";
  }
}

export function validateAgentSettingsForm(): string | null {
  const stepsRaw = $<HTMLInputElement>("#setting-agent-steps")?.value.trim() ?? "";
  const steps = Number(stepsRaw);
  if (!stepsRaw || !Number.isInteger(steps) || steps < 1 || steps > 40) {
    return "Agent max steps must be a whole number between 1 and 40.";
  }
  const useChat = $<HTMLInputElement>("#setting-agent-use-chat")?.checked ?? true;
  if (useChat) return null;
  const provider = $<HTMLSelectElement>("#setting-agent-provider")?.value ?? "";
  const model = $<HTMLInputElement>("#setting-agent-model")?.value.trim() ?? "";
  const baseUrl = $<HTMLInputElement>("#setting-agent-url")?.value.trim() ?? "";
  if (!provider) return "Choose an agent provider.";
  if (!model) return "Enter a model name for the agent.";
  if (!baseUrl) return "Enter the agent provider's base URL.";
  try {
    const parsed = new URL(baseUrl);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
      return "The agent base URL must start with http:// or https://.";
    }
  } catch {
    return "The agent base URL is not a valid URL.";
  }
  return null;
}

export async function saveAgentSettingsFromForm(): Promise<void> {
  const message = validateAgentSettingsForm();
  if (message) throw new Error(message);
  const steps = Number($<HTMLInputElement>("#setting-agent-steps")?.value.trim() ?? "20");
  const config: AgentConfig = {
    useChatModel: $<HTMLInputElement>("#setting-agent-use-chat")?.checked ?? true,
    provider: $<HTMLSelectElement>("#setting-agent-provider")?.value ?? "",
    model: $<HTMLInputElement>("#setting-agent-model")?.value.trim() ?? "",
    baseUrl: $<HTMLInputElement>("#setting-agent-url")?.value.trim() ?? "",
    approvalMode: $<HTMLSelectElement>("#setting-agent-approval")?.value === "auto" ? "auto" : "ask",
    maxSteps: Math.min(40, Math.max(1, Math.round(steps))),
    sendScreenshots: $<HTMLInputElement>("#setting-agent-vision")?.checked ?? true,
  };
  const apiKey = $<HTMLInputElement>("#setting-agent-key")?.value.trim() ?? "";
  const view = await invoke<AgentConfigView>("save_agent_settings", {
    request: { config, apiKey: apiKey || null },
  });
  A.config = view;
  A.configError = "";
  A.configLoaded = true;
  if (A.error) {
    A.error = "";
    renderError();
  }
  populateAgentForm(view);
  renderModelLine();
}

// ---------------------------------------------------------------------------
// Public hooks used by main.ts
// ---------------------------------------------------------------------------

export function setAgentChatContext(context: ChatContext) {
  chat = context;
  renderModelLine();
}

/** Refresh state-dependent controls (emergency stop, task running) from main. */
export function syncAgentUi() {
  renderModelLine();
  renderButtons();
}

/** Called when the agent panel becomes visible. */
export function agentPanelOpened() {
  if (!A.configLoaded) void loadConfig();
  void loadHistoryAndAdopt();
  void loadMcp();
  void loadAudit();
  renderAll();
  if (A.tab === "run") {
    window.setTimeout(() => {
      const goal = $<HTMLTextAreaElement>("#agent-goal");
      if (goal && A.tab === "run" && !(A.activeId && A.live.running)) {
        goal.focus({ preventScroll: true });
      }
    }, 80);
  }
}

export async function initAgentUi(deps: { toast: ToastFn; isEmergency: () => boolean }) {
  toast = deps.toast;
  isEmergency = deps.isEmergency;

  document.addEventListener("click", (event) => {
    const origin = event.target as HTMLElement | null;
    const target = origin?.closest<HTMLElement>("[data-action]");
    if (!target) return;
    const action = target.dataset.action || "";
    if (!AGENT_ACTIONS.has(action)) return;
    void handleAgentAction(action, target);
  });

  document.addEventListener("submit", (event) => {
    const form = event.target;
    if (form instanceof HTMLFormElement && form.id === "mcp-form") {
      event.preventDefault();
      void submitMcpForm();
    }
  });

  document.addEventListener("change", (event) => {
    const target = event.target;
    if (!(target instanceof HTMLElement)) return;
    if (target.id === "setting-agent-use-chat") {
      const useChat = (target as HTMLInputElement).checked;
      if (!useChat) {
        const model = $<HTMLInputElement>("#setting-agent-model");
        const url = $<HTMLInputElement>("#setting-agent-url");
        if (model && !model.value.trim()) applyAgentProviderPreset();
        else if (url && !url.value.trim()) applyAgentProviderPreset();
      }
      syncAgentSettingsFields();
    } else if (target.id === "setting-agent-provider") {
      const useChat = $<HTMLInputElement>("#setting-agent-use-chat")?.checked ?? true;
      if (!useChat) applyAgentProviderPreset();
      syncAgentSettingsFields();
    }
  });

  document.addEventListener("input", (event) => {
    const target = event.target;
    if (target instanceof HTMLInputElement && target.id === "setting-agent-url") {
      syncAgentSettingsFields();
    }
  });

  document.addEventListener("keydown", (event) => {
    const target = event.target as HTMLElement | null;
    if (!target) return;
    if (target.id === "agent-goal" && event.key === "Enter" && !event.shiftKey && !event.altKey && !event.isComposing) {
      event.preventDefault();
      void startTask();
      return;
    }
    const tablist = target.closest(".agent-tabs");
    if (tablist && ["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)) {
      const tabs: AgentTab[] = ["run", "manual", "mcp", "audit"];
      const current = tabs.indexOf(A.tab);
      let next = current;
      if (event.key === "ArrowLeft") next = (current + tabs.length - 1) % tabs.length;
      else if (event.key === "ArrowRight") next = (current + 1) % tabs.length;
      else if (event.key === "Home") next = 0;
      else next = tabs.length - 1;
      event.preventDefault();
      setTab(tabs[next]);
      $(`#agent-tab-btn-${tabs[next]}`)?.focus();
    }
  });

  await listen<AgentEvent>("rai://agent", (event) => {
    handleLiveEvent(event.payload);
  });
  document.querySelectorAll<HTMLButtonElement>(".agent-tab").forEach((button) => {
    button.tabIndex = button.classList.contains("is-active") ? 0 : -1;
  });
  await loadConfig();
  renderAll();
}
