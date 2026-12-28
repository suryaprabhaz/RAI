import { LANGUAGES, PROVIDERS, escapeHtml } from "./config";
import { bloomSvg } from "./bloom";
import { icon } from "./icons";

function languageOptions(): string {
  return LANGUAGES.map(
    (language) => `<option value="${escapeHtml(language.code)}">${escapeHtml(language.label)}</option>`,
  ).join("");
}

function providerOptions(): string {
  return Object.entries(PROVIDERS)
    .map(([key, preset]) => `<option value="${escapeHtml(key)}">${escapeHtml(preset.label)}</option>`)
    .join("");
}

/**
 * Static application chrome. Dynamic regions are filled in by main.ts so that
 * typing focus, open dialogs and form state survive every update.
 */
export function buildShellHtml(): string {
  return `
<div class="shell" id="app-shell">
  <aside class="sidebar" aria-label="Sessions">
    <div class="side-head side-wide">
      <div class="brand">
        ${bloomSvg("brand-bloom")}
        <span class="brand-word">RAI</span>
      </div>
      <button type="button" class="icon-btn" data-action="toggle-sidebar" title="Collapse sidebar (Ctrl+B)" aria-label="Collapse sidebar">${icon("panel", 17)}</button>
    </div>
    <div class="rail-top">
      <button type="button" class="icon-btn" data-action="toggle-sidebar" title="Expand sidebar (Ctrl+B)" aria-label="Expand sidebar">${icon("panel", 17)}</button>
    </div>

    <button type="button" class="new-chat side-wide" data-action="new-chat" title="New session (Ctrl+N)">
      ${icon("plus", 16)}<span>New session</span><kbd>Ctrl N</kbd>
    </button>
    <div class="rail-item">
      <button type="button" class="icon-btn" data-action="new-chat" title="New session (Ctrl+N)" aria-label="New session">${icon("plus", 18)}</button>
    </div>

    <div class="side-search side-wide">
      ${icon("search", 15)}
      <input id="conv-search" type="search" placeholder="Search sessions" autocomplete="off" spellcheck="false" aria-label="Search sessions">
    </div>

    <div class="list-label side-wide">Sessions</div>
    <nav class="conv-list side-wide" id="conv-list" aria-label="Conversations"></nav>

    <div class="side-foot side-wide">
      <div class="provider-line" id="provider-line"></div>
      <div class="side-foot-row">
        <button type="button" class="side-action danger" data-action="emergency" id="side-emergency">
          ${icon("stop", 15)}<span id="side-emergency-label">Emergency stop</span>
        </button>
        <button type="button" class="icon-btn" data-action="open-settings" title="Settings (Ctrl+,)" aria-label="Settings">${icon("sliders", 17)}</button>
      </div>
    </div>

    <div class="rail-foot">
      <button type="button" class="icon-btn rail-action" data-action="toggle-float" title="Float overlay" aria-label="Float overlay">${icon("pip", 17)}</button>
      <button type="button" class="icon-btn rail-action" data-action="toggle-panel" data-panel="memory" title="Memory" aria-label="Memory">${icon("memory", 17)}</button>
      <button type="button" class="icon-btn rail-action" data-action="toggle-panel" data-panel="agent" title="Agent" aria-label="Agent">${icon("spark", 17)}</button>
      <div class="rail-spacer"></div>
      <button type="button" class="icon-btn rail-danger" data-action="emergency" title="Emergency stop" aria-label="Emergency stop">${icon("stop", 17)}</button>
      <button type="button" class="icon-btn" data-action="open-settings" title="Settings (Ctrl+,)" aria-label="Settings">${icon("sliders", 17)}</button>
    </div>
  </aside>

  <section class="workspace" aria-label="RAI workspace">
    <header class="main-bar" data-tauri-drag-region>
      <div class="conv-title-wrap" data-tauri-drag-region>
        <span class="conv-title" id="conv-title" data-tauri-drag-region>New session</span>
      </div>
      <div class="overlay-slot" id="overlay-slot">
        <div class="overlay-capsule" id="overlay-capsule" data-state="idle" role="status" aria-live="polite">
          <button type="button" class="capsule-logo" data-action="orb-click" title="Talk to RAI" aria-label="Talk to RAI">${bloomSvg("capsule-bloom")}</button>
          <span class="capsule-label" id="capsule-label">Ready</span>
          <button type="button" class="capsule-btn" id="capsule-btn" data-action="orb-primary" title="Voice input" aria-label="Voice input">${icon("mic", 14)}</button>
        </div>
      </div>
      <div class="bar-actions">
        <button type="button" class="icon-btn" data-action="toggle-float" title="Float overlay" aria-label="Float overlay">${icon("pip", 18)}</button>
        <button type="button" class="icon-btn" data-action="toggle-panel" data-panel="memory" title="Memory" aria-label="Memory">${icon("memory", 18)}</button>
        <button type="button" class="icon-btn" data-action="toggle-panel" data-panel="agent" title="Agent" aria-label="Agent">${icon("spark", 18)}</button>
        <span class="bar-sep" aria-hidden="true"></span>
        <button type="button" class="icon-btn win-btn" data-action="win-min" title="Minimize" aria-label="Minimize">${icon("minus", 15)}</button>
        <button type="button" class="icon-btn win-btn" data-action="win-max" title="Maximize" aria-label="Maximize">${icon("maximize", 14)}</button>
        <button type="button" class="icon-btn win-btn win-close" data-action="win-close" title="Close" aria-label="Close RAI">${icon("x", 15)}</button>
      </div>
    </header>

    <div class="live-caption" id="live-caption" hidden aria-live="polite"></div>

    <main class="stage" id="stage">
      <div class="stage-inner" id="stage-inner"></div>
    </main>

    <div class="composer-zone">
      <div class="stop-banner" id="stop-banner" hidden role="alert">
        ${icon("stop", 16)}
        <span>Emergency stop is active. Replies and computer actions are blocked until you reset it.</span>
        <button type="button" class="banner-btn" data-action="emergency">Reset emergency stop</button>
      </div>
      <div class="composer" id="composer">
        <div class="attach-row" id="attach-row" hidden></div>
        <textarea id="prompt" rows="1" placeholder="Ask RAI anything, or tell it what to do…" autocomplete="off" spellcheck="true" aria-label="Message RAI"></textarea>
        <div class="composer-row">
          <div class="composer-left">
            <button type="button" class="icon-btn" id="attach-btn" data-action="attach" title="Attach a text file" aria-label="Attach a text file">${icon("paperclip", 17)}</button>
            <button type="button" class="mini-pill" data-action="toggle-wake" title="Hands-free listening: say “Hey RAI”">${icon("wave", 14)}<span>Wake word</span></button>
            <span class="composer-hint" id="composer-hint"></span>
          </div>
          <div class="composer-right">
            <button type="button" class="icon-btn" id="mic-btn" data-action="orb-click" title="Voice input" aria-label="Voice input">${icon("mic", 18)}</button>
            <button type="button" class="send-btn" id="send-btn" data-action="send" title="Send" aria-label="Send">${icon("arrow-up", 18)}</button>
          </div>
        </div>
      </div>
      <div class="composer-foot">
        <span class="foot-note">Review actions before approving them.</span>
        <span class="foot-keys" id="composer-foot-keys"></span>
      </div>
    </div>

    <aside class="panel" id="panel-memory" hidden aria-label="Long-term memory">
      <div class="panel-head">
        <div>
          <span class="panel-kicker">Long-term memory</span>
          <h2>What RAI remembers</h2>
        </div>
        <button type="button" class="icon-btn" data-action="close-panel" aria-label="Close memory panel">${icon("x", 17)}</button>
      </div>
      <p class="panel-note">Notes you add here are shared with RAI in every conversation and stored locally in RAI's own database.</p>
      <form class="mem-form" id="mem-form" autocomplete="off">
        <input id="mem-input" type="text" maxlength="500" placeholder="Add a fact or preference…" aria-label="New memory">
        <button type="submit" class="btn primary small">${icon("plus", 14)}<span>Add</span></button>
      </form>
      <p class="form-error" id="mem-error" hidden></p>
      <div class="mem-list" id="mem-list"></div>
    </aside>

    <aside class="panel" id="panel-agent" hidden aria-label="Agent">
      <div class="panel-head">
        <div>
          <span class="panel-kicker">Autonomous desktop agent</span>
          <h2>Agent</h2>
        </div>
        <button type="button" class="icon-btn" data-action="close-panel" aria-label="Close agent panel">${icon("x", 17)}</button>
      </div>

      <div class="agent-tabs" role="tablist" aria-label="Agent sections">
        <button type="button" class="agent-tab is-active" role="tab" id="agent-tab-btn-run" aria-controls="agent-tab-run" aria-selected="true" data-action="agent-tab" data-tab="run">Task</button>
        <button type="button" class="agent-tab" role="tab" id="agent-tab-btn-manual" aria-controls="agent-tab-manual" aria-selected="false" data-action="agent-tab" data-tab="manual">Manual</button>
        <button type="button" class="agent-tab" role="tab" id="agent-tab-btn-mcp" aria-controls="agent-tab-mcp" aria-selected="false" data-action="agent-tab" data-tab="mcp">MCP</button>
        <button type="button" class="agent-tab" role="tab" id="agent-tab-btn-audit" aria-controls="agent-tab-audit" aria-selected="false" data-action="agent-tab" data-tab="audit">Audit</button>
      </div>

      <div class="agent-tab-panel" id="agent-tab-run" role="tabpanel" aria-labelledby="agent-tab-btn-run">
        <div class="agent-model-line" id="agent-model-line"></div>
        <div class="agent-console">
          <label class="agent-goal-label" for="agent-goal">What should RAI do?</label>
          <textarea id="agent-goal" rows="3" maxlength="4000" placeholder="e.g. Open Notepad, type a short packing list for a rainy weekend, and leave it unsaved"></textarea>
          <div class="agent-console-row">
            <label class="check agent-approve-check"><input id="agent-approve-all" type="checkbox"><span>Approve every action in this task</span></label>
            <div class="agent-console-btns">
              <button type="button" class="btn ghost small agent-stop-btn" data-action="agent-stop" id="agent-stop-btn" hidden>${icon("square", 12)}<span>Stop</span></button>
              <button type="button" class="btn primary small" data-action="agent-start" id="agent-start-btn">${icon("play", 12)}<span>Run task</span></button>
            </div>
          </div>
          <p class="form-error" id="agent-error" hidden role="alert"></p>
        </div>

        <div class="agent-approval-slot" id="agent-approval-slot"></div>
        <div class="agent-run-head" id="agent-run-head"></div>

        <div class="agent-shot" id="agent-shot-box" hidden>
          <img id="agent-shot-img" alt="Screen last seen by the agent" hidden>
          <div class="agent-shot-empty" id="agent-shot-empty">No screenshot yet.</div>
          <div class="agent-shot-caption" id="agent-shot-caption"></div>
        </div>

        <ol class="agent-timeline" id="agent-timeline" aria-live="polite"></ol>

        <section class="panel-section agent-history-section">
          <div class="section-head">
            <h3>Task history</h3>
            <div class="section-actions">
              <button type="button" class="ghost-btn" data-action="agent-clear" title="Clear finished tasks">${icon("trash", 12)}<span>Clear</span></button>
              <button type="button" class="ghost-btn" data-action="agent-refresh" title="Refresh tasks">${icon("refresh", 12)}<span>Refresh</span></button>
            </div>
          </div>
          <div class="agent-history" id="agent-history"></div>
        </section>
      </div>

      <div class="agent-tab-panel" id="agent-tab-manual" role="tabpanel" aria-labelledby="agent-tab-btn-manual" hidden>
        <p class="panel-note">${icon("shield", 14)}<span>Manual controls for the older screen tools. Snapshots stay on this PC until you run an action yourself.</span></p>

        <section class="panel-section">
          <div class="section-head">
            <h3>Active window</h3>
            <button type="button" class="ghost-btn" data-action="refresh-window">${icon("refresh", 13)}<span>Refresh</span></button>
          </div>
          <div class="kv" id="active-window">Not checked yet.</div>
        </section>

        <section class="panel-section">
          <div class="section-head">
            <h3>Screen snapshot</h3>
            <button type="button" class="ghost-btn" data-action="capture-screen">${icon("screen", 13)}<span>Capture</span></button>
          </div>
          <div class="snap" id="snap-box">
            <div class="snap-empty" id="snap-empty">Capture the primary display to preview what RAI can see.</div>
            <img id="snap-img" alt="Captured screen preview" hidden>
          </div>
          <div class="snap-meta" id="snap-meta"></div>
        </section>

        <section class="panel-section">
          <div class="section-head">
            <h3>Action console</h3>
          </div>
          <div class="agent-form">
            <label class="field"><span>Action</span>
              <select id="agent-action">
                <option value="click">Left-click</option>
                <option value="double_click">Double-click</option>
                <option value="right_click">Right-click</option>
                <option value="move">Move cursor</option>
                <option value="type_text">Type text</option>
              </select>
            </label>
            <div class="agent-coords" id="agent-coords">
              <label class="field"><span>X</span><input id="agent-x" type="number" min="0" max="100000" step="1" value="100" inputmode="numeric"></label>
              <label class="field"><span>Y</span><input id="agent-y" type="number" min="0" max="100000" step="1" value="100" inputmode="numeric"></label>
            </div>
            <label class="field" id="agent-text-wrap" hidden><span>Text to type</span>
              <input id="agent-text" type="text" maxlength="10000" placeholder="Sent to the focused window" autocomplete="off">
            </label>
            <label class="check"><input id="agent-dry" type="checkbox" checked><span>Dry run — preview only, nothing moves</span></label>
            <button type="button" class="btn primary" data-action="run-action" id="agent-run">${icon("arrow-up", 15)}<span>Run dry-run</span></button>
            <div class="agent-result" id="agent-result" hidden role="status"></div>
          </div>
        </section>
      </div>

      <div class="agent-tab-panel" id="agent-tab-mcp" role="tabpanel" aria-labelledby="agent-tab-btn-mcp" hidden>
        <p class="panel-note">${icon("server", 14)}<span>MCP servers run locally over stdio. Tools marked read-only run automatically; every other MCP tool asks for approval.</span></p>
        <div class="mcp-list" id="mcp-list"></div>
        <form class="mcp-form" id="mcp-form" autocomplete="off">
          <div class="section-head">
            <h3 id="mcp-form-title">Add MCP server</h3>
            <button type="button" class="ghost-btn" data-action="mcp-reset" id="mcp-reset" hidden>${icon("x", 12)}<span>Cancel edit</span></button>
          </div>
          <input type="hidden" id="mcp-id" value="">
          <label class="field"><span>Name</span><input id="mcp-name" type="text" maxlength="60" spellcheck="false" placeholder="Files"></label>
          <label class="field"><span>Command</span><input id="mcp-command" type="text" maxlength="260" spellcheck="false" placeholder="npx"></label>
          <label class="field"><span>Arguments <em>space-separated, quotes supported</em></span><textarea id="mcp-args" rows="2" spellcheck="false" placeholder="-y @modelcontextprotocol/server-filesystem &quot;path to folder&quot;"></textarea></label>
          <label class="check"><input id="mcp-enabled" type="checkbox" checked><span>Enabled — start when an agent task runs</span></label>
          <p class="form-error" id="mcp-error" hidden role="alert"></p>
          <div class="agent-console-row">
            <span></span>
            <button type="submit" class="btn primary small" id="mcp-save-btn">${icon("plus", 13)}<span>Save server</span></button>
          </div>
        </form>
      </div>

      <div class="agent-tab-panel" id="agent-tab-audit" role="tabpanel" aria-labelledby="agent-tab-btn-audit" hidden>
        <p class="panel-note">${icon("shield", 14)}<span>Every action the agent considers — approved, rejected, blocked or auto-run — is recorded locally.</span></p>
        <div class="section-head">
          <h3>Recent activity</h3>
          <button type="button" class="ghost-btn" data-action="audit-refresh">${icon("refresh", 12)}<span>Refresh</span></button>
        </div>
        <div class="audit-list" id="audit-list"></div>
      </div>
    </aside>
  </section>
</div>

<div class="float-shell" id="float-shell" data-tauri-drag-region hidden>
  <button type="button" class="float-bloom-btn" id="float-bloom" data-action="orb-click" title="Click to talk · Drag to move" aria-label="Talk to RAI">${bloomSvg("float-bloom")}</button>
  <button type="button" class="float-expand" data-action="exit-float" title="Open RAI" aria-label="Open RAI">${icon("expand", 14)}</button>
  <div class="float-pill" id="float-pill" data-state="idle">
    <span class="float-pill-logo">${bloomSvg("pill-bloom")}</span>
    <span class="float-pill-label" id="float-label">Ready</span>
    <button type="button" class="capsule-btn" id="float-btn" data-action="orb-primary" aria-label="Voice input">${icon("mic", 13)}</button>
  </div>
  <div class="float-hint">Press <kbd id="float-hotkey-hint">Ctrl+Shift+Space</kbd> to dismiss</div>
  <div class="float-caption" id="float-caption" hidden></div>
</div>

<dialog id="settings-dialog" class="sheet" aria-labelledby="settings-title">
  <form id="settings-form" class="settings" autocomplete="off">
    <div class="dialog-head">
      <div>
        <span class="panel-kicker">Preferences</span>
        <h2 id="settings-title">RAI settings</h2>
      </div>
      <button type="button" class="icon-btn" data-action="close-settings" aria-label="Close settings">${icon("x", 17)}</button>
    </div>
    <section class="settings-section">
      <div class="settings-section-head">
        <div>
          <h3>General</h3>
          <p class="settings-section-note">Provider, model, base URL and interface language.</p>
        </div>
      </div>
      <div class="form-grid">
        <label class="field"><span>Provider</span><select id="setting-provider">${providerOptions()}</select></label>
        <label class="field"><span>Model</span><input id="setting-model" type="text" spellcheck="false"></label>
        <label class="field field-wide"><span>Base URL</span><input id="setting-url" type="text" spellcheck="false"></label>
        <label class="field field-wide"><span>API key <em id="setting-key-hint"></em></span><input id="setting-key" type="password" autocomplete="off" spellcheck="false" placeholder="Paste API key"></label>
        <label class="field"><span>Language</span><select id="setting-lang">${languageOptions()}</select></label>
      </div>
      <div class="form-checks">
        <label class="check"><input id="setting-speak" type="checkbox"><span>Read replies aloud automatically</span></label>
        <label class="check"><input id="setting-enter" type="checkbox"><span>Send with Enter (Shift+Enter starts a new line)</span></label>
      </div>
    </section>
    <section class="settings-section">
      <div class="settings-section-head">
        <div>
          <h3>Appearance</h3>
          <p class="settings-section-note">Visual presentation of the interface.</p>
        </div>
      </div>
      <label class="field field-wide"><span>Theme</span><select id="setting-theme"><option value="dark">Dark · graphite</option><option value="light">Light · silver</option></select></label>
    </section>
    <div class="settings-section chatgpt-settings">
      <div class="chatgpt-account-card">
        <div class="chatgpt-account-mark" aria-hidden="true">${icon("spark", 18)}</div>
        <div class="chatgpt-account-copy">
          <div class="chatgpt-account-title"><h3>ChatGPT</h3><span class="chatgpt-official">Official</span></div>
          <p>Use your ChatGPT plan in RAI. No API key to copy or manage.</p>
        </div>
        <span class="chatgpt-status-dot" id="chatgpt-status-dot" aria-hidden="true"></span>
      </div>
      <p class="chatgpt-status" id="chatgpt-status">Not connected. Select ChatGPT account above, then continue with ChatGPT.</p>
      <div class="chatgpt-actions">
        <button type="button" class="chatgpt-login-btn" data-action="chatgpt-login"><span class="chatgpt-login-glyph">✦</span>Continue with ChatGPT</button>
        <button type="button" class="btn ghost" data-action="chatgpt-logout">Disconnect</button>
      </div>
      <p class="chatgpt-privacy">RAI uses OpenAI’s authorization flow and stores tokens in Windows Credential Manager. It does not read ChatGPT web cookies.</p>
    </div>
    <div class="settings-section">
      <div class="settings-section-head">
        <h3>Agent</h3>
        <span class="settings-section-note">For autonomous tasks that see the screen and act</span>
      </div>
      <label class="check"><input id="setting-agent-use-chat" type="checkbox"><span>Use the chat provider &amp; model for agent tasks</span></label>
      <div class="form-grid agent-settings-grid" id="agent-settings-fields">
        <label class="field"><span>Agent provider</span><select id="setting-agent-provider">${providerOptions()}</select></label>
        <label class="field"><span>Agent model</span><input id="setting-agent-model" type="text" spellcheck="false" placeholder="gpt-4o-mini"></label>
        <label class="field field-wide"><span>Agent base URL</span><input id="setting-agent-url" type="text" spellcheck="false" placeholder="http://127.0.0.1:11434/v1"></label>
        <label class="field field-wide"><span>Agent API key <em id="setting-agent-key-hint"></em></span><input id="setting-agent-key" type="password" autocomplete="off" spellcheck="false" placeholder="Paste API key"></label>
        <label class="field"><span>Approval mode</span>
          <select id="setting-agent-approval">
            <option value="ask">Ask before consequential actions</option>
            <option value="auto">Run without asking (blocked actions still refused)</option>
          </select>
        </label>
        <label class="field"><span>Max steps per task</span><input id="setting-agent-steps" type="number" min="1" max="40" step="1" value="20" inputmode="numeric"></label>
      </div>
      <div class="form-checks agent-checks">
        <label class="check"><input id="setting-agent-vision" type="checkbox"><span>Send fresh screenshots to the model (needs a vision-capable model)</span></label>
      </div>
    </div>
    <p class="form-note">${icon("lock", 14)}<span>API keys are kept in Windows Credential Manager — never in settings files or the chat database.</span></p>
    <p class="form-error" id="settings-error" hidden></p>
    <div class="dialog-actions">
      <button type="button" class="btn ghost" data-action="close-settings">Cancel</button>
      <button type="submit" class="btn primary" id="settings-save">Save changes</button>
    </div>
  </form>
</dialog>

<div id="toast-root" aria-live="polite"></div>
`;
}
