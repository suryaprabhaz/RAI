import "./style.css";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { open as openFileDialog } from "@tauri-apps/plugin-dialog";
import {
  LANGUAGES,
  PROVIDERS,
  escapeHtml,
  providerNeedsKey,
  type Theme,
} from "./config";
import { bloomSvg } from "./bloom";
import { icon } from "./icons";
import { renderMarkdown } from "./markdown";
import { buildShellHtml } from "./shell";
import { openCommandPalette, type CommandItem } from "./command-palette";
import {
  agentPanelOpened,
  initAgentUi,
  loadAgentSettingsForm,
  saveAgentSettingsFromForm,
  setAgentChatContext,
  startAgentTaskFromText,
  steerRunningAgent,
  syncAgentUi,
  validateAgentSettingsForm,
} from "./agent-ui";

type Role = "user" | "assistant" | "system";
type Conversation = { id: string; title: string; updatedAt: string };
type Message = {
  id: string;
  role: Role;
  content: string;
  displayContent: string | null;
  createdAt: string;
};
type Settings = {
  provider: string;
  model: string;
  baseUrl: string;
  theme: Theme;
  sendOnEnter: boolean;
  language: string;
  autoSpeak: boolean;
  wakeMode: boolean;
};
type SettingsView = Settings & { hasApiKey: boolean };
type ChatGptStatus = { connected: boolean; email?: string; expiresAt?: number; scopes: string[] };
type MemoryItem = { id: string; content: string; createdAt: string };
type LocalIntentPreview = {
  kind: string;
  label: string;
  detail: string;
  caution: string | null;
};
type ComputerResult = { executed: boolean; dryRun: boolean; summary: string };
type OrbState = "idle" | "listening" | "thinking" | "speaking";
type Panel = "none" | "memory" | "agent";
type Tone = "info" | "ok" | "error";
type PendingIntent = {
  command: string;
  preview: LocalIntentPreview;
  status: "pending" | "running" | "failed";
  error?: string;
  messageId: string;
};
type Attachment = { name: string; path: string; text: string };
type AgentState = {
  activeWindow: string;
  windowChecked: boolean;
  screen: string;
  capturedAt: string;
  result: { text: string; tone: Tone } | null;
  busy: boolean;
};

interface SpeechAlternative {
  transcript: string;
}
interface SpeechResult {
  isFinal: boolean;
  length: number;
  0: SpeechAlternative;
}
interface SpeechResultEvent {
  resultIndex: number;
  results: ArrayLike<SpeechResult>;
}
interface SpeechErrorEvent {
  error: string;
}
interface SpeechRecognitionInstance {
  lang: string;
  continuous: boolean;
  interimResults: boolean;
  maxAlternatives: number;
  phrases?: Array<{ phrase: string; boost: number }>;
  processLocally?: boolean;
  onresult: ((event: SpeechResultEvent) => void) | null;
  onerror: ((event: SpeechErrorEvent) => void) | null;
  onend: (() => void) | null;
  start(): void;
  stop(): void;
}

const S = {
  settings: null as unknown as SettingsView,
  conversations: [] as Conversation[],
  activeId: "",
  messages: [] as Message[],
  search: "",
  sidebarCollapsed: false,
  confirmDeleteId: "",
  renamingId: "",
  orb: "idle" as OrbState,
  listening: false,
  listeningWake: false,
  liveTranscript: "",
  generating: false,
  streamConvId: "",
  streamMsgId: "",
  streaming: "",
  speakingId: "",
  pendingIntent: null as PendingIntent | null,
  attachment: null as Attachment | null,
  error: null as string | null,
  notice: null as string | null,
  panel: "none" as Panel,
  floating: false,
  emergency: false,
  savingSettings: false,
  memories: [] as MemoryItem[],
  memoryError: "",
  agent: {
    activeWindow: "",
    windowChecked: false,
    screen: "",
    capturedAt: "",
    result: null,
    busy: false,
  } as AgentState,
  toasts: [] as { id: number; text: string; tone: Tone }[],
};

let recognition: SpeechRecognitionInstance | null = null;
let submitting = false;
let lastEscape = 0;
let toastSeq = 0;
let chatGptStatus: ChatGptStatus = { connected: false, scopes: [] };

const SUGGESTIONS = [
  { text: "Open Notepad", icon: "external" },
  { text: "Open Calculator", icon: "external" },
  { text: "Search Windows 11 tips", icon: "search" },
  { text: "Mute volume", icon: "speaker" },
];

const ATTACHMENT_EXTENSIONS = [
  "txt", "md", "csv", "json", "log", "rs", "py", "ts", "tsx", "js", "jsx",
  "html", "css", "toml", "yaml", "yml", "sql", "xml",
];

const app = document.querySelector<HTMLDivElement>("#app")!;
const $ = <T extends Element = HTMLElement>(selector: string): T | null =>
  document.querySelector<T>(selector);

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

function settingsPayload(): Settings {
  const s = S.settings;
  return {
    provider: s.provider,
    model: s.model,
    baseUrl: s.baseUrl,
    theme: s.theme,
    sendOnEnter: s.sendOnEnter,
    language: s.language,
    autoSpeak: s.autoSpeak,
    wakeMode: s.wakeMode,
  };
}

function applyTheme() {
  document.documentElement.dataset.theme = S.settings?.theme === "light" ? "light" : "dark";
}

async function toggleTheme() {
  if (!S.settings) return;
  const next: Theme = S.settings.theme === "light" ? "dark" : "light";
  S.settings = { ...S.settings, theme: next };
  applyTheme();
  try {
    await invoke("save_settings", { request: { settings: settingsPayload(), apiKey: null } });
  } catch (err) {
    toast(String(err), "error");
  }
}

function activeTitle(): string {
  return S.conversations.find((c) => c.id === S.activeId)?.title || "New session";
}

function titleFor(content: string): string {
  const clean = content.trim().replace(/\s+/g, " ");
  return clean.length > 64 ? `${clean.slice(0, 64)}…` : clean || "New conversation";
}

function relativeTime(iso: string): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return "";
  const now = new Date();
  const startOfToday = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const time = date.getTime();
  if (time >= startOfToday) {
    return date.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  }
  if (time >= startOfToday - 86_400_000) return "Yesterday";
  return date.toLocaleDateString([], { month: "short", day: "numeric" });
}

function displayText(message: Message): string {
  return message.displayContent ?? message.content;
}

function typingDotsHtml(): string {
  return '<span class="typing" aria-label="RAI is composing"><i></i><i></i><i></i></span>';
}

function toast(text: string, tone: Tone = "info") {
  toastSeq += 1;
  const id = toastSeq;
  S.toasts = [...S.toasts.slice(-2), { id, text, tone }];
  renderToasts();
  window.setTimeout(() => {
    S.toasts = S.toasts.filter((t) => t.id !== id);
    renderToasts();
  }, tone === "error" ? 4600 : 3200);
}

function renderToasts() {
  const root = $("#toast-root");
  if (!root) return;
  root.innerHTML = S.toasts
    .map((t) => `<div class="toast ${t.tone}" role="status">${escapeHtml(t.text)}</div>`)
    .join("");
}

function focusPrompt() {
  const prompt = $<HTMLTextAreaElement>("#prompt");
  if (prompt && !prompt.disabled) prompt.focus();
}

function autosizePrompt() {
  const prompt = $<HTMLTextAreaElement>("#prompt");
  if (!prompt) return;
  prompt.style.height = "auto";
  const next = Math.min(prompt.scrollHeight, 168);
  prompt.style.height = `${next}px`;
  prompt.style.overflowY = prompt.scrollHeight > 168 ? "auto" : "hidden";
}

function scrollToBottom(force = false) {
  const stage = $("#stage");
  if (!stage) return;
  requestAnimationFrame(() => {
    if (force) {
      stage.scrollTop = stage.scrollHeight;
      return;
    }
    if (stage.scrollHeight - stage.scrollTop - stage.clientHeight < 220) {
      stage.scrollTop = stage.scrollHeight;
    }
  });
}

async function copyText(text: string): Promise<boolean> {
  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    // Fall through to the legacy path below.
  }
  try {
    const area = document.createElement("textarea");
    area.value = text;
    area.setAttribute("readonly", "");
    area.style.position = "fixed";
    area.style.opacity = "0";
    document.body.appendChild(area);
    area.select();
    const ok = document.execCommand("copy");
    area.remove();
    return ok;
  } catch {
    return false;
  }
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

function renderConversationList() {
  const list = $("#conv-list");
  if (!list) return;
  const query = S.search.trim().toLowerCase();
  const items = S.conversations.filter(
    (c) => !query || (c.title || "New conversation").toLowerCase().includes(query),
  );
  if (!items.length) {
    list.innerHTML = `<div class="list-empty">${query ? "No sessions match your search." : "No sessions yet. Start one below."}</div>`;
    return;
  }
  list.innerHTML = items
    .map((c) => {
      const active = c.id === S.activeId;
      const id = escapeHtml(c.id);
      if (S.confirmDeleteId === c.id) {
        return `<div class="conv-item confirming">
          <div class="conv-confirm">
            <span>Delete “${escapeHtml(c.title || "New conversation")}”?</span>
            <div class="conv-confirm-actions">
              <button type="button" class="mini-btn" data-action="delete-cancel">Keep</button>
              <button type="button" class="mini-btn danger" data-action="delete-confirm" data-id="${id}">Delete</button>
            </div>
          </div>
        </div>`;
      }
      if (S.renamingId === c.id) {
        return `<div class="conv-item renaming">
          <input class="conv-rename-input" type="text" value="${escapeHtml(c.title || "New conversation")}" data-action="rename-input" data-id="${id}" aria-label="Rename conversation" maxlength="120">
          <button type="button" class="mini-btn" data-action="rename-cancel" data-id="${id}">Cancel</button>
          <button type="button" class="mini-btn" data-action="rename-commit" data-id="${id}">Save</button>
        </div>`;
      }
      return `<div class="conv-item ${active ? "active" : ""}">
        <button type="button" class="conv-open" data-action="select-conv" data-id="${id}" title="${escapeHtml(c.title || "New conversation")}">
          <span class="conv-title-text">${escapeHtml(c.title || "New conversation")}</span>
        </button>
        <span class="conv-time">${escapeHtml(relativeTime(c.updatedAt))}</span>
        <button type="button" class="conv-rename" data-action="ask-rename" data-id="${id}" aria-label="Rename session" title="Rename session">${icon("pencil", 14)}</button>
        <button type="button" class="conv-del" data-action="ask-delete" data-id="${id}" aria-label="Delete session" title="Delete session">${icon("trash", 14)}</button>
      </div>`;
    })
    .join("");
}

function renderProviderLine() {
  const el = $("#provider-line");
  if (!el) return;
  const preset = PROVIDERS[S.settings.provider];
  const name = preset?.label ?? S.settings.provider;
  const needsKey = providerNeedsKey(S.settings.provider, S.settings.baseUrl);
  const status = !needsKey
    ? preset?.local
      ? "Local model"
      : "Local endpoint"
    : S.settings.hasApiKey
      ? "Key saved"
      : "Key needed";
  const dot = !needsKey || S.settings.hasApiKey ? "ok" : "warn";
  el.innerHTML = `<span class="status-dot ${dot}" aria-hidden="true"></span><span class="provider-text" title="${escapeHtml(name)} · ${escapeHtml(S.settings.model)}"><strong>${escapeHtml(name)}</strong><span>${escapeHtml(status)} · ${escapeHtml(S.settings.model)}</span></span>`;
}

function updateSidebarChrome() {
  const shell = $("#app-shell");
  if (shell) shell.classList.toggle("side-collapsed", S.sidebarCollapsed);
  const title = $("#conv-title");
  if (title) title.textContent = activeTitle();
  renderConversationList();
  renderProviderLine();
  document.querySelectorAll<HTMLElement>('[data-action="emergency"]').forEach((el) => {
    el.classList.toggle("is-stopped", S.emergency);
  });
  const sideLabel = $("#side-emergency-label");
  if (sideLabel) sideLabel.textContent = S.emergency ? "Reset stop" : "Emergency stop";
  const sideEmergency = $("#side-emergency");
  if (sideEmergency) sideEmergency.title = S.emergency ? "Reset emergency stop" : "Emergency stop (or press Esc twice)";
  const stopBanner = $("#stop-banner");
  if (stopBanner) stopBanner.hidden = !S.emergency;
}

function orbLabel(): string {
  if (S.orb === "listening") return S.listeningWake ? "Listening for “Hey RAI”" : "Listening";
  if (S.orb === "thinking") return "Thinking";
  if (S.orb === "speaking") return "Speaking";
  return "Ready";
}

function updateFloatingCaption() {
  const caption = $("#float-caption");
  if (!caption) return;
  let text = "";
  if (S.listening) text = S.liveTranscript.trim();
  else if (S.generating && S.streaming) text = S.streaming.replace(/\s+/g, " ").trim().slice(-110);
  caption.textContent = text;
  caption.hidden = !text;
}

function updateOverlay() {
  const label = orbLabel();
  const active = S.orb !== "idle";
  const primaryIcon = active ? icon("square", 12) : icon("mic", 13);
  const primaryLabel = active
    ? S.orb === "listening"
      ? "Stop listening"
      : S.orb === "thinking"
        ? "Stop generating"
        : "Stop speaking"
    : "Voice input";

  const capsule = $("#overlay-capsule");
  const slot = $("#overlay-slot");
  const capsuleLabel = $("#capsule-label");
  const capsuleBtn = $("#capsule-btn");
  if (capsule) capsule.dataset.state = S.orb;
  if (slot) slot.classList.toggle("is-active", active);
  if (capsuleLabel) capsuleLabel.textContent = label;
  if (capsuleBtn) {
    capsuleBtn.innerHTML = primaryIcon;
    capsuleBtn.title = primaryLabel;
    capsuleBtn.setAttribute("aria-label", primaryLabel);
  }

  const pill = $("#float-pill");
  const floatLabel = $("#float-label");
  const floatBtn = $("#float-btn");
  if (pill) pill.dataset.state = S.orb;
  if (floatLabel) floatLabel.textContent = label;
  if (floatBtn) {
    floatBtn.innerHTML = primaryIcon;
    floatBtn.title = primaryLabel;
    floatBtn.setAttribute("aria-label", primaryLabel);
  }

  const micBtn = $("#mic-btn");
  if (micBtn) {
    micBtn.classList.toggle("is-active", S.listening);
    micBtn.setAttribute("aria-pressed", String(S.listening));
  }
  const wakeBtn = document.querySelector<HTMLElement>('[data-action="toggle-wake"]');
  if (wakeBtn) {
    wakeBtn.classList.toggle("is-active", S.listeningWake);
    wakeBtn.setAttribute("aria-pressed", String(S.listeningWake));
  }

  const live = $("#live-caption");
  if (live) {
    const text = S.listening ? S.liveTranscript.trim() : "";
    live.textContent = text;
    live.hidden = !text;
  }
  updateFloatingCaption();
}

function lastAssistantId(): string {
  for (let index = S.messages.length - 1; index >= 0; index -= 1) {
    if (S.messages[index].role === "assistant") {
      return S.messages[index].id.startsWith("stream-") ? "" : S.messages[index].id;
    }
  }
  return "";
}

function messageHtml(message: Message): string {
  if (message.role === "user") {
    return `<article class="msg user" data-msg-id="${escapeHtml(message.id)}">
      <div class="bubble">${escapeHtml(displayText(message))}</div>
    </article>`;
  }
  const isStreaming = S.generating && message.id === S.streamMsgId;
  const content = isStreaming
    ? S.streaming
      ? `${renderMarkdown(S.streaming)}<span class="caret" aria-hidden="true"></span>`
      : typingDotsHtml()
    : renderMarkdown(message.content);
  const speaking = S.speakingId === message.id;
  const isLast = !isStreaming && message.id === lastAssistantId();
  const actions = isStreaming
    ? ""
    : `<div class="msg-actions">
        <button type="button" class="ghost-btn" data-action="copy-msg" data-id="${escapeHtml(message.id)}">${icon("copy", 14)}<span>Copy</span></button>
        <button type="button" class="ghost-btn ${speaking ? "is-on" : ""}" data-action="speak-msg" data-id="${escapeHtml(message.id)}">${icon(speaking ? "square" : "speaker", 14)}<span>${speaking ? "Stop" : "Read aloud"}</span></button>
        ${isLast && !S.generating ? `<button type="button" class="ghost-btn" data-action="regenerate">${icon("refresh", 14)}<span>Regenerate</span></button>` : ""}
      </div>`;
  return `<article class="msg assistant ${isStreaming ? "is-streaming" : ""}" data-msg-id="${escapeHtml(message.id)}">
    <div class="msg-avatar">${bloomSvg("msg-bloom")}</div>
    <div class="msg-main">
      <div class="md"${isStreaming ? ' id="stream-body"' : ""}>${content}</div>
      ${actions}
    </div>
  </article>`;
}

function approvalHtml(): string {
  const pending = S.pendingIntent;
  if (!pending) return "";
  const { preview, status } = pending;
  const kindIcon =
    preview.kind === "search" ? "search" : preview.kind === "media" ? "speaker" : "external";
  const busy = status === "running";
  const kicker = status === "failed" ? "Action not completed" : busy ? "Running" : "Needs your approval";
  const actions = busy
    ? `<span class="working"><span class="spinner" aria-hidden="true"></span>Working…</span>`
    : status === "failed"
      ? `<button type="button" class="btn ghost" data-action="intent-cancel">Dismiss</button>
         <button type="button" class="btn primary" data-action="intent-approve">${icon("refresh", 14)}<span>Try again</span></button>`
      : `<button type="button" class="btn ghost" data-action="intent-cancel">Cancel</button>
         <button type="button" class="btn primary" data-action="intent-approve">${icon("check", 15)}<span>Approve &amp; run</span></button>`;
  return `<article class="approval" data-status="${status}" aria-live="polite">
    <div class="approval-icon">${icon(kindIcon, 18)}</div>
    <div class="approval-main">
      <span class="approval-kicker">${kicker}</span>
      <h3 class="approval-title">${escapeHtml(preview.label)}</h3>
      <p class="approval-detail">${escapeHtml(preview.detail)}</p>
      ${preview.caution ? `<p class="approval-caution">${icon("alert", 14)}<span>${escapeHtml(preview.caution)}</span></p>` : ""}
      ${status === "failed" && pending.error ? `<p class="approval-error">${icon("alert", 14)}<span>${escapeHtml(pending.error)}</span></p>` : ""}
      <div class="approval-actions">${actions}</div>
    </div>
  </article>`;
}

function alertHtml(): string {
  const parts: string[] = [];
  const last = S.messages[S.messages.length - 1];
  const canRetry = last?.role === "user" && !S.generating && Boolean(S.activeId);
  if (S.error) {
    const needsSettings = /api key|provider|model|settings/i.test(S.error);
    parts.push(`<div class="stage-alert error" role="alert">
      <div class="alert-icon">${icon("alert", 16)}</div>
      <div class="alert-main">
        <strong>That didn't go through</strong>
        <p>${escapeHtml(S.error)}</p>
        <div class="alert-actions">
          ${needsSettings ? `<button type="button" class="btn ghost small" data-action="open-settings">${icon("sliders", 13)}<span>Open settings</span></button>` : ""}
          ${canRetry ? `<button type="button" class="btn ghost small" data-action="regenerate">${icon("refresh", 13)}<span>Try again</span></button>` : ""}
        </div>
      </div>
      <button type="button" class="icon-btn tiny" data-action="dismiss-error" aria-label="Dismiss error">${icon("x", 14)}</button>
    </div>`);
  }
  if (S.notice) {
    parts.push(`<div class="stage-note" role="status">
      ${icon("info", 15)}
      <span>${escapeHtml(S.notice)}</span>
      ${canRetry ? `<button type="button" class="ghost-btn" data-action="regenerate">${icon("refresh", 13)}<span>Retry reply</span></button>` : ""}
      <button type="button" class="icon-btn tiny" data-action="dismiss-notice" aria-label="Dismiss notice">${icon("x", 13)}</button>
    </div>`);
  }
  return parts.join("");
}

function heroHtml(): string {
  return `<div class="hero">
    <div class="hero-orb">
      <span class="hero-ambient" aria-hidden="true"></span>
      ${bloomSvg("hero-bloom")}
    </div>
    <div class="hero-copy">
      <span class="hero-eyebrow">RAI · Your desktop copilot</span>
      <h1 class="hero-title">Hey, I'm RAI.</h1>
      <p class="hero-sub">Speak or type what you need. I can open apps, search the web, or think it through with you — and I always ask before acting.</p>
    </div>
    <div class="hero-try">
      <span class="hero-try-label">Try a command</span>
      <div class="hero-chips">
        ${SUGGESTIONS.map(
          (item) =>
            `<button type="button" class="chip" data-action="suggest" data-text="${escapeHtml(item.text)}">${icon(item.icon, 14)}<span>${escapeHtml(item.text)}</span></button>`,
        ).join("")}
      </div>
    </div>
  </div>`;
}

function transcript(messages: Message[]): string {
  return messages.filter(m => m.role === "user" || m.role === "assistant")
    .map(m => "## " + (m.role === "user" ? "You" : "RAI") + "\n\n" + displayText(m))
    .join("\n\n");
}

function updateStage() {
  const inner = $("#stage-inner");
  if (!inner) return;
  const hasContent =
    S.messages.length > 0 || S.pendingIntent !== null || S.generating || S.error !== null || S.notice !== null;
  if (!hasContent) {
    inner.innerHTML = heroHtml();
    return;
  }
  inner.innerHTML = `<div class="conversation">${S.messages.length && !S.generating ? `<div style="display:flex;align-items:center;justify-content:space-between;flex-wrap:wrap;padding:8px 0;border-bottom:1px solid #8884"><small>${S.messages.length} messages</small><button class="ghost-btn" type="button" data-action="copy-chat">${icon("copy",14)} Copy chat as Markdown</button></div>` : ""}${S.messages
    .map(messageHtml)
    .join("")}${approvalHtml()}${alertHtml()}</div>`;
}

// Batch token bursts so Markdown and layout run at most once per frame.
let streamFrame: number | undefined;

function updateStreamingDom() {
  streamFrame = undefined;
  const stage = $("#stage");
  const body = $("#stream-body");
  if (stage && body) {
    const stick = stage.scrollHeight - stage.scrollTop - stage.clientHeight < 180;
    body.innerHTML = S.streaming
      ? `${renderMarkdown(S.streaming)}<span class="caret" aria-hidden="true"></span>`
      : typingDotsHtml();
    if (stick) stage.scrollTop = stage.scrollHeight;
  }
  updateFloatingCaption();
}

function updateComposer() {
  const prompt = $<HTMLTextAreaElement>("#prompt");
  if (!prompt) return;
  prompt.disabled = S.emergency;
  prompt.placeholder = S.emergency
    ? "Emergency stop active — reset it to continue…"
    : "Ask RAI anything, or tell it what to do…";
  const attachBtn = $<HTMLButtonElement>("#attach-btn");
  if (attachBtn) attachBtn.disabled = S.generating || S.emergency;
  const sendBtn = $<HTMLButtonElement>("#send-btn");
  if (sendBtn) {
    if (S.generating) {
      sendBtn.classList.add("is-stop");
      sendBtn.innerHTML = icon("square", 14);
      sendBtn.title = "Stop generating";
      sendBtn.setAttribute("aria-label", "Stop generating");
      sendBtn.disabled = false;
    } else {
      sendBtn.classList.remove("is-stop");
      sendBtn.innerHTML = icon("arrow-up", 18);
      sendBtn.title = "Send";
      sendBtn.setAttribute("aria-label", "Send");
      sendBtn.disabled = S.emergency;
    }
  }
  const attachRow = $("#attach-row");
  if (attachRow) {
    if (S.attachment) {
      attachRow.hidden = false;
      const sizeKb = Math.max(1, Math.round(S.attachment.text.length / 1024));
      attachRow.innerHTML = `<span class="attach-chip">${icon("paperclip", 13)}<span class="attach-name">${escapeHtml(S.attachment.name)}</span><span class="attach-size">${sizeKb} KB</span><button type="button" class="attach-remove" data-action="remove-attachment" aria-label="Remove attachment" title="Remove attachment">${icon("x", 12)}</button></span>`;
    } else {
      attachRow.hidden = true;
      attachRow.innerHTML = "";
    }
  }
  const hint = $("#composer-hint");
  if (hint) {
    hint.textContent = S.generating
      ? "Generating a reply — stop to cancel."
      : S.listening
        ? S.listeningWake
          ? "Listening for “Hey RAI”…"
          : "Listening — speak now."
        : S.attachment
          ? "Attached text is sent with your next message."
          : "";
  }
  const keys = $("#composer-foot-keys");
  if (keys) {
    keys.textContent = S.settings.sendOnEnter
      ? "Enter to send · Shift+Enter for a new line · Esc Esc emergency stop"
      : "Ctrl+Enter to send · Enter for a new line · Esc Esc emergency stop";
  }
  const wakeBtn = document.querySelector<HTMLButtonElement>('[data-action="toggle-wake"]');
  if (wakeBtn) wakeBtn.disabled = S.emergency;
}

function updateMemory() {
  const list = $("#mem-list");
  if (!list) return;
  const errorEl = $("#mem-error");
  if (errorEl) {
    errorEl.hidden = !S.memoryError;
    errorEl.textContent = S.memoryError;
  }
  if (!S.memories.length) {
    list.innerHTML = `<div class="panel-empty">${icon("memory", 22)}<p>No memories yet. Add a preference, a name, or a fact RAI should keep in mind.</p></div>`;
    return;
  }
  list.innerHTML = S.memories
    .map(
      (m) => `<div class="mem-item">
        <p>${escapeHtml(m.content)}</p>
        <button type="button" class="icon-btn tiny" data-action="delete-memory" data-id="${escapeHtml(m.id)}" aria-label="Delete memory" title="Delete memory">${icon("trash", 14)}</button>
      </div>`,
    )
    .join("");
}

function updateAgent() {
  const activeWindow = $("#active-window");
  if (activeWindow) {
    activeWindow.textContent = S.agent.windowChecked
      ? S.agent.activeWindow || "No active window title"
      : "Not checked yet.";
  }
  const img = $<HTMLImageElement>("#snap-img");
  const empty = $("#snap-empty");
  if (img && empty) {
    if (S.agent.screen) {
      img.src = `data:image/png;base64,${S.agent.screen}`;
      img.hidden = false;
      empty.hidden = true;
    } else {
      img.hidden = true;
      img.removeAttribute("src");
      empty.hidden = false;
    }
  }
  const meta = $("#snap-meta");
  if (meta) {
    meta.textContent = S.agent.capturedAt ? `Primary display captured at ${S.agent.capturedAt}` : "";
  }
  const result = $("#agent-result");
  if (result) {
    if (S.agent.result) {
      result.hidden = false;
      result.textContent = S.agent.result.text;
      result.dataset.tone = S.agent.result.tone;
    } else {
      result.hidden = true;
      result.textContent = "";
      delete result.dataset.tone;
    }
  }
  const runBtn = $<HTMLButtonElement>("#agent-run");
  if (runBtn) runBtn.disabled = S.agent.busy || S.emergency;
  const captureBtn = document.querySelector<HTMLButtonElement>('[data-action="capture-screen"]');
  if (captureBtn) captureBtn.disabled = S.agent.busy;
  const refreshBtn = document.querySelector<HTMLButtonElement>('[data-action="refresh-window"]');
  if (refreshBtn) refreshBtn.disabled = S.agent.busy;
  syncAgentUi();
}

function updatePanels() {
  const memory = $("#panel-memory");
  if (memory) memory.hidden = S.panel !== "memory";
  const agent = $("#panel-agent");
  if (agent) agent.hidden = S.panel !== "agent";
  document.querySelectorAll<HTMLElement>('[data-action="toggle-panel"]').forEach((el) => {
    const active = el.dataset.panel === S.panel;
    el.classList.toggle("is-active", active);
    el.setAttribute("aria-pressed", String(active));
  });
  updateMemory();
  updateAgent();
}

function updateFloatingVisibility() {
  const shell = $("#app-shell");
  if (shell) shell.hidden = S.floating;
  const floatShell = $("#float-shell");
  if (floatShell) floatShell.hidden = !S.floating;
  document.body.classList.toggle("is-floating", S.floating);
}

function updateAll() {
  if (!S.settings) return;
  updateFloatingVisibility();
  updateSidebarChrome();
  updateOverlay();
  updateStage();
  updateComposer();
  updatePanels();
}

// ---------------------------------------------------------------------------
// Data loading
// ---------------------------------------------------------------------------

async function reloadConversations() {
  S.conversations = await invoke<Conversation[]>("list_conversations");
  updateSidebarChrome();
}

async function ensureConversation(): Promise<string> {
  if (S.activeId) return S.activeId;
  const conversation = await invoke<Conversation>("create_conversation");
  S.conversations.unshift(conversation);
  S.activeId = conversation.id;
  updateSidebarChrome();
  return conversation.id;
}

async function loadMemories() {
  try {
    S.memories = await invoke<MemoryItem[]>("list_memories");
    S.memoryError = "";
  } catch (err) {
    S.memoryError = String(err);
  }
  updateMemory();
}

// ---------------------------------------------------------------------------
// Prompting & generation
// ---------------------------------------------------------------------------

function blockReason(): string | null {
  if (S.emergency) return "Emergency stop is active. Reset it before continuing.";
  if (S.generating) return "RAI is still replying. Stop or wait for it to finish.";
  if (S.pendingIntent && S.pendingIntent.status !== "failed") {
    return "Approve or cancel the pending action first.";
  }
  return null;
}

async function submitPrompt(raw: string, fromVoice = false) {
  const clean = raw.trim();
  if (!clean || submitting) return;
  const blocked = blockReason();
  if (blocked) {
    toast(blocked);
    return;
  }
  // Voice is an agent command surface, not a second chat composer. If an
  // autonomous task is running, the utterance steers it; otherwise it starts
  // a new task and uses the same approval/timeline/safety path as the Agent
  // panel.
  if (fromVoice) {
    S.liveTranscript = "";
    updateOverlay();
    if (await steerRunningAgent(clean)) return;
    if (S.floating) await setFloating(false);
    await startAgentTaskFromText(clean);
    return;
  }
  submitting = true;
  try {
    S.error = null;
    S.notice = null;
    S.confirmDeleteId = "";
    if (fromVoice) {
      S.liveTranscript = "";
      updateOverlay();
    }
    const attachment = S.attachment;

    // Built-in local actions never run straight from a prompt: RAI first
    // shows exactly what would happen and waits for approval. Nothing is
    // persisted (or even created in the database) until the user approves.
    let preview: LocalIntentPreview | null = null;
    try {
      preview = await invoke<LocalIntentPreview>("plan_local_intent", { command: clean });
    } catch {
      preview = null;
    }

    if (preview) {
      S.attachment = null;
      S.pendingIntent = null;
      const messageId = `local-${Date.now()}`;
      S.messages.push({
        id: messageId,
        role: "user",
        content: clean,
        displayContent: clean,
        createdAt: new Date().toISOString(),
      });
      const existing = S.conversations.find((c) => c.id === S.activeId);
      if (existing && (!existing.title || existing.title === "New conversation")) {
        existing.title = titleFor(clean);
      }
      S.pendingIntent = { command: clean, preview, status: "pending", messageId };
      // Approvals live in the full window, so bring RAI back if the command
      // came in through the floating voice overlay.
      if (S.floating) await setFloating(false);
      updateComposer();
      updateSidebarChrome();
      updateStage();
      scrollToBottom(true);
      return;
    }

    let conversationId: string;
    try {
      conversationId = await ensureConversation();
    } catch (err) {
      S.error = String(err);
      updateStage();
      return;
    }
    S.attachment = null;
    S.pendingIntent = null;
    const messageId = `local-${Date.now()}`;
    S.messages.push({
      id: messageId,
      role: "user",
      content: clean,
      displayContent: clean,
      createdAt: new Date().toISOString(),
    });
    const conversation = S.conversations.find((c) => c.id === conversationId);
    if (conversation && (!conversation.title || conversation.title === "New conversation")) {
      conversation.title = titleFor(clean);
    }
    updateComposer();
    updateSidebarChrome();
    updateStage();
    scrollToBottom(true);
    await askProvider(conversationId, clean, attachment?.text ?? null);
  } finally {
    submitting = false;
  }
}

async function askProvider(conversationId: string, content: string, attachmentContext: string | null) {
  const streamMsgId = `stream-${Date.now()}`;
  S.generating = true;
  S.streamConvId = conversationId;
  S.streamMsgId = streamMsgId;
  S.streaming = "";
  S.speakingId = "";
  S.orb = "thinking";
  S.messages.push({
    id: streamMsgId,
    role: "assistant",
    content: "",
    displayContent: null,
    createdAt: new Date().toISOString(),
  });
  updateAll();
  scrollToBottom(true);
  try {
    await invoke("send_message", {
      request: {
        conversationId,
        content,
        attachmentContext,
        language: S.settings.language,
      },
    });
    await completeGeneration(conversationId);
  } catch (err) {
    await failGeneration(conversationId, err);
  }
}

async function regenerate() {
  if (S.generating || !S.activeId) return;
  const blocked = blockReason();
  if (blocked) {
    toast(blocked);
    return;
  }
  const conversationId = S.activeId;
  while (S.messages.length && S.messages[S.messages.length - 1].role === "assistant") {
    S.messages.pop();
  }
  if (!S.messages.some((m) => m.role === "user")) {
    toast("There is nothing to regenerate yet.");
    return;
  }
  S.error = null;
  S.notice = null;
  S.speakingId = "";
  S.pendingIntent = null;
  const streamMsgId = `stream-${Date.now()}`;
  S.generating = true;
  S.streamConvId = conversationId;
  S.streamMsgId = streamMsgId;
  S.streaming = "";
  S.orb = "thinking";
  S.messages.push({
    id: streamMsgId,
    role: "assistant",
    content: "",
    displayContent: null,
    createdAt: new Date().toISOString(),
  });
  updateAll();
  scrollToBottom(true);
  try {
    await invoke("regenerate_reply", { conversationId, language: S.settings.language });
    await completeGeneration(conversationId);
  } catch (err) {
    await failGeneration(conversationId, err);
  }
}

function resetGenerationState() {
  if (streamFrame !== undefined) cancelAnimationFrame(streamFrame);
  streamFrame = undefined;
  S.generating = false;
  S.streaming = "";
  S.streamMsgId = "";
  S.streamConvId = "";
}

async function completeGeneration(conversationId: string) {
  if (S.activeId === conversationId) {
    try {
      S.messages = await invoke<Message[]>("get_messages", { conversationId });
    } catch {
      // Preserve the streamed reply if refreshing the local history fails.
      const reply = S.messages.find((m) => m.id === S.streamMsgId);
      if (reply) reply.content = S.streaming;
    }
    S.orb = "idle";
  }
  resetGenerationState();
  await reloadConversations().catch(() => undefined);
  updateAll();
  scrollToBottom(true);
  if (S.activeId === conversationId && S.settings.autoSpeak) {
    const last = [...S.messages].reverse().find((m) => m.role === "assistant");
    if (last) speakText(last.content, last.id);
  }
}

async function failGeneration(conversationId: string, err: unknown) {
  const message = String(err);
  if (S.activeId === conversationId) {
    try {
      S.messages = await invoke<Message[]>("get_messages", { conversationId });
    } catch {
      S.messages = S.messages.filter((m) => !m.id.startsWith("stream-"));
    }
    S.orb = "idle";
    if (/generation stopped/i.test(message)) {
      S.notice = "Generation stopped. You can retry the reply whenever you're ready.";
    } else {
      S.error = message;
    }
  }
  resetGenerationState();
  await reloadConversations().catch(() => undefined);
  // Errors are shown in the full window where they can be read and fixed.
  if (S.floating && !/generation stopped/i.test(message)) {
    await setFloating(false);
  } else {
    updateAll();
  }
  scrollToBottom(true);
}

async function stopGeneration() {
  if (!S.generating) return;
  try {
    await invoke<boolean>("cancel_generation");
  } catch {
    // The active request will report back on its own.
  }
}

// ---------------------------------------------------------------------------
// Local intent approval
// ---------------------------------------------------------------------------

async function approveIntent() {
  const pending = S.pendingIntent;
  if (!pending || pending.status === "running") return;
  if (S.emergency) {
    pending.status = "failed";
    pending.error = "Emergency stop is active. Reset it before running actions.";
    updateStage();
    return;
  }
  pending.status = "running";
  delete pending.error;
  updateStage();
  try {
    const result = await invoke<string>("execute_local_intent", {
      command: pending.command,
      approved: true,
    });
    // The action has now really happened. Create the conversation if needed
    // and save the exchange so it stays in history like any other turn.
    let conversationId = S.activeId;
    let persisted = false;
    try {
      conversationId = await ensureConversation();
      await invoke("record_local_exchange", {
        conversationId,
        userContent: pending.command,
        assistantContent: result,
      });
      persisted = true;
    } catch (err) {
      toast(`The action ran, but the turn could not be saved: ${String(err)}`, "error");
    }
    S.pendingIntent = null;
    if (conversationId && S.activeId === conversationId) {
      if (persisted) {
        try {
          S.messages = await invoke<Message[]>("get_messages", { conversationId });
        } catch {
          persisted = false;
        }
      }
      if (!persisted) {
        S.messages.push({
          id: `local-result-${Date.now()}`,
          role: "assistant",
          content: result,
          displayContent: null,
          createdAt: new Date().toISOString(),
        });
      }
    }
    await reloadConversations().catch(() => undefined);
    updateAll();
    scrollToBottom(true);
    if (S.settings.autoSpeak) {
      const last = [...S.messages].reverse().find((m) => m.role === "assistant");
      if (last) speakText(last.content, last.id);
    }
  } catch (err) {
    if (S.pendingIntent === pending) {
      pending.status = "failed";
      pending.error = String(err);
      updateStage();
    }
  }
}

function cancelIntent() {
  const pending = S.pendingIntent;
  if (!pending || pending.status === "running") return;
  S.pendingIntent = null;
  S.messages = S.messages.filter((m) => m.id !== pending.messageId);
  updateAll();
  focusPrompt();
  if (pending.status === "pending") toast("Cancelled — nothing was run.");
}

// ---------------------------------------------------------------------------
// Voice and speech
// ---------------------------------------------------------------------------

function speechCtor(): (new () => SpeechRecognitionInstance) | null {
  const scope = window as unknown as {
    SpeechRecognition?: new () => SpeechRecognitionInstance;
    webkitSpeechRecognition?: new () => SpeechRecognitionInstance;
  };
  return scope.SpeechRecognition ?? scope.webkitSpeechRecognition ?? null;
}

const WAKE_PREFIX = /^(?:(?:hey|ok|okay)[\s,]+)?(?:rai|ray)\b[\s,.:;!?-]*/i;

function startListening(wake: boolean) {
  if (S.emergency) {
    toast("Emergency stop is active. Reset it before using voice.", "error");
    return;
  }
  if (S.listening) return;
  const Recognition = speechCtor();
  if (!Recognition) {
    if (S.floating) {
      toast("Voice input isn't available in this window — opening RAI so you can type.");
      void setFloating(false);
    } else {
      toast("Voice input isn't available in this WebView. Type your command below instead.");
      focusPrompt();
    }
    return;
  }
  let rec: SpeechRecognitionInstance;
  try {
    rec = new Recognition();
  } catch {
    toast("Voice input could not start. Try typing instead.", "error");
    return;
  }
  rec.lang = S.settings.language || "en-IN";
  rec.continuous = wake;
  rec.interimResults = true;
  rec.maxAlternatives = 3;
  // Chromium's contextual biasing is optional, but when the WebView exposes
  // it these terms materially improve short desktop commands and the wake
  // phrase without changing the fallback path.
  rec.phrases = [
    { phrase: "RAI", boost: 8 },
    { phrase: "Hey RAI", boost: 8 },
    { phrase: "open Notepad", boost: 3 },
    { phrase: "open Calculator", boost: 3 },
    { phrase: "take a screenshot", boost: 3 },
    { phrase: "emergency stop", boost: 3 },
  ];
  try {
    if ("processLocally" in rec) rec.processLocally = false;
  } catch {
    // Experimental property is ignored by WebViews that do not support it.
  }

  rec.onresult = (event) => {
    if (recognition !== rec) return;
    let interim = "";
    let finalText = "";
    for (let index = event.resultIndex; index < event.results.length; index += 1) {
      const result = event.results[index];
      const transcript = result[0]?.transcript ?? "";
      if (result.isFinal) finalText += transcript;
      else interim += transcript;
    }
    S.liveTranscript = (interim || finalText).trim();
    updateOverlay();
    if (!finalText) return;

    if (S.listeningWake) {
      const match = finalText.trim().match(WAKE_PREFIX);
      if (!match) {
        S.liveTranscript = "";
        updateOverlay();
        return;
      }
      const command = finalText.trim().slice(match[0].length).trim();
      if (!command) {
        S.liveTranscript = "Yes?";
        updateOverlay();
        return;
      }
      stopListening();
      void invoke("show_window").catch(() => undefined);
      void submitPrompt(command, true);
      return;
    }

    const transcript = finalText.trim();
    stopListening();
    if (transcript) void submitPrompt(transcript, true);
  };

  rec.onerror = (event) => {
    if (recognition !== rec) return;
    const error = event.error || "unknown";
    if (error === "aborted") return;
    // In wake mode the browser ends idle sessions itself; let onend restart.
    if (S.listeningWake && (error === "no-speech" || error === "network")) return;
    recognition = null;
    S.listening = false;
    S.listeningWake = false;
    S.liveTranscript = "";
    if (S.orb === "listening") S.orb = "idle";
    updateOverlay();
    updateComposer();
    if (error === "no-speech") return;
    const messages: Record<string, string> = {
      "not-allowed": "Microphone access is blocked. Allow microphone access for RAI, or type instead.",
      "service-not-allowed": "Voice recognition is blocked in this WebView. Type your command instead.",
      "audio-capture": "No microphone was found. Connect one or type your command instead.",
      network: "Voice recognition needs a network connection and none is available.",
      "language-not-supported": "Voice recognition does not support the selected language.",
    };
    toast(messages[error] ?? `Voice input stopped: ${error}`, "error");
  };

  rec.onend = () => {
    if (recognition !== rec) return;
    if (S.listeningWake && !S.emergency) {
      window.setTimeout(() => {
        if (recognition !== rec || !S.listeningWake || S.emergency) return;
        try {
          rec.start();
        } catch {
          // A duplicate start while already active is harmless; the next onend retries.
        }
      }, 250);
      return;
    }
    recognition = null;
    S.listening = false;
    S.liveTranscript = "";
    if (S.orb === "listening") S.orb = "idle";
    updateOverlay();
    updateComposer();
  };

  recognition = rec;
  S.listening = true;
  S.listeningWake = wake;
  S.liveTranscript = "";
  S.orb = "listening";
  updateOverlay();
  updateComposer();
  try {
    rec.start();
  } catch {
    recognition = null;
    S.listening = false;
    S.listeningWake = false;
    S.orb = "idle";
    updateOverlay();
    updateComposer();
    toast("Voice input could not start. Try typing instead.", "error");
  }
}

function stopListening() {
  const rec = recognition;
  recognition = null;
  S.listening = false;
  S.listeningWake = false;
  S.liveTranscript = "";
  if (rec) {
    try {
      rec.stop();
    } catch {
      // Already stopped.
    }
  }
  if (S.orb === "listening") S.orb = "idle";
  updateOverlay();
  updateComposer();
}

function handleOrb() {
  if (S.orb === "thinking" || S.generating) {
    void stopGeneration();
    return;
  }
  if (S.orb === "speaking") {
    stopSpeech();
    return;
  }
  if (S.listening) {
    stopListening();
    return;
  }
  startListening(S.settings.wakeMode && !S.floating);
}

async function persistWake(enabled: boolean) {
  S.settings = { ...S.settings, wakeMode: enabled };
  updateOverlay();
  try {
    await invoke("save_settings", { request: { settings: settingsPayload(), apiKey: null } });
  } catch (err) {
    toast(String(err), "error");
  }
}

async function toggleWake() {
  if (S.listeningWake) {
    stopListening();
    await persistWake(false);
    return;
  }
  if (S.emergency) {
    toast("Emergency stop is active. Reset it first.", "error");
    return;
  }
  if (!speechCtor()) {
    toast("Voice input isn't available in this WebView, so wake-word listening can't run here.");
    return;
  }
  await persistWake(true);
  startListening(true);
}

function speakText(text: string, messageId: string) {
  if (!("speechSynthesis" in window)) {
    toast("Speech output isn't available in this WebView.", "error");
    return;
  }
  if (S.speakingId === messageId) {
    stopSpeech();
    return;
  }
  window.speechSynthesis.cancel();
  const clean = text
    .replace(/```[\s\S]*?```/g, " Code block. ")
    .replace(/`([^`]*)`/g, "$1")
    .replace(/[#*_~>|]/g, "")
    .replace(/\[(.*?)\]\(.*?\)/g, "$1")
    .replace(/\s+/g, " ")
    .trim();
  if (!clean) return;
  const utterance = new SpeechSynthesisUtterance(clean.slice(0, 6000));
  utterance.lang = S.settings.language || "en-IN";
  utterance.rate = 1.04;
  const finish = () => {
    if (S.speakingId !== messageId) return;
    S.speakingId = "";
    if (!S.generating && S.orb === "speaking") {
      S.orb = S.listening ? "listening" : "idle";
    }
    updateOverlay();
    updateStage();
  };
  utterance.onend = finish;
  utterance.onerror = finish;
  S.speakingId = messageId;
  if (!S.generating) S.orb = "speaking";
  updateOverlay();
  updateStage();
  window.speechSynthesis.speak(utterance);
}

function stopSpeech() {
  try {
    if ("speechSynthesis" in window) window.speechSynthesis.cancel();
  } catch {
    // Nothing to cancel.
  }
  const wasSpeaking = S.speakingId !== "";
  S.speakingId = "";
  if (S.orb === "speaking") S.orb = S.listening ? "listening" : "idle";
  if (wasSpeaking) {
    updateOverlay();
    updateStage();
  }
}

// ---------------------------------------------------------------------------
// Emergency stop
// ---------------------------------------------------------------------------

async function toggleEmergency() {
  try {
    if (S.emergency) {
      S.emergency = await invoke<boolean>("reset_emergency_stop");
      if (!S.emergency) toast("Emergency stop reset. RAI can act again.");
    } else {
      stopListening();
      stopSpeech();
      S.emergency = await invoke<boolean>("trigger_emergency_stop");
      if (S.emergency) {
        toast("Emergency stop active — replies and computer actions are blocked until you reset it.", "error");
      }
    }
  } catch (err) {
    toast(String(err), "error");
  }
  // The reset control and banner live in the main window, so leave the
  // overlay as soon as the emergency stop is engaged there.
  if (S.emergency && S.floating) {
    await setFloating(false);
  } else {
    updateAll();
  }
}

// ---------------------------------------------------------------------------
// Conversations
// ---------------------------------------------------------------------------

function newChat() {
  if (S.generating) {
    toast("Wait for the reply or stop it first.");
    return;
  }
  if (S.pendingIntent?.status === "running") {
    toast("Wait for the action to finish.");
    return;
  }
  S.activeId = "";
  S.messages = [];
  S.pendingIntent = null;
  S.attachment = null;
  S.error = null;
  S.notice = null;
  S.confirmDeleteId = "";
  S.search = "";
  const search = $<HTMLInputElement>("#conv-search");
  if (search) search.value = "";
  stopSpeech();
  updateAll();
  focusPrompt();
}

async function selectConversation(id: string) {
  if (id === S.activeId) return;
  if (S.generating) {
    toast("Wait for the reply or stop it first.");
    return;
  }
  if (S.pendingIntent?.status === "running") {
    toast("Wait for the action to finish.");
    return;
  }
  S.activeId = id;
  S.messages = [];
  S.pendingIntent = null;
  S.attachment = null;
  S.error = null;
  S.notice = null;
  S.confirmDeleteId = "";
  stopSpeech();
  const pending = S.messages;
  updateAll();
  // A newer selection or prompt may have superseded this read.
  const stale = () => S.activeId !== id || S.messages !== pending || pending.length !== 0;
  try {
    const messages = await invoke<Message[]>("get_messages", { conversationId: id });
    if (stale()) return;
    S.messages = messages;
  } catch (err) {
    if (stale()) return;
    toast(String(err), "error");
  }
  updateAll();
  scrollToBottom(true);
}

async function removeConversation(id: string) {
  if (id === S.activeId && S.generating) {
    toast("Wait for the reply or stop it first.");
    return;
  }
  try {
    await invoke("delete_conversation", { conversationId: id });
  } catch (err) {
    toast(String(err), "error");
    return;
  }
  S.confirmDeleteId = "";
  S.conversations = S.conversations.filter((c) => c.id !== id);
  if (S.activeId === id) {
    S.activeId = "";
    S.messages = [];
    S.pendingIntent = null;
    S.attachment = null;
    S.error = null;
    S.notice = null;
  }
  updateAll();
  toast("Session deleted.");
}

async function commitRename(id: string) {
  const input = document.querySelector<HTMLInputElement>(
    `[data-action="rename-input"][data-id="${id}"]`,
  );
  const title = (input?.value ?? "").trim();
  S.renamingId = "";
  renderConversationList();
  if (!title) return;
  try {
    await invoke("rename_conversation", { conversationId: id, request: { title } });
    S.conversations = S.conversations.map((c) => (c.id === id ? { ...c, title } : c));
    renderConversationList();
    toast("Conversation renamed.");
  } catch (err) {
    toast(String(err), "error");
    renderConversationList();
  }
}

function cancelRename() {
  S.renamingId = "";
  renderConversationList();
}

function toggleSidebar() {
  S.sidebarCollapsed = !S.sidebarCollapsed;
  try {
    localStorage.setItem("rai.sidebar", S.sidebarCollapsed ? "collapsed" : "open");
  } catch {
    // Storage is optional; the sidebar still toggles for this session.
  }
  const shell = $("#app-shell");
  if (shell) shell.classList.toggle("side-collapsed", S.sidebarCollapsed);
}

// ---------------------------------------------------------------------------
// Panels, memory, agent
// ---------------------------------------------------------------------------

function closePanel() {
  S.panel = "none";
  updatePanels();
}

function togglePanel(panel: Panel) {
  S.panel = S.panel === panel ? "none" : panel;
  updatePanels();
  if (S.panel === "memory") void loadMemories();
  if (S.panel === "agent") {
    void refreshActiveWindow();
    agentPanelOpened();
  }
}

async function addMemory() {
  const input = $<HTMLInputElement>("#mem-input");
  if (!input) return;
  const content = input.value.trim();
  if (!content) {
    input.focus();
    return;
  }
  try {
    await invoke("save_memory", { content });
    input.value = "";
    S.memories = await invoke<MemoryItem[]>("list_memories");
    S.memoryError = "";
  } catch (err) {
    S.memoryError = String(err);
  }
  updateMemory();
}

async function deleteMemory(id: string) {
  try {
    await invoke("delete_memory", { id });
    S.memories = await invoke<MemoryItem[]>("list_memories");
    S.memoryError = "";
  } catch (err) {
    S.memoryError = String(err);
  }
  updateMemory();
  const input = $<HTMLInputElement>("#mem-input");
  if (input) input.focus();
}

async function refreshActiveWindow() {
  try {
    const title = await invoke<string>("get_active_window");
    S.agent.activeWindow = title;
  } catch (err) {
    S.agent.activeWindow = "";
    toast(String(err), "error");
  }
  S.agent.windowChecked = true;
  updateAgent();
}

async function captureScreen() {
  if (S.agent.busy) return;
  S.agent.busy = true;
  S.agent.result = { text: "Capturing the primary display…", tone: "info" };
  updateAgent();
  try {
    S.agent.screen = await invoke<string>("capture_screen");
    S.agent.capturedAt = new Date().toLocaleTimeString([], {
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
    });
    S.agent.result = { text: "Screen captured locally. It was not sent anywhere.", tone: "ok" };
  } catch (err) {
    S.agent.result = { text: String(err), tone: "error" };
  }
  S.agent.busy = false;
  updateAgent();
}

function syncAgentForm() {
  const actionEl = $<HTMLSelectElement>("#agent-action");
  if (!actionEl) return;
  const isType = actionEl.value === "type_text";
  const coords = $("#agent-coords");
  if (coords) coords.hidden = isType;
  const textWrap = $("#agent-text-wrap");
  if (textWrap) textWrap.hidden = !isType;
  const dry = $<HTMLInputElement>("#agent-dry")?.checked ?? true;
  const runBtn = $<HTMLButtonElement>("#agent-run");
  if (runBtn) {
    runBtn.classList.toggle("danger", !dry);
    const label = runBtn.querySelector("span");
    if (label) label.textContent = dry ? "Run dry-run" : "Run live action";
  }
  updateAgent();
}

async function runAgentAction() {
  if (S.agent.busy) return;
  const actionType = $<HTMLSelectElement>("#agent-action")?.value ?? "click";
  const dryRun = $<HTMLInputElement>("#agent-dry")?.checked ?? true;
  let x: number | null = null;
  let y: number | null = null;
  let text: string | null = null;
  if (actionType === "type_text") {
    text = $<HTMLInputElement>("#agent-text")?.value ?? "";
    if (!text) {
      S.agent.result = { text: "Enter some text to type first.", tone: "error" };
      updateAgent();
      return;
    }
  } else {
    const xRaw = $<HTMLInputElement>("#agent-x")?.value ?? "";
    const yRaw = $<HTMLInputElement>("#agent-y")?.value ?? "";
    x = Number(xRaw);
    y = Number(yRaw);
    if (!xRaw.trim() || !yRaw.trim() || !Number.isInteger(x) || !Number.isInteger(y) || x < 0 || y < 0) {
      S.agent.result = { text: "Enter whole-number X and Y screen coordinates.", tone: "error" };
      updateAgent();
      return;
    }
  }
  S.agent.busy = true;
  S.agent.result = {
    text: dryRun ? "Simulating the action…" : "Running the action for real…",
    tone: "info",
  };
  updateAgent();
  try {
    const result = await invoke<ComputerResult>("execute_computer_action", {
      action: { actionType, x, y, text, dryRun },
    });
    const suffix = result.executed
      ? " — completed."
      : result.dryRun
        ? " — preview only, nothing was sent."
        : "";
    S.agent.result = { text: `${result.summary}${suffix}`, tone: "ok" };
  } catch (err) {
    S.agent.result = { text: String(err), tone: "error" };
  }
  S.agent.busy = false;
  updateAgent();
}

// ---------------------------------------------------------------------------
// Attachment
// ---------------------------------------------------------------------------

async function pickAttachment() {
  if (S.generating || S.emergency) return;
  try {
    const selected = await openFileDialog({
      multiple: false,
      directory: false,
      title: "Attach a text file",
      filters: [{ name: "Text & code", extensions: ATTACHMENT_EXTENSIONS }],
    });
    const path = Array.isArray(selected) ? selected[0] : selected;
    if (!path) return;
    const text = await invoke<string>("read_text_attachment", { request: { path } });
    const name = path.split(/[\\/]/).pop() || path;
    S.attachment = { name, path, text };
    S.error = null;
    updateComposer();
    focusPrompt();
  } catch (err) {
    toast(String(err), "error");
  }
}

// ---------------------------------------------------------------------------
// Floating overlay
// ---------------------------------------------------------------------------

async function setFloating(next: boolean, dismiss = false) {
  if (next) {
    if (S.generating) {
      toast("Wait for the reply to finish before floating RAI.");
      return;
    }
    if (S.pendingIntent && S.pendingIntent.status !== "failed") {
      toast("Approve or cancel the pending action first.");
      return;
    }
    if (S.emergency) {
      toast("Reset emergency stop before using the floating overlay.");
      return;
    }
    if (S.listening) stopListening();
    stopSpeech();
  }
  try {
    await invoke("set_floating_mode", { floating: next, dismiss });
  } catch (err) {
    toast(String(err), "error");
    return;
  }
  S.floating = next;
  if (next) {
    S.panel = "none";
    S.confirmDeleteId = "";
  }
  updateAll();
  if (!next && !dismiss) {
    updateConversationSearch();
    focusPrompt();
  }
}

// System-wide shortcut (Ctrl+Shift+Space by default): summons the floating
// overlay over whatever app is in front, and dismisses it on a second press.
async function handleHotkey() {
  if (S.floating) {
    await setFloating(false, true);
    return;
  }
  try {
    await invoke("show_window");
  } catch {
    // ignore; setFloating will surface any real failure
  }
  await setFloating(true);
}

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

function updateConversationSearch() {
  const search = $<HTMLInputElement>("#conv-search");
  if (search) search.value = S.search;
}

function updateKeyHint() {
  const provider = $<HTMLSelectElement>("#setting-provider")?.value ?? "";
  const baseUrl = $<HTMLInputElement>("#setting-url")?.value ?? "";
  const hint = $("#setting-key-hint");
  const keyInput = $<HTMLInputElement>("#setting-key");
  if (!hint) return;
  if (provider === "chatgpt") {
    hint.textContent = "Uses your ChatGPT account";
    if (keyInput) keyInput.placeholder = "No API key needed";
    return;
  }
  if (!providerNeedsKey(provider, baseUrl)) {
    hint.textContent = "Not required for local endpoints";
    if (keyInput) keyInput.placeholder = "No key needed";
    return;
  }
  if (provider === S.settings.provider && S.settings.hasApiKey) {
    hint.textContent = "Saved — leave blank to keep it";
    if (keyInput) keyInput.placeholder = "••••••••••••";
    return;
  }
  hint.textContent = "Stored in Windows Credential Manager";
  if (keyInput) keyInput.placeholder = "Paste API key";
}

function renderChatGptStatus() {
  const node = $("#chatgpt-status");
  const dot = $("#chatgpt-status-dot");
  if (!node) return;
  dot?.classList.toggle("is-connected", chatGptStatus.connected);
  node.textContent = chatGptStatus.connected
    ? `Connected${chatGptStatus.email ? ` as ${chatGptStatus.email}` : ""}. ChatGPT plan usage is enabled.`
    : "Not connected. Select ChatGPT account above, then continue with ChatGPT.";
}

async function loadChatGptStatus() {
  chatGptStatus = await invoke<ChatGptStatus>("chatgpt_status");
  renderChatGptStatus();
}

async function loginChatGpt() {
  try {
    await invoke("chatgpt_login");
    toast("Continue sign-in in your browser.");
  } catch (error) {
    toast(String(error), "error");
  }
}

async function logoutChatGpt() {
  try {
    await invoke("chatgpt_logout");
    await loadChatGptStatus();
    toast("ChatGPT account disconnected.");
  } catch (error) {
    toast(String(error), "error");
  }
}

function populateSettingsForm() {
  const providerSelect = $<HTMLSelectElement>("#setting-provider");
  if (!providerSelect) return;
  const current = S.settings.provider;
  if (!PROVIDERS[current] && !Array.from(providerSelect.options).some((o) => o.value === current)) {
    const option = document.createElement("option");
    option.value = current;
    option.textContent = current;
    providerSelect.appendChild(option);
  }
  providerSelect.value = current;
  const model = $<HTMLInputElement>("#setting-model");
  if (model) model.value = S.settings.model;
  const url = $<HTMLInputElement>("#setting-url");
  if (url) url.value = S.settings.baseUrl;
  const key = $<HTMLInputElement>("#setting-key");
  if (key) key.value = "";
  const language = $<HTMLSelectElement>("#setting-lang");
  if (language) language.value = S.settings.language;
  const theme = $<HTMLSelectElement>("#setting-theme");
  if (theme) theme.value = S.settings.theme;
  const speak = $<HTMLInputElement>("#setting-speak");
  if (speak) speak.checked = S.settings.autoSpeak;
  const enter = $<HTMLInputElement>("#setting-enter");
  if (enter) enter.checked = S.settings.sendOnEnter;
  const error = $("#settings-error");
  if (error) {
    error.hidden = true;
    error.textContent = "";
  }
  const saveBtn = $<HTMLButtonElement>("#settings-save");
  if (saveBtn) {
    saveBtn.disabled = false;
    saveBtn.textContent = "Save changes";
  }
  updateKeyHint();
}

async function openSettings() {
  const dialog = $<HTMLDialogElement>("#settings-dialog");
  if (!dialog) return;
  populateSettingsForm();
  await loadChatGptStatus();
  // Load the agent section before showing the dialog so its fields are never
  // overwritten by a late response while the user is already editing them.
  await loadAgentSettingsForm();
  if (!dialog.open) dialog.showModal();
}

function onSettingsProviderChange() {
  const providerSelect = $<HTMLSelectElement>("#setting-provider");
  const model = $<HTMLInputElement>("#setting-model");
  const url = $<HTMLInputElement>("#setting-url");
  if (!providerSelect || !model || !url) return;
  const provider = providerSelect.value;
  const preset = PROVIDERS[provider];
  if (preset && provider !== "custom") {
    model.value = preset.model;
    url.value = preset.baseUrl;
  } else if (provider === "custom" && !url.value.trim()) {
    url.value = "https://api.openai.com/v1";
  }
  updateKeyHint();
}

async function saveSettings() {
  if (S.savingSettings) return;
  const provider = $<HTMLSelectElement>("#setting-provider")?.value ?? "";
  const model = $<HTMLInputElement>("#setting-model")?.value.trim() ?? "";
  const baseUrl = $<HTMLInputElement>("#setting-url")?.value.trim() ?? "";
  const language = $<HTMLSelectElement>("#setting-lang")?.value ?? "en-IN";
  const theme: Theme = $<HTMLSelectElement>("#setting-theme")?.value === "light" ? "light" : "dark";
  const autoSpeak = $<HTMLInputElement>("#setting-speak")?.checked ?? false;
  const sendOnEnter = $<HTMLInputElement>("#setting-enter")?.checked ?? true;
  const key = $<HTMLInputElement>("#setting-key")?.value.trim() ?? "";
  const errorEl = $("#settings-error");
  const fail = (message: string) => {
    if (errorEl) {
      errorEl.textContent = message;
      errorEl.hidden = false;
    }
  };
  if (errorEl) errorEl.hidden = true;
  if (!provider) return fail("Choose a provider.");
  if (!model) return fail("Enter a model name for this provider.");
  if (!baseUrl) return fail("Enter the provider's base URL.");
  try {
    const parsed = new URL(baseUrl);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
      return fail("The base URL must start with http:// or https://.");
    }
  } catch {
    return fail("The base URL is not a valid URL.");
  }
  const agentIssue = validateAgentSettingsForm();
  if (agentIssue) return fail(agentIssue);
  S.savingSettings = true;
  const saveBtn = $<HTMLButtonElement>("#settings-save");
  if (saveBtn) {
    saveBtn.disabled = true;
    saveBtn.textContent = "Saving…";
  }
  try {
    const next: Settings = {
      provider,
      model,
      baseUrl,
      theme,
      sendOnEnter,
      language,
      autoSpeak,
      wakeMode: S.settings.wakeMode,
    };
    await invoke("save_settings", { request: { settings: next, apiKey: key || null } });
    S.settings = await invoke<SettingsView>("get_settings");
    applyTheme();
    setAgentChatContext({
      provider: S.settings.provider,
      model: S.settings.model,
      baseUrl: S.settings.baseUrl,
      hasApiKey: S.settings.hasApiKey,
      language: S.settings.language,
    });
    await saveAgentSettingsFromForm();
    $<HTMLDialogElement>("#settings-dialog")?.close();
    updateAll();
    toast("Settings saved.");
  } catch (err) {
    fail(String(err));
  } finally {
    S.savingSettings = false;
    if (saveBtn) {
      saveBtn.disabled = false;
      saveBtn.textContent = "Save changes";
    }
  }
}

// ---------------------------------------------------------------------------
// Global events
// ---------------------------------------------------------------------------

function handleSend() {
  if (S.generating) {
    void stopGeneration();
    return;
  }
  const prompt = $<HTMLTextAreaElement>("#prompt");
  if (!prompt) return;
  const value = prompt.value;
  if (!value.trim()) {
    prompt.focus();
    return;
  }
  const blocked = blockReason();
  if (blocked) {
    toast(blocked);
    return;
  }
  prompt.value = "";
  autosizePrompt();
  void submitPrompt(value);
}

function handleEscape(event: KeyboardEvent) {
  const dialog = $<HTMLDialogElement>("#settings-dialog");
  if (dialog?.open) {
    lastEscape = 0;
    return;
  }
  const now = performance.now();
  const isDouble = now - lastEscape < 650;
  lastEscape = isDouble ? 0 : now;
  if (isDouble) {
    event.preventDefault();
    if (!S.emergency) void toggleEmergency();
    return;
  }
  if (S.panel !== "none") {
    closePanel();
    return;
  }
  if (S.listening) {
    stopListening();
    return;
  }
  if (S.orb === "speaking" || S.speakingId) {
    stopSpeech();
    return;
  }
  if (S.generating) {
    void stopGeneration();
    return;
  }
  const target = event.target as HTMLElement | null;
  if (target?.id === "prompt") target.blur();
}

async function handleAction(action: string, target: HTMLElement): Promise<void> {
  switch (action) {
    case "toggle-sidebar":
      toggleSidebar();
      break;
    case "toggle-theme":
      await toggleTheme();
      break;
    case "new-chat":
      newChat();
      break;
    case "select-conv": {
      const id = target.dataset.id;
      if (id) await selectConversation(id);
      break;
    }
    case "ask-delete": {
      const id = target.dataset.id;
      if (id) {
        S.confirmDeleteId = S.confirmDeleteId === id ? "" : id;
        renderConversationList();
      }
      break;
    }
    case "delete-cancel":
      S.confirmDeleteId = "";
      renderConversationList();
      break;
    case "delete-confirm": {
      const id = target.dataset.id;
      if (id) await removeConversation(id);
      break;
    }
    case "ask-rename": {
      const id = target.dataset.id;
      if (id) {
        S.renamingId = id;
        renderConversationList();
      }
      break;
    }
    case "rename-commit": {
      const id = target.dataset.id;
      if (id) void commitRename(id);
      break;
    }
    case "rename-cancel":
      cancelRename();
      break;
    case "toggle-float":
      await setFloating(!S.floating);
      break;
    case "exit-float":
      await setFloating(false);
      break;
    case "win-min":
      void getCurrentWindow().minimize();
      break;
    case "win-max":
      void getCurrentWindow().toggleMaximize();
      break;
    case "win-close":
      void getCurrentWindow().close();
      break;
    case "orb-click":
    case "orb-primary":
      handleOrb();
      break;
    case "toggle-wake":
      await toggleWake();
      break;
    case "toggle-panel": {
      const panel = target.dataset.panel;
      if (panel === "memory" || panel === "agent") togglePanel(panel);
      break;
    }
    case "close-panel":
      closePanel();
      break;
    case "open-settings":
      openSettings();
      break;
    case "close-settings":
      $<HTMLDialogElement>("#settings-dialog")?.close();
      break;
    case "send":
      handleSend();
      break;
    case "attach":
      await pickAttachment();
      break;
    case "remove-attachment":
      S.attachment = null;
      updateComposer();
      focusPrompt();
      break;
    case "suggest": {
      const text = target.dataset.text;
      if (text) {
        const blocked = blockReason();
        if (blocked) toast(blocked);
        else void submitPrompt(text);
      }
      break;
    }
    case "intent-approve":
      await approveIntent();
      break;
    case "intent-cancel":
      cancelIntent();
      break;
    case "regenerate":
      await regenerate();
      break;
    case "speak-msg": {
      const id = target.dataset.id;
      const message = S.messages.find((m) => m.id === id);
      if (message) speakText(message.content, message.id);
      break;
    }
    case "copy-chat": {
      if (S.generating) return;
      const ok = await copyText(transcript(S.messages));
      toast(ok ? "Conversation copied." : "Clipboard unavailable.", ok ? "info" : "error");
      break;
    }
    case "copy-msg": {
      const id = target.dataset.id;
      const message = S.messages.find((m) => m.id === id);
      if (message) {
        const ok = await copyText(displayText(message));
        toast(ok ? "Copied to clipboard." : "Couldn't copy — select the text instead.", ok ? "info" : "error");
      }
      break;
    }
    case "copy-code": {
      const block = target.closest(".code-block");
      const code = block?.querySelector("code")?.textContent ?? "";
      if (!code) break;
      const ok = await copyText(code);
      if (ok) {
        const previous = target.textContent;
        target.textContent = "Copied";
        window.setTimeout(() => {
          target.textContent = previous || "Copy";
        }, 1400);
      } else {
        toast("Couldn't copy the code block.", "error");
      }
      break;
    }
    case "open-link": {
      const href = target.getAttribute("href") || "";
      if (/^https?:\/\//i.test(href)) {
        try {
          await invoke("open_external_url", { url: href });
        } catch (err) {
          toast(String(err), "error");
        }
      }
      break;
    }
    case "dismiss-error":
      S.error = null;
      updateStage();
      break;
    case "dismiss-notice":
      S.notice = null;
      updateStage();
      break;
    case "emergency":
      await toggleEmergency();
      break;
    case "refresh-window":
      await refreshActiveWindow();
      break;
    case "capture-screen":
      await captureScreen();
      break;
    case "run-action":
      await runAgentAction();
      break;
    case "chatgpt-login":
      await loginChatGpt();
      break;
    case "chatgpt-logout":
      await logoutChatGpt();
      break;
    case "delete-memory": {
      const id = target.dataset.id;
      if (id) await deleteMemory(id);
      break;
    }
    default:
      break;
  }
}

function bindGlobalEvents() {
  document.addEventListener("click", (event) => {
    const origin = event.target as HTMLElement | null;
    if (!origin) return;
    const target = origin.closest<HTMLElement>("[data-action]");
    if (!target) return;
    if (target.dataset.action === "open-link") event.preventDefault();
    void handleAction(target.dataset.action || "", target);
  });

  document.addEventListener("submit", (event) => {
    const form = event.target;
    if (!(form instanceof HTMLFormElement)) return;
    if (form.id === "mem-form") {
      event.preventDefault();
      void addMemory();
    } else if (form.id === "settings-form") {
      event.preventDefault();
      void saveSettings();
    }
  });

  document.addEventListener("input", (event) => {
    const target = event.target;
    if (target instanceof HTMLInputElement && target.id === "conv-search") {
      S.search = target.value;
      renderConversationList();
    } else if (target instanceof HTMLTextAreaElement && target.id === "prompt") {
      autosizePrompt();
    } else if (target instanceof HTMLInputElement && target.id === "setting-url") {
      updateKeyHint();
    }
  });

  document.addEventListener("change", (event) => {
    const target = event.target;
    if (target instanceof HTMLSelectElement && target.id === "setting-provider") {
      onSettingsProviderChange();
    } else if (target instanceof HTMLSelectElement && target.id === "agent-action") {
      syncAgentForm();
    } else if (target instanceof HTMLInputElement && target.id === "agent-dry") {
      syncAgentForm();
    }
  });

  document.addEventListener("keydown", (event) => {
    const target = event.target as HTMLElement | null;
    if (target instanceof HTMLInputElement && target.dataset.action === "rename-input") {
      if (event.key === "Enter") {
        event.preventDefault();
        const id = target.dataset.id;
        if (id) void commitRename(id);
      } else if (event.key === "Escape") {
        event.preventDefault();
        cancelRename();
      }
      return;
    }
    if (event.key === "Escape") {
      handleEscape(event);
      return;
    }
    if (
      target instanceof HTMLTextAreaElement &&
      target.id === "prompt" &&
      event.key === "Enter" &&
      !event.isComposing
    ) {
      const shouldSend = S.settings.sendOnEnter
        ? !event.shiftKey && !event.altKey
        : event.ctrlKey || event.metaKey;
      if (shouldSend) {
        event.preventDefault();
        handleSend();
      }
      return;
    }
    if ((event.ctrlKey || event.metaKey) && (event.key === "k" || event.key === "K")) {
      event.preventDefault();
      openCommandPalette(buildCommands);
      return;
    }
    const mod = event.ctrlKey || event.metaKey;
    if (!mod || event.altKey) return;
    const key = event.key.toLowerCase();
    const dialogOpen = Boolean($<HTMLDialogElement>("#settings-dialog")?.open);
    if (key === "," ) {
      event.preventDefault();
      openSettings();
    } else if (key === "n" && !dialogOpen) {
      event.preventDefault();
      newChat();
    } else if (key === "b" && !dialogOpen) {
      event.preventDefault();
      toggleSidebar();
    }
  });

  const dialog = $<HTMLDialogElement>("#settings-dialog");
  dialog?.addEventListener("click", (event) => {
    if (event.target === dialog) dialog.close();
  });

  window.addEventListener("beforeunload", () => {
    try {
      window.speechSynthesis.cancel();
    } catch {
      // Ignore shutdown errors.
    }
    if (recognition) {
      try {
        recognition.stop();
      } catch {
        // Ignore shutdown errors.
      }
    }
  });
}

// ---------------------------------------------------------------------------
// Command palette
// ---------------------------------------------------------------------------

function startRename(id: string) {
  S.renamingId = id;
  renderConversationList();
}

function buildCommands(): CommandItem[] {
  return [
    { id: "new-chat", title: "New chat", hint: "Ctrl+N", run: () => newChat() },
    {
      id: "search-chat",
      title: "Search chats",
      hint: "Focus search",
      run: () => {
        const input = document.querySelector<HTMLInputElement>("#conv-search");
        input?.focus();
      },
    },
    { id: "open-settings", title: "Open settings", hint: "Ctrl+,", run: () => openSettings() },
    { id: "toggle-theme", title: "Toggle theme", run: () => void toggleTheme() },
    { id: "toggle-sidebar", title: "Toggle sidebar", run: () => toggleSidebar() },
    { id: "open-memory", title: "Open memory panel", run: () => togglePanel("memory") },
    { id: "open-agent", title: "Open agent panel", run: () => togglePanel("agent") },
    { id: "stop-generation", title: "Stop generation", run: () => void stopGeneration() },
    { id: "stop-listening", title: "Stop listening", run: () => stopListening() },
    { id: "toggle-floating", title: "Toggle floating overlay", run: () => void setFloating(!S.floating) },
    { id: "toggle-emergency", title: "Toggle emergency stop", run: () => void toggleEmergency() },
    {
      id: "rename-conversation",
      title: "Rename current conversation",
      keywords: "rename conversation title edit",
      hint: "Active conversation",
      run: () => {
        if (S.activeId) startRename(S.activeId);
      },
    },
  ];
}

async function start() {
  S.settings = await invoke<SettingsView>("get_settings");
  chatGptStatus = await invoke<ChatGptStatus>("chatgpt_status");
  setAgentChatContext({
    provider: S.settings.provider,
    model: S.settings.model,
    baseUrl: S.settings.baseUrl,
    hasApiKey: S.settings.hasApiKey,
    language: S.settings.language,
  });
  applyTheme();
  try {
    S.sidebarCollapsed = localStorage.getItem("rai.sidebar") === "collapsed";
  } catch {
    S.sidebarCollapsed = false;
  }
  S.conversations = await invoke<Conversation[]>("list_conversations");
  app.innerHTML = buildShellHtml();
  if (S.conversations[0]) {
    S.activeId = S.conversations[0].id;
    try {
      S.messages = await invoke<Message[]>("get_messages", { conversationId: S.activeId });
    } catch {
      S.messages = [];
    }
  }
  updateConversationSearch();
  bindGlobalEvents();
  syncAgentForm();
  updateAll();
  scrollToBottom(true);
  await initAgentUi({ toast, isEmergency: () => S.emergency });
  await listen<{ conversationId: string; delta: string }>("rai://stream", (event) => {
    if (!S.generating || event.payload.conversationId !== S.streamConvId) return;
    S.streaming += event.payload.delta;
    streamFrame ??= requestAnimationFrame(updateStreamingDom);
  });
  await listen("rai://hotkey", () => {
    void handleHotkey();
  });
  await listen<{ ok?: boolean; error?: string }>("rai://chatgpt-auth", async (event) => {
    if (event.payload.error) {
      toast(event.payload.error, "error");
      return;
    }
    await loadChatGptStatus();
    toast("ChatGPT account connected.");
    const provider = $<HTMLSelectElement>("#setting-provider");
    if (provider) {
      provider.value = "chatgpt";
      onSettingsProviderChange();
    }
  });
  try {
    const hotkey = await invoke<string>("get_hotkey");
    if (hotkey) {
      document
        .querySelectorAll<HTMLElement>('[data-action="toggle-float"]')
        .forEach((el) => {
          el.title = `Float over apps (${hotkey})`;
        });
      const hint = document.getElementById("float-hotkey-hint");
      if (hint) hint.textContent = hotkey;
    }
  } catch {
    // Shortcut label is cosmetic; the overlay still opens from the buttons.
  }
}

void start().catch((err) => {
  app.innerHTML = `<pre class="fatal">RAI failed to start:\n${escapeHtml(String(err))}</pre>`;
});
