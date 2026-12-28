# RAI

## Take a conversation with you

After a response finishes, choose **Copy chat as Markdown** above the messages. Paste into an editor to review the exchange under You and RAI headings. The export uses the displayed text when available and excludes system and tool roles.

The clipboard may sync across devices. Review prompts, model output and any pasted document text before sharing. For a quick check, send two messages, copy the chat and verify that both turns appear in order. If the WebView denies access, select the messages manually.

![Windows 11](https://img.shields.io/badge/Windows-11-0078D4) ![Tauri 2](https://img.shields.io/badge/Tauri-2-117788)

A Windows desktop assistant for streaming conversations, voice input and supervised computer actions. Keep chat history locally and choose a hosted provider or a local model server.

## What is implemented

- Persistent local conversations in SQLite.
- Multi-provider SSE streaming chat: OpenAI-compatible, Anthropic (Claude), Google Gemini, and Ollama / LM Studio.
- API keys stored through the Windows credential backend, not in the SQLite database or settings file.
- Model, endpoint, language and theme settings (Dark graphite / Light).
- Markdown rendering with syntax highlighting, sanitisation (DOMPurify), copy and read-aloud actions.
- Browser-native speech input and speech synthesis when supported by WebView2.
- Official **Sign in with ChatGPT** account mode: OAuth/PKCE, no OpenAI API key, secure Windows Credential Manager tokens, and Responses API usage with `store: false`.
- Plain-text/code file attachment context (2 MB limit).
- Frameless custom title bar with native-style minimise / maximise / close controls and drag regions.
- **Skydive-style floating voice overlay**: a 300 x 180 logical, frameless, always-on-top, top-centre overlay with a frosted glass card, RAI bloom button, status capsule (`Ready` / `Listening` / ...), voice control, expand button, hover hotkey hint, and subtle entrance / idle animations. Entering floating mode saves the window bounds; leaving or dismissing restores them.
- **System-wide shortcut** registered natively (no extra dependencies): `Ctrl+Shift+Space` (falls back to `Ctrl+Alt+Space`, then `Ctrl+Shift+Alt+Space` if taken). From any app it summons the overlay; pressing it again dismisses it (hidden, bounds restored). The active shortcut is shown in tooltips and the overlay hint.
- Local intent approval flow, cancel-aware streaming, dry-run computer actions, and Esc-twice emergency stop.
- Command palette with `Ctrl+K` / `Cmd+K`, fuzzy command search, keyboard navigation, and executable core actions.
- Conversation rename with validated persistence in SQLite.

## Development

Install Node.js 24, current stable Rust (MSVC), Visual Studio C++ Desktop Build Tools with a Windows SDK, Git and WebView2. SQLite is compiled from bundled sources.

```powershell
git clone https://github.com/suryaprabhaz/RAI.git
cd RAI
npm ci
npm run tauri dev
```

Open Settings and select a provider. For example, start Ollama separately, run `ollama pull llama3.2`, select Ollama, set the endpoint to `http://127.0.0.1:11434/v1` and model to `llama3.2`. Save, start a conversation and ask “What is 17 times 4?” For cloud providers use the provider's current model ID and enter credentials in Settings. No .env file or model weights are bundled.

### Verification

```powershell
npm test
npm run build
cargo test --locked --manifest-path src-tauri/Cargo.toml
npm run tauri build
```

The final command builds an NSIS installer. The first two commands also work on Linux. The native desktop requires Windows for credential storage, UI Automation and input control.

## Architecture

```mermaid
flowchart LR
  UI[TypeScript WebView] <-->|Tauri IPC and events| Core[Rust commands]
  Core --> DB[(SQLite)]
  Core --> Vault[Credential Manager]
  Core -->|Streaming HTTP| Models[Model providers]
  Core --> Agent[Agent runner]
  Agent --> Gate[Tool policy and approvals]
  Gate --> OS[Windows UI Automation]
  Gate --> MCP[Local MCP servers]
```

| Path | Responsibility |
| --- | --- |
| src/ | WebView state, palette, overlay, Markdown and styles |
| src-tauri/src/lib.rs | IPC, chat history, streaming and settings |
| src-tauri/src/agent/ | Planning loop, provider adapters, permissions and task storage |
| src-tauri/src/mcp.rs | Local server processes and JSON-RPC |
| src-tauri/src/computer.rs and uia.rs | Screen capture and Windows controls |
| tests/ | Frontend regression suite |

## Troubleshooting

- If development startup stalls, check WebView2 and free port 1420. A standalone Vite tab has no Tauri backend.
- On connection failure check the server, model name and endpoint suffix. A remote endpoint can receive prompts and attachments. Read [security notes](SECURITY.md) before enabling tools.
- If linking fails, install the MSVC desktop workload and reopen the terminal. Use stable Rust with the checked-in lockfile.
- If a shortcut conflicts, inspect the fallback shown in the overlay. Speech availability depends on WebView2 and microphone permissions.

## Voice, screen and overlay notes

- Voice input and output use browser-native WebView speech APIs when the runtime provides them. No external voice backend is bundled or contacted.
- Screen observation and computer actions are gated: dry-run by default, explicit approval for local intents, and the emergency stop always wins.
- On Windows the transparent WebView is composited over a DWM-blurred, tinted surface. Instead of hiding that behaviour, the overlay leans into it as a dark frosted glass card that stays legible over light, dark and colourful desktops. True per-pixel cut-out transparency is not implemented.
- ChatGPT account mode follows OpenAI's official open-source Sign in with ChatGPT flow; it does not reuse ChatGPT web cookies or private web endpoints. See `docs/CHATGPT_ACCOUNT.md`.
- The agent supports multi-step autonomous computer-use loops with screenshots, Windows UI Automation, semantic waits, steering, approvals and cancellation. PDF/DOCX extraction is not implemented.

## Licenses

RAI is independently implemented; the Skydive-inspired visuals use original CSS and SVG only. Research references and third-party notices are recorded in `THIRD_PARTY/NOTICE.md`.
