//! Safety gate for agent actions.
//!
//! Every tool call is classified before it can run:
//! - `ReadOnly`: inspection / navigation that cannot change computer state.
//! - `Consequential`: changes the desktop; asks for approval unless the user
//!   opted into "approve all" for the task or configured automatic approval.
//! - `Blocked`: hard-rejected regardless of approval because the combination is
//!   dangerous (for example opening the Windows Run dialog or closing windows).

use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Risk {
    ReadOnly,
    Consequential,
    Blocked(String),
}

/// Built-in tools that never change computer state.
const READ_ONLY_TOOLS: &[&str] = &[
    "screenshot",
    "move_mouse",
    "scroll",
    "wait",
    "list_windows",
    "active_window",
    "read_ui",
    "wait_for",
    "wait_gone",
    "finish",
];

/// Built-in tools that change computer state and need approval.
const CONSEQUENTIAL_TOOLS: &[&str] = &[
    "click",
    "click_control",
    "drag",
    "type_text",
    "press_key",
    "launch_app",
    "open_url",
];

/// Key combinations that open security-sensitive Windows surfaces. Typing into
/// them could let a model escape the desktop sandbox of "normal" apps, so they
/// are refused even with approval.
const BLOCKED_COMBOS: &[&[&str]] = &[
    &["win", "r"],
    &["win", "l"],
    &["alt", "f4"],
    &["ctrl", "shift", "esc"],
    &["ctrl", "alt", "del"],
    &["ctrl", "alt", "delete"],
];

fn combo_tokens(combo: &str) -> Vec<String> {
    combo
        .split('+')
        .map(|token| token.trim().to_ascii_lowercase())
        .filter(|token| !token.is_empty())
        .collect()
}

/// True when the combination matches a blocked shortcut (order-insensitive
/// for modifiers, but the main key must be present).
pub fn is_blocked_combo(combo: &str) -> Option<&'static str> {
    let tokens = combo_tokens(combo);
    for blocked in BLOCKED_COMBOS {
        if blocked.len() == tokens.len() && blocked.iter().all(|item| tokens.iter().any(|t| t == item)) {
            return Some(match *blocked {
                ["win", "r"] => "Opening the Windows Run dialog is blocked for safety.",
                ["win", "l"] => "Locking the workstation is blocked.",
                ["alt", "f4"] => "Closing windows with Alt+F4 is blocked; ask the user instead.",
                ["ctrl", "shift", "esc"] => "Opening Task Manager is blocked for safety.",
                _ => "That key combination can change system security settings and is blocked.",
            });
        }
    }
    None
}

/// Classifies a tool invocation. `mcp_read_only` is ignored for built-in tools.
pub fn classify(tool: &str, args: &Value, mcp_read_only: bool) -> Risk {
    if READ_ONLY_TOOLS.contains(&tool) {
        return Risk::ReadOnly;
    }
    if CONSEQUENTIAL_TOOLS.contains(&tool) {
        if tool == "press_key" {
            let combo = args.get("keys").and_then(|v| v.as_str()).unwrap_or("");
            if let Some(reason) = is_blocked_combo(combo) {
                return Risk::Blocked(reason.to_string());
            }
        }
        if tool == "open_url" {
            let url = args.get("url").and_then(|v| v.as_str()).unwrap_or("");
            let lower = url.trim().to_ascii_lowercase();
            if !(lower.starts_with("http://") || lower.starts_with("https://")) {
                return Risk::Blocked("Only http and https links can be opened.".into());
            }
        }
        return Risk::Consequential;
    }
    if tool.starts_with("mcp__") {
        if mcp_read_only {
            Risk::ReadOnly
        } else {
            Risk::Consequential
        }
    } else {
        Risk::Blocked(format!("Unknown tool \"{tool}\"."))
    }
}

fn short(value: Option<&Value>, limit: usize) -> String {
    let text = match value {
        Some(Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
        None => String::new(),
    };
    let cleaned: String = text.chars().map(|c| if c == '\n' || c == '\r' { ' ' } else { c }).collect();
    if cleaned.chars().count() > limit {
        format!("{}…", cleaned.chars().take(limit).collect::<String>())
    } else {
        cleaned
    }
}

fn number(args: &Value, key: &str) -> Option<f64> {
    args.get(key).and_then(|v| v.as_f64())
}

/// One-line human-readable description shown on approval cards and audit logs.
pub fn summarize(tool: &str, args: &Value) -> String {
    match tool {
        "click" => {
            let button = args.get("button").and_then(|v| v.as_str()).unwrap_or("left");
            let count = args.get("count").and_then(|v| v.as_u64()).unwrap_or(1);
            let verb = match (button, count) {
                ("right", _) => "Right-click",
                (_, 2) => "Double-click",
                ("middle", _) => "Middle-click",
                _ => "Click",
            };
            format!(
                "{verb} at ({}, {})",
                number(args, "x").unwrap_or(0.0).round(),
                number(args, "y").unwrap_or(0.0).round()
            )
        }
        "move_mouse" => format!(
            "Move cursor to ({}, {})",
            number(args, "x").unwrap_or(0.0).round(),
            number(args, "y").unwrap_or(0.0).round()
        ),
        "drag" => format!(
            "Drag from ({}, {}) to ({}, {})",
            number(args, "from_x").unwrap_or(0.0).round(),
            number(args, "from_y").unwrap_or(0.0).round(),
            number(args, "to_x").unwrap_or(0.0).round(),
            number(args, "to_y").unwrap_or(0.0).round()
        ),
        "type_text" => format!("Type \"{}\"", short(args.get("text"), 90)),
        "press_key" => format!("Press {}", short(args.get("keys"), 60)),
        "scroll" => {
            let direction = args.get("direction").and_then(|v| v.as_str()).unwrap_or("down");
            let amount = args.get("amount").and_then(|v| v.as_u64()).unwrap_or(3);
            format!("Scroll {direction} ({amount})")
        }
        "wait" => {
            let ms = args.get("ms").and_then(|v| v.as_u64()).unwrap_or(1000);
            format!("Wait {:.1}s", ms as f64 / 1000.0)
        }
        "screenshot" => "Look at the screen".into(),
        "list_windows" => "List open windows".into(),
        "active_window" => "Check the active window".into(),
        "launch_app" => format!("Open {}", short(args.get("app"), 40)),
        "open_url" => format!("Open {}", short(args.get("url"), 100)),
        "finish" => "Finish the task".into(),
        other if other.starts_with("mcp__") => {
            let compact = short(Some(args), 110);
            if compact.is_empty() || compact == "{}" {
                format!("Run MCP tool {}", other.rsplit("__").next().unwrap_or(other))
            } else {
                format!(
                    "Run MCP tool {} with {}",
                    other.rsplit("__").next().unwrap_or(other),
                    compact
                )
            }
        }
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn read_only_and_consequential_tools_are_classified() {
        assert_eq!(classify("screenshot", &json!({}), false), Risk::ReadOnly);
        assert_eq!(classify("scroll", &json!({}), false), Risk::ReadOnly);
        assert_eq!(classify("click", &json!({}), false), Risk::Consequential);
        assert_eq!(classify("type_text", &json!({}), false), Risk::Consequential);
        assert!(matches!(classify("nope", &json!({}), false), Risk::Blocked(_)));
    }

    #[test]
    fn mcp_tools_follow_their_read_only_annotation() {
        assert_eq!(classify("mcp__files__read", &json!({}), true), Risk::ReadOnly);
        assert_eq!(
            classify("mcp__files__write", &json!({}), false),
            Risk::Consequential
        );
    }

    #[test]
    fn dangerous_shortcuts_are_blocked_case_insensitively() {
        assert!(matches!(
            classify("press_key", &json!({ "keys": "Win+R" }), false),
            Risk::Blocked(_)
        ));
        assert!(matches!(
            classify("press_key", &json!({ "keys": "ALT + F4" }), false),
            Risk::Blocked(_)
        ));
        assert!(matches!(
            classify("press_key", &json!({ "keys": "ctrl+alt+delete" }), false),
            Risk::Blocked(_)
        ));
        assert_eq!(
            classify("press_key", &json!({ "keys": "ctrl+s" }), false),
            Risk::Consequential
        );
    }

    #[test]
    fn non_http_urls_are_blocked() {
        assert!(matches!(
            classify("open_url", &json!({ "url": "file:///C:/Windows" }), false),
            Risk::Blocked(_)
        ));
        assert_eq!(
            classify("open_url", &json!({ "url": "https://example.com" }), false),
            Risk::Consequential
        );
    }

    #[test]
    fn summaries_describe_actions_for_approval_cards() {
        assert_eq!(
            summarize("click", &json!({ "x": 10.4, "y": 20.6 })),
            "Click at (10, 21)"
        );
        assert_eq!(
            summarize("click", &json!({ "x": 1, "y": 2, "button": "right" })),
            "Right-click at (1, 2)"
        );
        assert_eq!(summarize("type_text", &json!({ "text": "hello" })), "Type \"hello\"");
        assert_eq!(summarize("wait", &json!({ "ms": 1500 })), "Wait 1.5s");
    }
}
