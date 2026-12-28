// Shared types and pure render helpers for the autonomous agent panel.

import { escapeHtml } from "./config";
import { icon } from "./icons";
import { renderMarkdown } from "./markdown";

export type AgentConfig = {
  useChatModel: boolean;
  provider: string;
  model: string;
  baseUrl: string;
  approvalMode: "ask" | "auto";
  maxSteps: number;
  sendScreenshots: boolean;
};

export type AgentConfigView = AgentConfig & { hasApiKey: boolean };

export type AgentTask = {
  id: string;
  goal: string;
  status: string;
  answer: string | null;
  error: string | null;
  provider: string;
  model: string;
  steps: number;
  createdAt: string;
  updatedAt: string;
  finishedAt: string | null;
};

export type AgentEvent = {
  taskId: string;
  seq: number;
  kind: string;
  label: string;
  detail: string | null;
  state: string | null;
  step: number;
  data: {
    image?: string;
    width?: number;
    height?: number;
    actionId?: number;
    tool?: string;
    arguments?: unknown;
    risk?: string;
    [key: string]: unknown;
  } | null;
  at: string;
};

export type AgentTaskDetail = {
  task: AgentTask;
  events: AgentEvent[];
  running: boolean;
};

export type AuditEntry = {
  id: number;
  taskId: string | null;
  tool: string;
  summary: string;
  risk: string;
  decision: string;
  detail: string | null;
  createdAt: string;
};

export type McpToolView = {
  name: string;
  description: string;
  readOnly: boolean;
};

export type McpServerView = {
  id: string;
  name: string;
  command: string;
  args: string[];
  enabled: boolean;
  status: string;
  error: string | null;
  tools: McpToolView[];
};

export type PendingApproval = {
  taskId: string;
  actionId: number;
  tool: string;
  summary: string;
  args: unknown;
};

export type AgentTab = "run" | "manual" | "mcp" | "audit";

export function statusLabel(status: string): string {
  switch (status) {
    case "queued":
      return "Queued";
    case "running":
      return "Running";
    case "done":
      return "Done";
    case "error":
      return "Failed";
    case "cancelled":
      return "Stopped";
    default:
      return status || "Idle";
  }
}

function clock(iso: string): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return "";
  return date.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit" });
}

export function whenLabel(iso: string): string {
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

export function formatArgs(args: unknown): string {
  if (args === null || args === undefined) return "";
  if (typeof args === "object" && !Array.isArray(args) && Object.keys(args as object).length === 0) {
    return "";
  }
  let text: string;
  try {
    text = JSON.stringify(args, null, 2) ?? "";
  } catch {
    text = String(args);
  }
  return text.length > 900 ? `${text.slice(0, 900)}…` : text;
}

function eventIcon(kind: string, state: string): string {
  switch (kind) {
    case "status":
      if (state === "done") return "check";
      if (state === "error" || state === "cancelled") return "alert";
      return "info";
    case "assistant":
      return "spark";
    case "tool":
      return state === "failed" || state === "blocked" ? "alert" : "external";
    case "approval":
      return "shield";
    case "screenshot":
      return "screen";
    case "answer":
      return "check";
    case "error":
      return "alert";
    default:
      return "info";
  }
}

export function runEmptyHtml(): string {
  return `<div class="run-empty">
    ${icon("spark", 20)}
    <p>Give the agent a goal above. It looks at your screen, decides the next step, and pauses for approval before consequential actions.</p>
  </div>`;
}

export function runHeadHtml(task: AgentTask, running: boolean): string {
  const state = running ? (task.status === "done" || task.status === "error" || task.status === "cancelled" ? task.status : "running") : task.status;
  const pulse = running && (state === "running" || state === "queued") ? " is-live" : "";
  const meta: string[] = [];
  if (task.provider || task.model) {
    meta.push(escapeHtml(`${task.provider}${task.provider && task.model ? " · " : ""}${task.model}`));
  }
  meta.push(`Step ${task.steps}`);
  if (task.finishedAt) meta.push(whenLabel(task.finishedAt));
  return `<div class="run-head-top">
      <span class="run-state${pulse}" data-state="${escapeHtml(state)}"><i aria-hidden="true"></i>${escapeHtml(statusLabel(state))}</span>
      <span class="run-meta">${meta.join("<span class=\"run-dot\">·</span>")}</span>
    </div>
    <p class="run-goal">${escapeHtml(task.goal)}</p>`;
}

export function timelineHtml(
  events: AgentEvent[],
  opts: { shotSeqs: Set<number>; currentShotSeq: number | null },
): string {
  if (!events.length) {
    return `<div class="tl-empty"><span class="spinner" aria-hidden="true"></span><span>Waiting for the agent…</span></div>`;
  }
  return events
    .map((event) => {
      const state = event.state ?? "";
      const kind = event.kind;
      const detail = (event.detail ?? "").trim();
      const label = event.label.trim();
      const showDetail = detail.length > 0 && detail !== label;
      const isAnswer = kind === "answer";
      const isShot = kind === "screenshot";
      const isPendingApproval = kind === "approval" && state === "pending";
      if (isPendingApproval) {
        // The actionable card lives above the timeline; keep the timeline free
        // of a duplicate pending entry.
        return "";
      }
      const stepChip = event.step > 0 ? `<span class="tl-step" title="Step ${event.step}">${event.step}</span>` : "";
      const time = clock(event.at);
      let body = "";
      if (showDetail) {
        body = isAnswer
          ? `<div class="tl-answer md">${renderMarkdown(detail)}</div>`
          : `<p class="tl-detail">${escapeHtml(detail)}</p>`;
      }
      const shotBtn =
        isShot && opts.shotSeqs.has(event.seq)
          ? `<button type="button" class="tl-shot-btn${opts.currentShotSeq === event.seq ? " is-current" : ""}" data-action="agent-show-shot" data-seq="${event.seq}">${icon("screen", 12)}<span>${opts.currentShotSeq === event.seq ? "Showing" : "View frame"}</span></button>`
          : "";
      return `<li class="tl-item" data-kind="${escapeHtml(kind)}" data-state="${escapeHtml(state)}">
        <span class="tl-icon">${icon(eventIcon(kind, state), 13)}</span>
        <div class="tl-body">
          <div class="tl-row">
            <span class="tl-label">${escapeHtml(label)}</span>
            ${stepChip}
            <time class="tl-time">${escapeHtml(time)}</time>
          </div>
          ${body}
          ${shotBtn}
        </div>
      </li>`;
    })
    .join("");
}

export function approvalCardHtml(pending: PendingApproval): string {
  const args = formatArgs(pending.args);
  return `<article class="agent-approval" role="alertdialog" aria-label="Approval required">
    <div class="agent-approval-top">
      ${icon("shield", 15)}
      <span class="agent-approval-kicker">Approval required</span>
      <span class="risk-chip">Needs review</span>
    </div>
    <h3 class="agent-approval-title">${escapeHtml(pending.summary)}</h3>
    <p class="agent-approval-tool"><code>${escapeHtml(pending.tool)}</code></p>
    ${args ? `<pre class="agent-approval-args">${escapeHtml(args)}</pre>` : ""}
    <div class="agent-approval-actions">
      <button type="button" class="btn ghost small" data-action="agent-reject" data-action-id="${pending.actionId}">Reject &amp; stop</button>
      <button type="button" class="btn ghost small" data-action="agent-approve-all" data-action-id="${pending.actionId}">Approve all in task</button>
      <button type="button" class="btn primary small" data-action="agent-approve" data-action-id="${pending.actionId}">${icon("check", 14)}<span>Approve</span></button>
    </div>
  </article>`;
}

export function historyHtml(tasks: AgentTask[], selectedId: string): string {
  if (!tasks.length) {
    return `<div class="hist-empty">No tasks yet. Finished tasks stay here so you can reread what the agent did.</div>`;
  }
  return tasks
    .map((task) => {
      const id = escapeHtml(task.id);
      const selected = task.id === selectedId;
      const meta = `${statusLabel(task.status)} · ${task.steps} ${task.steps === 1 ? "step" : "steps"} · ${whenLabel(task.updatedAt)}`;
      return `<div class="hist-item${selected ? " is-selected" : ""}" data-state="${escapeHtml(task.status)}">
        <button type="button" class="hist-open" data-action="agent-select" data-id="${id}" title="${escapeHtml(task.goal)}">
          <span class="hist-dot" aria-hidden="true"></span>
          <span class="hist-main">
            <span class="hist-goal">${escapeHtml(task.goal)}</span>
            <span class="hist-meta">${escapeHtml(meta)}</span>
          </span>
        </button>
        <button type="button" class="icon-btn tiny hist-del" data-action="agent-delete" data-id="${id}" title="Delete task" aria-label="Delete task">${icon("trash", 13)}</button>
      </div>`;
    })
    .join("");
}

export function mcpListHtml(servers: McpServerView[]): string {
  if (!servers.length) {
    return `<div class="mcp-empty-state">${icon("server", 20)}<p>No MCP servers yet. Add a local stdio server below and its tools become available to the agent.</p></div>`;
  }
  return servers
    .map((server) => {
      const id = escapeHtml(server.id);
      const status = server.status;
      const statusText =
        status === "connected"
          ? "Connected"
          : status === "disabled"
            ? "Disabled"
            : status === "error"
              ? "Error"
              : "Ready";
      const dot = status === "connected" ? "ok" : status === "error" ? "warn" : "";
      const commandLine = `${server.command}${server.args.length ? ` ${server.args.join(" ")}` : ""}`;
      const tools = server.tools.length
        ? `<details class="mcp-tools"><summary>${server.tools.length} ${server.tools.length === 1 ? "tool" : "tools"}</summary><ul>${server.tools
            .map(
              (tool) =>
                `<li><code>${escapeHtml(tool.name)}</code>${tool.readOnly ? `<span class="ro-chip" title="Marked read-only by the server">read-only</span>` : ""}<span>${escapeHtml(tool.description || "No description")}</span></li>`,
            )
            .join("")}</ul></details>`
        : server.status === "connected"
          ? `<p class="mcp-no-tools">Connected, but this server exposes no tools.</p>`
          : "";
      return `<article class="mcp-card" data-status="${escapeHtml(status)}">
        <div class="mcp-head">
          <div class="mcp-title">
            <span class="status-dot ${dot}" aria-hidden="true"></span>
            <strong>${escapeHtml(server.name)}</strong>
            <span class="mcp-status">${escapeHtml(statusText)}</span>
          </div>
          <div class="mcp-actions">
            <button type="button" class="icon-btn tiny" data-action="mcp-refresh" data-id="${id}" title="Connect and refresh tools" aria-label="Refresh ${escapeHtml(server.name)}">${icon("refresh", 13)}</button>
            <button type="button" class="icon-btn tiny" data-action="mcp-edit" data-id="${id}" title="Edit server" aria-label="Edit ${escapeHtml(server.name)}">${icon("sliders", 13)}</button>
            <button type="button" class="icon-btn tiny" data-action="mcp-remove" data-id="${id}" title="Remove server" aria-label="Remove ${escapeHtml(server.name)}">${icon("trash", 13)}</button>
          </div>
        </div>
        <code class="mcp-cmd" title="${escapeHtml(commandLine)}">${escapeHtml(commandLine)}</code>
        ${server.error ? `<p class="mcp-error">${icon("alert", 12)}<span>${escapeHtml(server.error)}</span></p>` : ""}
        ${tools}
      </article>`;
    })
    .join("");
}

function decisionLabel(decision: string): string {
  switch (decision) {
    case "executed":
      return "Ran";
    case "executed_error":
      return "Ran · error";
    case "approved":
      return "Approved";
    case "approved_all":
      return "Approved · all";
    case "auto_approved":
      return "Auto-approved";
    case "rejected":
      return "Rejected";
    case "blocked":
      return "Blocked";
    default:
      return decision;
  }
}

export function auditHtml(entries: AuditEntry[]): string {
  if (!entries.length) {
    return `<div class="audit-empty">${icon("shield", 20)}<p>Nothing recorded yet. Approved, rejected, blocked and auto-run actions appear here.</p></div>`;
  }
  return entries
    .map(
      (entry) => `<article class="audit-item" data-risk="${escapeHtml(entry.risk)}" data-decision="${escapeHtml(entry.decision)}">
        <div class="audit-top">
          <span class="audit-tool">${escapeHtml(entry.tool)}</span>
          <span class="audit-chip">${escapeHtml(decisionLabel(entry.decision))}</span>
          <time class="audit-time">${escapeHtml(clock(entry.createdAt))}</time>
        </div>
        <p class="audit-summary">${escapeHtml(entry.summary)}</p>
        ${entry.detail ? `<p class="audit-detail">${escapeHtml(entry.detail)}</p>` : ""}
      </article>`,
    )
    .join("");
}
