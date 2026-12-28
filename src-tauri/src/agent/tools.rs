//! Tool definitions and the executor that turns model tool calls into real
//! Windows actions, MCP calls and screen observations.

use super::{McpBinding, ScreenView, TaskHandle, ToolDef};
use crate::computer;
use crate::mcp::McpManager;
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::AppHandle;
use tauri_plugin_opener::OpenerExt;

pub type ImageData = (String, String); // (media type, base64)

#[derive(Clone, Debug)]
pub struct ToolOutput {
    pub text: String,
    pub images: Vec<ImageData>,
    pub is_error: bool,
}

impl ToolOutput {
    pub fn ok(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            images: Vec::new(),
            is_error: false,
        }
    }

    pub fn err(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            images: Vec::new(),
            is_error: true,
        }
    }
}

// ---------------------------------------------------------------------------
// Definitions
// ---------------------------------------------------------------------------

fn object(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required
    })
}

pub fn builtin_tool_defs() -> Vec<ToolDef> {
    let point = || {
        json!({
            "x": { "type": "number", "description": "X coordinate in the latest screenshot's pixel grid." },
            "y": { "type": "number", "description": "Y coordinate in the latest screenshot's pixel grid." }
        })
    };
    let mut click_props = point();
    click_props["button"] = json!({
        "type": "string", "enum": ["left", "right", "middle"], "description": "Mouse button (default left)."
    });
    click_props["count"] = json!({
        "type": "integer", "minimum": 1, "maximum": 2, "description": "1 for a single click (default), 2 for a double click."
    });
    vec![
        ToolDef {
            name: "screenshot".into(),
            description: "Capture the primary screen and look at it. Always take a fresh screenshot after the screen changes so your coordinates stay accurate.".into(),
            parameters: object(json!({}), &[]),
        },
        ToolDef {
            name: "move_mouse".into(),
            description: "Move the mouse pointer to a point in the latest screenshot without clicking.".into(),
            parameters: object(point(), &["x", "y"]),
        },
        ToolDef {
            name: "click".into(),
            description: "Click at a point in the latest screenshot (left, right or middle; single or double).".into(),
            parameters: object(click_props, &["x", "y"]),
        },
        ToolDef {
            name: "drag".into(),
            description: "Press the left mouse button at one point, drag smoothly, and release at another point.".into(),
            parameters: object(
                json!({
                    "from_x": { "type": "number" }, "from_y": { "type": "number" },
                    "to_x": { "type": "number" }, "to_y": { "type": "number" },
                    "duration_ms": { "type": "integer", "minimum": 120, "maximum": 3000 }
                }),
                &["from_x", "from_y", "to_x", "to_y"],
            ),
        },
        ToolDef {
            name: "scroll".into(),
            description: "Scroll the mouse wheel. Optionally position the pointer at a point in the latest screenshot first.".into(),
            parameters: object(
                json!({
                    "direction": { "type": "string", "enum": ["up", "down"] },
                    "amount": { "type": "integer", "minimum": 1, "maximum": 15, "description": "Number of wheel notches (default 3)." },
                    "x": { "type": "number" }, "y": { "type": "number" }
                }),
                &["direction"],
            ),
        },
        ToolDef {
            name: "type_text".into(),
            description: "Type text with the keyboard into whatever currently has focus. Supports Unicode.".into(),
            parameters: object(
                json!({ "text": { "type": "string", "description": "The exact text to type." } }),
                &["text"],
            ),
        },
        ToolDef {
            name: "press_key".into(),
            description: "Press a key or key combination such as enter, tab, esc, ctrl+c, ctrl+shift+s, alt+tab or f5.".into(),
            parameters: object(
                json!({ "keys": { "type": "string", "description": "Key combo, e.g. ctrl+s." } }),
                &["keys"],
            ),
        },
        ToolDef {
            name: "wait".into(),
            description: "Wait for the UI to settle before taking the next screenshot.".into(),
            parameters: object(
                json!({ "ms": { "type": "integer", "minimum": 0, "maximum": 15000 } }),
                &["ms"],
            ),
        },
        ToolDef {
            name: "list_windows".into(),
            description: "List the visible top-level windows with their process names.".into(),
            parameters: object(json!({}), &[]),
        },
        ToolDef {
            name: "active_window".into(),
            description: "Get the title and process of the window that currently has focus.".into(),
            parameters: object(json!({}), &[]),
        },
        ToolDef {
            name: "read_ui".into(),
            description: "Read the foreground window's Windows UI Automation tree. Prefer semantic control ids over blind coordinates when available.".into(),
            parameters: object(json!({}), &[]),
        },
        ToolDef {
            name: "click_control".into(),
            description: "Activate a control from the latest read_ui result by semantic id, such as e3. Refuses stale or changed controls.".into(),
            parameters: object(json!({
                "id": { "type": "string", "description": "Control id from the latest read_ui result." }
            }), &["id"]),
        },
        ToolDef {
            name: "wait_for".into(),
            description: "Wait locally until UI Automation text appears, without spending another model turn.".into(),
            parameters: object(json!({
                "text": { "type": "string", "description": "Case-insensitive text or alternatives separated by |." },
                "timeout_ms": { "type": "integer", "minimum": 200, "maximum": 30000 }
            }), &["text"]),
        },
        ToolDef {
            name: "wait_gone".into(),
            description: "Wait locally until UI Automation text disappears.".into(),
            parameters: object(json!({
                "text": { "type": "string", "description": "Case-insensitive text or alternatives separated by |." },
                "timeout_ms": { "type": "integer", "minimum": 200, "maximum": 30000 }
            }), &["text"]),
        },
        ToolDef {
            name: "launch_app".into(),
            description: "Open an installed application by name. Allowed: notepad, calculator, explorer, chrome, edge, vscode, settings.".into(),
            parameters: object(
                json!({ "app": { "type": "string", "enum": ["notepad", "calculator", "explorer", "chrome", "edge", "vscode", "settings"] } }),
                &["app"],
            ),
        },
        ToolDef {
            name: "open_url".into(),
            description: "Open an http or https URL in the default browser.".into(),
            parameters: object(
                json!({ "url": { "type": "string", "description": "Full http(s) URL." } }),
                &["url"],
            ),
        },
        ToolDef {
            name: "finish".into(),
            description: "Call this when the goal is complete (or impossible) to deliver the final answer to the user.".into(),
            parameters: object(
                json!({ "summary": { "type": "string", "description": "What was accomplished, in the user's language." } }),
                &["summary"],
            ),
        },
    ]
}

fn slug(input: &str) -> String {
    let mut out = String::new();
    let mut last_underscore = false;
    for character in input.chars() {
        if character.is_ascii_alphanumeric() {
            out.push(character.to_ascii_lowercase());
            last_underscore = false;
        } else if !last_underscore && !out.is_empty() {
            out.push('_');
            last_underscore = true;
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    if out.is_empty() {
        "tool".into()
    } else {
        out
    }
}

/// Tool name for an MCP tool: `mcp__<server>__<tool>`, capped at 64 chars and
/// made unique against `existing`.
pub fn mcp_exposed_name(server_name: &str, tool_name: &str, existing: &[String]) -> String {
    let server = slug(server_name);
    let tool = slug(tool_name);
    let mut base = format!("mcp__{}__{}", server, tool);
    if base.len() > 64 {
        base.truncate(64);
        while base.ends_with('_') {
            base.pop();
        }
    }
    let mut name = base.clone();
    let mut suffix = 2;
    while existing.iter().any(|item| item == &name) {
        let tail = format!("_{suffix}");
        let keep = 64usize.saturating_sub(tail.len());
        name = format!("{}{}", &base[..base.len().min(keep)], tail);
        suffix += 1;
    }
    name
}

/// Exposes each MCP tool as `mcp__<server>__<tool>` (max 64 chars, unique).
pub fn mcp_bindings(catalog: &[crate::mcp::McpCatalogTool]) -> Vec<McpBinding> {
    let mut bindings: Vec<McpBinding> = Vec::new();
    let mut used: Vec<String> = Vec::new();
    for item in catalog {
        let name = mcp_exposed_name(&item.server_name, &item.tool.name, &used);
        used.push(name.clone());
        bindings.push(McpBinding {
            exposed_name: name,
            server_id: item.server_id.clone(),
            tool_name: item.tool.name.clone(),
            read_only: item.tool.read_only,
            def: ToolDef {
                name: String::new(), // filled below
                description: format!(
                    "[{}] {}",
                    item.server_name,
                    if item.tool.description.trim().is_empty() {
                        "MCP tool"
                    } else {
                        item.tool.description.trim()
                    }
                ),
                parameters: if item.tool.input_schema.is_object() {
                    item.tool.input_schema.clone()
                } else {
                    object(json!({}), &[])
                },
            },
        });
    }
    for binding in &mut bindings {
        binding.def.name = binding.exposed_name.clone();
    }
    bindings
}

// ---------------------------------------------------------------------------
// Argument helpers
// ---------------------------------------------------------------------------

fn check_parse(args: &Value) -> Result<(), String> {
    if let Some(message) = args.get("_parse_error").and_then(|v| v.as_str()) {
        return Err(format!(
            "{message} Call the tool again with a valid JSON object."
        ));
    }
    if !args.is_object() {
        return Err("Tool arguments must be a JSON object.".into());
    }
    Ok(())
}

fn arg_f64(args: &Value, key: &str) -> Result<f64, String> {
    args.get(key)
        .and_then(|v| v.as_f64())
        .ok_or_else(|| format!("Missing number \"{key}\"."))
}

fn arg_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .ok_or_else(|| format!("Missing text \"{key}\"."))
}

fn point_from_args(args: &Value, handle: &TaskHandle) -> Result<(i32, i32), String> {
    let x = arg_f64(args, "x")?;
    let y = arg_f64(args, "y")?;
    let view = handle
        .screen_view()
        .ok_or_else(|| "No screenshot yet. Call screenshot first and use its coordinate grid.".to_string())?;
    computer::scale_point(x, y, view.image_width, view.image_height, view.screen_width, view.screen_height)
}

/// Resolves a launch name to a verified executable or URI target.
fn launch_target(app: &str) -> Result<(&'static str, &'static str, bool), String> {
    let key = app.trim().to_ascii_lowercase();
    let (label, target, is_uri) = match key.as_str() {
        "notepad" => ("Notepad", "notepad.exe", false),
        "calculator" | "calc" => ("Calculator", "calc.exe", false),
        "explorer" | "file explorer" => ("File Explorer", "explorer.exe", false),
        "chrome" | "google chrome" => ("Google Chrome", "chrome.exe", false),
        "edge" | "microsoft edge" => ("Microsoft Edge", "msedge.exe", false),
        "vscode" | "vs code" | "visual studio code" => ("Visual Studio Code", "code.cmd", false),
        "settings" | "windows settings" => ("Windows Settings", "ms-settings:", true),
        other => return Err(format!("Launching \"{other}\" is not in the allowed app list.")),
    };
    if !is_uri && !executable_available(target) {
        return Err(format!("{label} does not seem to be installed ({target} not found)."));
    }
    Ok((label, target, is_uri))
}

fn executable_available(name: &str) -> bool {
    let Ok(path) = std::env::var("PATH") else {
        return false;
    };
    let current_dir = std::env::current_dir().ok();
    std::env::split_paths(&path).any(|dir| dir.join(name).is_file())
        || current_dir.map(|dir| dir.join(name).is_file()).unwrap_or(false)
}

fn launch(label: &str, target: &str, is_uri: bool) -> Result<String, String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW so the helper shell never flashes a console window.
        let mut command = if is_uri {
            std::process::Command::new("cmd")
        } else {
            std::process::Command::new("cmd")
        };
        command
            .args(["/C", "start", "", target])
            .creation_flags(0x0800_0000)
            .spawn()
            .map_err(|e| format!("Could not open {label}: {e}"))?;
        Ok(format!("Opened {label}."))
    }
    #[cfg(not(windows))]
    {
        let _ = (target, is_uri);
        Err(format!("Opening {label} is only supported on Windows."))
    }
}

// ---------------------------------------------------------------------------
// Execution
// ---------------------------------------------------------------------------

/// Runs a tool call. Blocking Win32 work happens on the blocking pool so the
/// async runtime (and Tauri commands) stay responsive.
pub async fn execute(
    app: AppHandle,
    tool: &str,
    args: &Value,
    handle: &Arc<TaskHandle>,
    mcp: &Arc<McpManager>,
    mcp_bindings: &[McpBinding],
    send_images: bool,
) -> ToolOutput {
    if let Err(message) = check_parse(args) {
        return ToolOutput::err(message);
    }
    let tool_owned = tool.to_string();
    let args_owned = args.clone();
    let handle_owned = handle.clone();
    let mcp_owned = mcp.clone();
    let bindings_owned = mcp_bindings.to_vec();
    let app_owned = app.clone();
    let result = tokio::task::spawn_blocking(move || {
        run_blocking(
            &app_owned,
            &tool_owned,
            &args_owned,
            &handle_owned,
            &mcp_owned,
            &bindings_owned,
            send_images,
        )
    })
    .await;
    match result {
        Ok(output) => output,
        Err(error) => ToolOutput::err(format!("The action could not be completed: {error}")),
    }
}

fn update_screen_view(handle: &TaskHandle, capture: &computer::Capture) {
    handle.set_screen_view(ScreenView {
        image_width: capture.image_width,
        image_height: capture.image_height,
        screen_width: capture.screen_width,
        screen_height: capture.screen_height,
    });
}

fn take_screenshot(handle: &TaskHandle, send_image: bool) -> Result<ToolOutput, String> {
    if handle.is_stopped() {
        return Err("Task stopped.".into());
    }
    let capture = computer::capture_screen(computer::AGENT_SCREENSHOT_MAX_WIDTH)?;
    update_screen_view(handle, &capture);
    let mut changed_tiles = None;
    if let Ok(mut previous) = handle.screen_grid.lock() {
        let current = crate::changes::grid_from_rgba(
            &capture.rgba,
            capture.image_width,
            capture.image_height,
        );
        if let Some(old) = previous.as_ref() {
            changed_tiles = Some(crate::changes::changed_tiles(old, &current));
        }
        *previous = Some(current);
    }
    let data = BASE64.encode(&capture.png);
    let change_note = changed_tiles
        .map(|count| format!(" Visual change detector: {count}/48 screen tiles changed since the last capture."))
        .unwrap_or_default();
    let text = format!(
        "Screenshot captured. Image grid: {}x{} px, physical screen: {}x{} px. Give click/mouse coordinates in the {}x{} image grid.",
        capture.image_width, capture.image_height, capture.screen_width, capture.screen_height,
        capture.image_width, capture.image_height
    ) + &change_note;
    let mut output = ToolOutput::ok(text);
    if send_image {
        output.images.push(("image/png".to_string(), data));
    } else {
        output.text.push_str(" Vision is turned off in Agent settings, so only the dimensions are available.");
    }
    Ok(output)
}

fn run_blocking(
    app: &AppHandle,
    tool: &str,
    args: &Value,
    handle: &Arc<TaskHandle>,
    mcp: &Arc<McpManager>,
    mcp_bindings: &[McpBinding],
    send_images: bool,
) -> ToolOutput {
    if handle.is_stopped() {
        return ToolOutput::err("Task stopped.");
    }
    let outcome: Result<ToolOutput, String> = match tool {
        "screenshot" => take_screenshot(handle, send_images),
        "move_mouse" => (|| {
            let (x, y) = point_from_args(args, handle)?;
            computer::move_mouse(x, y)?;
            Ok(ToolOutput::ok(format!("Cursor moved to ({x}, {y}) on screen.")))
        })(),
        "click" => (|| {
            let (x, y) = point_from_args(args, handle)?;
            let button = args.get("button").and_then(|v| v.as_str()).unwrap_or("left");
            let count = args.get("count").and_then(|v| v.as_u64()).unwrap_or(1).clamp(1, 2);
            computer::click(x, y, button, count >= 2)?;
            let verb = if count >= 2 {
                "Double-clicked"
            } else if button == "right" {
                "Right-clicked"
            } else if button == "middle" {
                "Middle-clicked"
            } else {
                "Clicked"
            };
            Ok(ToolOutput::ok(format!("{verb} at ({x}, {y}) on screen.")))
        })(),
        "drag" => (|| {
            let from = clone_with(args, "from_x", "x", "from_y", "y");
            let to = clone_with(args, "to_x", "x", "to_y", "y");
            let (sx1, sy1) = point_from_args(&from, handle)?;
            let (sx2, sy2) = point_from_args(&to, handle)?;
            let duration = args.get("duration_ms").and_then(|v| v.as_u64()).unwrap_or(650);
            computer::drag(sx1, sy1, sx2, sy2, duration)?;
            Ok(ToolOutput::ok(format!(
                "Dragged from ({sx1}, {sy1}) to ({sx2}, {sy2}) on screen."
            )))
        })(),
        "scroll" => (|| {
            let direction = arg_str(args, "direction")?;
            let notches = args.get("amount").and_then(|v| v.as_i64()).unwrap_or(3).clamp(1, 15);
            let signed = match direction {
                "up" => notches as i32,
                "down" => -(notches as i32),
                other => return Err(format!("Scroll direction must be up or down (got {other}).")),
            };
            let position = if args.get("x").is_some() && args.get("y").is_some() {
                let (x, y) = point_from_args(args, handle)?;
                Some((x, y))
            } else {
                None
            };
            computer::scroll(signed, position.map(|p| p.0), position.map(|p| p.1))?;
            Ok(ToolOutput::ok(format!(
                "Scrolled {direction} by {notches} notch(es){}.",
                position
                    .map(|(x, y)| format!(" at ({x}, {y})"))
                    .unwrap_or_default()
            )))
        })(),
        "type_text" => (|| {
            let text = arg_str(args, "text")?;
            if text.is_empty() {
                return Err("There is no text to type.".into());
            }
            if text.chars().count() > super::MAX_INPUT_CHARS {
                return Err(format!(
                    "Typed text is limited to {} characters per call.",
                    super::MAX_INPUT_CHARS
                ));
            }
            computer::type_text(text)?;
            Ok(ToolOutput::ok(format!(
                "Typed {} characters into the focused window.",
                text.chars().count()
            )))
        })(),
        "press_key" => (|| {
            let keys = arg_str(args, "keys")?;
            computer::press_key(keys)?;
            Ok(ToolOutput::ok(format!("Pressed {keys}.")))
        })(),
        "wait" => (|| {
            let ms = args.get("ms").and_then(|v| v.as_u64()).unwrap_or(1000).min(15_000);
            let started = Instant::now();
            while started.elapsed() < Duration::from_millis(ms) {
                if handle.is_stopped() {
                    return Err("Task stopped.".into());
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Ok(ToolOutput::ok(format!("Waited {:.1} seconds.", ms as f64 / 1000.0)))
        })(),
        "list_windows" => (|| {
            let windows = computer::list_windows();
            if windows.is_empty() {
                return Ok(ToolOutput::ok("No visible top-level windows were found."));
            }
            let lines: Vec<String> = windows
                .iter()
                .map(|w| {
                    let process = if w.process.is_empty() { "unknown" } else { &w.process };
                    format!("- {} [{}]", w.title, process)
                })
                .collect();
            Ok(ToolOutput::ok(format!("Visible windows:\n{}", lines.join("\n"))))
        })(),
        "active_window" => (|| {
            let active = computer::active_window()?;
            if active.title.is_empty() && active.process.is_empty() {
                return Ok(ToolOutput::ok("The foreground window has no title."));
            }
            Ok(ToolOutput::ok(format!(
                "Active window: \"{}\" (process: {}, pid: {}).",
                active.title,
                if active.process.is_empty() { "unknown" } else { &active.process },
                active.pid
            )))
        })(),
        "read_ui" => (|| {
            let tree = crate::uia::read_foreground()?;
            Ok(ToolOutput::ok(crate::uia::read_ui_result(&tree)))
        })(),
        "click_control" => (|| {
            let id = arg_str(args, "id")?;
            Ok(ToolOutput::ok(crate::uia::click_control(id)?))
        })(),
        "wait_for" | "wait_gone" => (|| {
            let text = arg_str(args, "text")?;
            let timeout = args.get("timeout_ms").and_then(|v| v.as_u64()).unwrap_or(10_000);
            let gone = tool == "wait_gone";
            Ok(ToolOutput::ok(crate::uia::wait_for_text(
                text,
                gone,
                timeout,
                &|| handle.is_stopped(),
            )?))
        })(),
        "launch_app" => (|| {
            let requested = arg_str(args, "app")?;
            let (label, target, is_uri) = launch_target(requested)?;
            let message = launch(label, target, is_uri)?;
            Ok(ToolOutput::ok(message))
        })(),
        "open_url" => (|| {
            let url = arg_str(args, "url")?.trim();
            let parsed = reqwest::Url::parse(url).map_err(|_| "That URL is not valid.".to_string())?;
            if parsed.scheme() != "http" && parsed.scheme() != "https" {
                return Err("Only http and https links can be opened.".into());
            }
            app.opener()
                .open_url(parsed.as_str(), None::<&str>)
                .map_err(|e| format!("Could not open the browser: {e}"))?;
            Ok(ToolOutput::ok(format!("Opened {parsed} in the default browser.")))
        })(),
        other if other.starts_with("mcp__") => (|| {
            let binding = mcp_bindings
                .iter()
                .find(|binding| binding.exposed_name == other)
                .ok_or_else(|| "That MCP tool is no longer available. Check the MCP servers in Settings.".to_string())?;
            let result = mcp.call_tool(&binding.server_id, &binding.tool_name, args.clone())?;
            Ok(ToolOutput::ok(result))
        })(),
        other => Err(format!("Unknown tool \"{other}\".")),
    };
    match outcome {
        Ok(output) => output,
        Err(message) => ToolOutput::err(message),
    }
}

/// Builds a tiny argument object with renamed keys (used for drag corners).
fn clone_with(args: &Value, x_key: &str, new_x: &str, y_key: &str, new_y: &str) -> Value {
    let mut result = serde_json::Map::new();
    if let Some(value) = args.get(x_key) {
        result.insert(new_x.to_string(), value.clone());
    }
    if let Some(value) = args.get(y_key) {
        result.insert(new_y.to_string(), value.clone());
    }
    Value::Object(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn launch_allowlist_is_closed() {
        assert_eq!(launch_target("Notepad").unwrap().1, "notepad.exe");
        assert!(launch_target("cmd").is_err());
        assert!(launch_target("powershell").is_err());
        assert!(launch_target("msedge.exe").is_err());
    }

    #[test]
    fn mcp_tool_names_are_slugged_capped_and_unique() {
        assert_eq!(
            mcp_exposed_name("My Files!", "read.file", &[]),
            "mcp__my_files__read_file"
        );
        let long_server = "s".repeat(70);
        let long_tool = "t".repeat(70);
        let first = mcp_exposed_name(&long_server, &long_tool, &[]);
        assert!(first.len() <= 64 && first.starts_with("mcp__"));
        let second = mcp_exposed_name(&long_server, &long_tool, &[first.clone()]);
        assert!(second.len() <= 64);
        assert_ne!(first, second);
        assert!(second.ends_with("_2"));
    }

    #[test]
    fn builtin_definitions_cover_the_expected_tools() {
        let names: Vec<String> = builtin_tool_defs().into_iter().map(|d| d.name).collect();
        for expected in [
            "screenshot",
            "move_mouse",
            "click",
            "drag",
            "scroll",
            "type_text",
            "press_key",
            "wait",
            "list_windows",
            "active_window",
            "read_ui",
            "click_control",
            "wait_for",
            "wait_gone",
            "launch_app",
            "open_url",
            "finish",
        ] {
            assert!(names.contains(&expected.to_string()), "missing {expected}");
        }
    }

    #[test]
    fn drag_corner_renaming_builds_point_arguments() {
        let args = json!({ "from_x": 10, "from_y": 20, "to_x": 30, "to_y": 40 });
        assert_eq!(
            clone_with(&args, "from_x", "x", "from_y", "y"),
            json!({ "x": 10, "y": 20 })
        );
        assert_eq!(
            clone_with(&args, "to_x", "x", "to_y", "y"),
            json!({ "x": 30, "y": 40 })
        );
    }
}
