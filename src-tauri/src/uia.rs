//! Windows UI Automation (UIA) integration — a DOM-first way for the agent to
//! see and use controls, modelled on computer-use agents that prefer semantic
//! accessibility trees over blind coordinate clicking.
//!
//! `read_ui` produces a compact, DOM-like list of the foreground window's
//! controls with short ids, positions, state and supported actions.
//! `click_control` activates a control directly through its UIA pattern
//! (invoke / toggle / expand / select), falling back to a real click at the
//! control's centre when no pattern is available. `wait_for_ui` /
//! `wait_gone_ui` poll the accessibility tree locally so the model does not
//! spend turns asking "is it done yet?".
//!
//! The COM layer is Windows-only; every other target gets a clear error.

/// Hard limits so a pathological window can never balloon the prompt.
pub const MAX_NODES: usize = 140;
pub const MAX_DEPTH: usize = 16;
const NAME_LIMIT: usize = 64;

#[derive(Clone, Debug, PartialEq)]
pub struct UiaNode {
    pub id: String,
    pub control_type: String,
    pub name: String,
    /// Physical screen coordinates and size.
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub enabled: bool,
    pub offscreen: bool,
    /// Which UIA patterns the control supports, e.g. ["invoke", "toggle"].
    pub actions: Vec<&'static str>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct UiaTree {
    pub window: String,
    pub process: String,
    pub nodes: Vec<UiaNode>,
}

/// Maps a UIA control-type id to a stable, human-friendly name.
pub fn control_type_name(control_type: i32) -> &'static str {
    match control_type {
        50000 => "button",
        50001 => "calendar",
        50002 => "checkbox",
        50003 => "combobox",
        50004 => "datagrid",
        50005 => "dataitem",
        50006 => "document",
        50007 => "edit",
        50008 => "group",
        50009 => "header",
        50010 => "headeritem",
        50011 => "hyperlink",
        50012 => "image",
        50013 => "list",
        50014 => "listitem",
        50015 => "menu",
        50016 => "menubar",
        50017 => "menuitem",
        50018 => "pane",
        50019 => "progressbar",
        50020 => "radiobutton",
        50021 => "scrollbar",
        50022 => "separator",
        50023 => "slider",
        50024 => "spinner",
        50025 => "splitbutton",
        50026 => "statusbar",
        50027 => "tab",
        50028 => "tabitem",
        50029 => "table",
        50030 => "text",
        50031 => "thumb",
        50032 => "titlebar",
        50033 => "toolbar",
        50034 => "tooltip",
        50035 => "tree",
        50036 => "treeitem",
        50037 => "window",
        _ => "custom",
    }
}

/// Renders the tree compactly for the model, one line per control.
pub fn render_tree(tree: &UiaTree) -> String {
    let mut lines = Vec::with_capacity(tree.nodes.len() + 1);
    lines.push(if tree.process.is_empty() {
        format!("Window: \"{}\"", tree.window)
    } else {
        format!("Window: \"{}\" ({})", tree.window, tree.process)
    });
    for node in &tree.nodes {
        let mut line = format!(
            "{} {} \"{}\" @ ({},{}, {}x{})",
            node.id, node.control_type, node.name, node.x, node.y, node.width, node.height
        );
        if !node.enabled {
            line.push_str(" disabled");
        }
        if node.offscreen {
            line.push_str(" offscreen");
        }
        if !node.actions.is_empty() {
            line.push_str(&format!(" [{}]", node.actions.join(",")));
        }
        lines.push(line);
    }
    lines.join("\n")
}

/// Case-insensitive alternation match, e.g. "Save|Retry" matches "Save As".
/// Empty alternatives never match. Pure and unit-tested.
pub fn text_matches(pattern: &str, text: &str) -> bool {
    pattern
        .split('|')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .any(|part| {
            let needle = part.to_lowercase();
            needle.is_empty() || text.to_lowercase().contains(&needle)
        })
}

pub fn find_by_id<'a>(tree: &'a UiaTree, id: &str) -> Option<&'a UiaNode> {
    tree.nodes.iter().find(|node| node.id == id)
}

/// Before acting on a control re-read during `click_control`, the fresh node
/// must still look like the node the model picked: same name and control
/// type. Coordinates are allowed to move (windows move); identity is not.
pub fn validate_click_target(stored: &UiaNode, fresh: &UiaNode) -> Result<(), String> {
    if stored.control_type != fresh.control_type || stored.name != fresh.name {
        return Err(
            "The control with that id changed on screen. Call read_ui again to get the current list."
                .into(),
        );
    }
    Ok(())
}

/// Truncates a control name on a char boundary so the tree stays compact.
pub fn trim_name(name: &str) -> String {
    let clean: String = name.chars().filter(|c| !c.is_control()).collect();
    if clean.chars().count() > NAME_LIMIT {
        format!("{}…", clean.chars().take(NAME_LIMIT).collect::<String>())
    } else {
        clean
    }
}

/// Builds the tool result for `read_ui` from a tree.
pub fn read_ui_result(tree: &UiaTree) -> String {
    if tree.nodes.is_empty() {
        return format!(
            "Window \"{}\" exposes no accessible controls. Take a screenshot and interact with coordinates instead.",
            tree.window
        );
    }
    format!(
        "UI Automation tree of the foreground window ({} controls, physical pixel coordinates):\n{}\n\
         Use click_control with one of these ids to activate a control directly — no coordinates needed. \
         Prefer this over clicking when a matching control exists.",
        tree.nodes.len(),
        render_tree(tree)
    )
}

// ---------------------------------------------------------------------------
// Platform surface
// ---------------------------------------------------------------------------

#[cfg(windows)]
pub use win::{click_control, read_foreground, wait_for_text};

#[cfg(not(windows))]
pub use stub::{click_control, read_foreground, wait_for_text};

#[cfg(not(windows))]
mod stub {
    use super::*;
    pub fn read_foreground() -> Result<UiaTree, String> {
        Err("UI Automation is only available on Windows.".into())
    }
    pub fn click_control(_id: &str) -> Result<String, String> {
        Err("UI Automation is only available on Windows.".into())
    }
    pub fn wait_for_text(
        _pattern: &str,
        _gone: bool,
        _timeout_ms: u64,
        _should_stop: &dyn Fn() -> bool,
    ) -> Result<String, String> {
        Err("UI Automation is only available on Windows.".into())
    }
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::sync::{Mutex, OnceLock};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationCacheRequest, IUIAutomationElement,
        IUIAutomationExpandCollapsePattern, IUIAutomationInvokePattern, IUIAutomationSelectionItemPattern,
        IUIAutomationTogglePattern,
    };

    /// The tree the model last saw, kept so `click_control` can detect that
    /// the user interface changed between reading and acting.
    fn last_tree() -> &'static Mutex<Option<UiaTree>> {
        static CELL: OnceLock<Mutex<Option<UiaTree>>> = OnceLock::new();
        CELL.get_or_init(|| Mutex::new(None))
    }

    /// Balanced COM apartment for the duration of one call. UIA clients must
    /// initialize COM on every thread that touches the API.
    struct Apartment;

    impl Apartment {
        fn new() -> Result<Self, String> {
            let result = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            if result.is_err() {
                return Err("Could not initialize UI Automation on this thread.".into());
            }
            Ok(Self)
        }
    }

    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }

    struct Session {
        automation: IUIAutomation,
        cache: IUIAutomationCacheRequest,
    }

    fn session() -> Result<Session, String> {
        let automation: IUIAutomation =
            unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
                .map_err(|_| "UI Automation is unavailable on this system.".to_string())?;
        let cache = unsafe { automation.CreateCacheRequest() }
            .map_err(|e| format!("UIA cache setup failed: {e}"))?;
        for property in PROPERTY_IDS {
            unsafe { cache.AddProperty(property) }.map_err(|e| format!("UIA cache setup failed: {e}"))?;
        }
        for pattern in PATTERN_IDS {
            unsafe { cache.AddPattern(pattern) }.map_err(|e| format!("UIA cache setup failed: {e}"))?;
        }
        Ok(Session { automation, cache })
    }

    const PROPERTY_IDS: [windows::Win32::UI::Accessibility::UIA_PROPERTY_ID; 9] = [
        windows::Win32::UI::Accessibility::UIA_NamePropertyId,
        windows::Win32::UI::Accessibility::UIA_ControlTypePropertyId,
        windows::Win32::UI::Accessibility::UIA_BoundingRectanglePropertyId,
        windows::Win32::UI::Accessibility::UIA_IsEnabledPropertyId,
        windows::Win32::UI::Accessibility::UIA_IsOffscreenPropertyId,
        windows::Win32::UI::Accessibility::UIA_IsInvokePatternAvailablePropertyId,
        windows::Win32::UI::Accessibility::UIA_IsTogglePatternAvailablePropertyId,
        windows::Win32::UI::Accessibility::UIA_IsExpandCollapsePatternAvailablePropertyId,
        windows::Win32::UI::Accessibility::UIA_IsSelectionItemPatternAvailablePropertyId,
    ];

    const PATTERN_IDS: [windows::Win32::UI::Accessibility::UIA_PATTERN_ID; 4] = [
        windows::Win32::UI::Accessibility::UIA_InvokePatternId,
        windows::Win32::UI::Accessibility::UIA_TogglePatternId,
        windows::Win32::UI::Accessibility::UIA_ExpandCollapsePatternId,
        windows::Win32::UI::Accessibility::UIA_SelectionItemPatternId,
    ];

    /// Collects the cached description of one element.
    fn describe(element: &IUIAutomationElement) -> Result<UiaNode, String> {
        let name = unsafe { element.CachedName() }
            .map(|value| trim_name(&value.to_string()))
            .unwrap_or_default();
        let control_type = unsafe { element.CachedControlType() }
            .map(|value| value.0)
            .unwrap_or(0);
        let rect = unsafe { element.CachedBoundingRectangle() }.unwrap_or_default();
        let enabled = unsafe { element.CachedIsEnabled() }.map(|v| v.as_bool()).unwrap_or(true);
        let offscreen = unsafe { element.CachedIsOffscreen() }.map(|v| v.as_bool()).unwrap_or(false);
        let mut actions: Vec<&'static str> = Vec::new();
        if unsafe { element.GetCachedPatternAs::<IUIAutomationInvokePattern>(
            windows::Win32::UI::Accessibility::UIA_InvokePatternId
        ) }.is_ok() {
            actions.push("invoke");
        }
        if unsafe { element.GetCachedPatternAs::<IUIAutomationTogglePattern>(
            windows::Win32::UI::Accessibility::UIA_TogglePatternId
        ) }.is_ok() {
            actions.push("toggle");
        }
        if unsafe { element.GetCachedPatternAs::<IUIAutomationExpandCollapsePattern>(
            windows::Win32::UI::Accessibility::UIA_ExpandCollapsePatternId
        ) }.is_ok() {
            actions.push("expand");
        }
        if unsafe { element.GetCachedPatternAs::<IUIAutomationSelectionItemPattern>(
            windows::Win32::UI::Accessibility::UIA_SelectionItemPatternId
        ) }.is_ok() {
            actions.push("select");
        }
        Ok(UiaNode {
            id: String::new(),
            control_type: control_type_name(control_type).to_string(),
            name,
            x: rect.left,
            y: rect.top,
            width: rect.right - rect.left,
            height: rect.bottom - rect.top,
            enabled,
            offscreen,
            actions,
        })
    }

    fn root_element(session: &Session) -> Result<IUIAutomationElement, String> {
        let hwnd = crate::computer::foreground_hwnd();
        if hwnd == 0 {
            return Err("No foreground window is available for UI Automation.".into());
        }
        unsafe { session.automation.ElementFromHandleBuildCache(HWND(hwnd as _), &session.cache) }
            .map_err(|e| format!("UI Automation could not read the foreground window: {e}"))
    }

    /// Builds the compact tree of the foreground window. Nodes without a name
    /// and without an action are skipped for compactness, but their children
    /// are still visited.
    pub fn read_foreground() -> Result<UiaTree, String> {
        let _apartment = Apartment::new()?;
        let session = session()?;
        let root = root_element(&session)?;
        let walker = unsafe { session.automation.ControlViewWalker() }
            .map_err(|e| format!("UIA tree walker unavailable: {e}"))?;
        let info = crate::computer::active_window().ok();
        let mut tree = UiaTree {
            window: info.as_ref().map(|w| w.title.clone()).unwrap_or_default(),
            process: info.as_ref().map(|w| w.process.clone()).unwrap_or_default(),
            nodes: Vec::new(),
        };
        let mut counter = 0usize;
        let mut stack: Vec<(IUIAutomationElement, usize)> = vec![(root, 0)];
        while let Some((element, depth)) = stack.pop() {
            if counter >= MAX_NODES || depth > MAX_DEPTH {
                continue;
            }
            let node = describe(&element)?;
            if !node.name.is_empty() || !node.actions.is_empty() {
                counter += 1;
                let mut with_id = node;
                with_id.id = format!("e{counter}");
                tree.nodes.push(with_id);
            }
            let mut children = Vec::new();
            let mut child =
                unsafe { walker.GetFirstChildElementBuildCache(&element, &session.cache) }.ok();
            while let Some(element_child) = child {
                children.push(element_child.clone());
                child =
                    unsafe { walker.GetNextSiblingElementBuildCache(&element_child, &session.cache) }
                        .ok()
                        ;
            }
            for element_child in children.into_iter().rev() {
                stack.push((element_child, depth + 1));
            }
        }
        if let Ok(mut guard) = last_tree().lock() {
            *guard = Some(tree.clone());
        }
        Ok(tree)
    }

    /// Activates a control by id: UIA pattern first, physical click as
    /// fallback. Re-reads the tree and verifies the control still matches the
    /// one the model saw, so a changed interface is refused rather than
    /// clicked blind.
    pub fn click_control(id: &str) -> Result<String, String> {
        let id = id.trim();
        if id.is_empty() {
            return Err("Missing control id. Call read_ui first and pass one of its ids.".into());
        }
        let _apartment = Apartment::new()?;
        let session = session()?;
        let stored = last_tree()
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
            .ok_or_else(|| "No UI tree has been read yet. Call read_ui first.".to_string())?;
        let stored_node = find_by_id(&stored, id)
            .ok_or_else(|| format!("Unknown control id \"{id}\". Call read_ui and use one of its ids."))?;

        let root = root_element(&session)?;
        let walker = unsafe { session.automation.ControlViewWalker() }
            .map_err(|e| format!("UIA tree walker unavailable: {e}"))?;
        let mut counter = 0usize;
        let mut stack: Vec<(IUIAutomationElement, usize)> = vec![(root, 0)];
        while let Some((element, depth)) = stack.pop() {
            if counter > MAX_NODES || depth > MAX_DEPTH {
                continue;
            }
            let node = describe(&element)?;
            if !node.name.is_empty() || !node.actions.is_empty() {
                counter += 1;
                if format!("e{counter}") == id {
                    // Verify the control still matches what the model saw.
                    validate_click_target(stored_node, &node)?;
                    return activate(&element, &node);
                }
            }
            let mut children = Vec::new();
            let mut child =
                unsafe { walker.GetFirstChildElementBuildCache(&element, &session.cache) }.ok();
            while let Some(element_child) = child {
                children.push(element_child.clone());
                child =
                    unsafe { walker.GetNextSiblingElementBuildCache(&element_child, &session.cache) }
                        .ok()
                        ;
            }
            for element_child in children.into_iter().rev() {
                stack.push((element_child, depth + 1));
            }
        }
        Err("The control is no longer visible. Call read_ui again to get the current list.".into())
    }

    /// Tries each supported pattern in turn, then falls back to focusing and
    /// physically clicking the control's centre.
    fn activate(element: &IUIAutomationElement, node: &UiaNode) -> Result<String, String> {
        let described = if node.name.is_empty() {
            node.control_type.clone()
        } else {
            format!("\"{}\"", node.name)
        };
        if node.actions.contains(&"invoke") {
            if let Ok(pattern) = unsafe {
                element.GetCachedPatternAs::<IUIAutomationInvokePattern>(
                    windows::Win32::UI::Accessibility::UIA_InvokePatternId,
                )
            } {
                if unsafe { pattern.Invoke() }.is_ok() {
                    return Ok(format!("Invoked control {described} through UI Automation."));
                }
            }
        }
        if node.actions.contains(&"toggle") {
            if let Ok(pattern) = unsafe {
                element.GetCachedPatternAs::<IUIAutomationTogglePattern>(
                    windows::Win32::UI::Accessibility::UIA_TogglePatternId,
                )
            } {
                if unsafe { pattern.Toggle() }.is_ok() {
                    return Ok(format!("Toggled control {described} through UI Automation."));
                }
            }
        }
        if node.actions.contains(&"expand") {
            if let Ok(pattern) = unsafe {
                element.GetCachedPatternAs::<IUIAutomationExpandCollapsePattern>(
                    windows::Win32::UI::Accessibility::UIA_ExpandCollapsePatternId,
                )
            } {
                if unsafe { pattern.Expand() }.is_ok() {
                    return Ok(format!("Expanded control {described} through UI Automation."));
                }
            }
        }
        if node.actions.contains(&"select") {
            if let Ok(pattern) = unsafe {
                element.GetCachedPatternAs::<IUIAutomationSelectionItemPattern>(
                    windows::Win32::UI::Accessibility::UIA_SelectionItemPatternId,
                )
            } {
                if unsafe { pattern.Select() }.is_ok() {
                    return Ok(format!("Selected control {described} through UI Automation."));
                }
            }
        }
        // No supported pattern: focus the control and click its centre.
        let _ = unsafe { element.SetFocus() };
        let centre_x = node.x + node.width / 2;
        let centre_y = node.y + node.height / 2;
        crate::computer::click(centre_x, centre_y, "left", false)
            .map_err(|e| format!("Could not click control {described}: {e}"))?;
        Ok(format!("Clicked control {described} at its centre ({centre_x}, {centre_y})."))
    }

    /// Polls the accessibility tree until text matching `pattern` appears
    /// (`gone == false`) or disappears (`gone == true`). Local-only; no model
    /// turns are spent waiting.
    pub fn wait_for_text(
        pattern: &str,
        gone: bool,
        timeout_ms: u64,
        should_stop: &dyn Fn() -> bool,
    ) -> Result<String, String> {
        let timeout_ms = timeout_ms.clamp(200, 30_000);
        let pattern = pattern.trim();
        if pattern.is_empty() {
            return Err("Provide the text to wait for, e.g. \"Save|Retry\".".into());
        }
        let _apartment = Apartment::new()?;
        let session = session()?;
        let started = std::time::Instant::now();
        loop {
            let tree = read_foreground_with(&session)?;
            let matches: Vec<String> = tree
                .nodes
                .iter()
                .filter(|node| text_matches(pattern, &node.name))
                .map(|node| {
                    if node.name.is_empty() {
                        node.id.clone()
                    } else {
                        format!("{} \"{}\"", node.id, node.name)
                    }
                })
                .collect();
            if gone {
                if matches.is_empty() {
                    return Ok(format!(
                        "\"{pattern}\" is no longer visible (waited {:.1}s).",
                        started.elapsed().as_secs_f32()
                    ));
                }
            } else if !matches.is_empty() {
                return Ok(format!(
                    "\"{pattern}\" is visible: {} (waited {:.1}s).",
                    matches.join(", "),
                    started.elapsed().as_secs_f32()
                ));
            }
            if should_stop() {
                return Err("Task stopped while waiting.".into());
            }
            if started.elapsed().as_millis() as u64 >= timeout_ms {
                let shown = if matches.is_empty() {
                    "nothing matching was visible".to_string()
                } else {
                    matches.join(", ")
                };
                return Err(format!(
                    "Timed out after {:.1}s waiting for \"{pattern}\" to {}: {}.",
                    started.elapsed().as_secs_f32(),
                    if gone { "disappear" } else { "appear" },
                    shown
                ));
            }
            std::thread::sleep(std::time::Duration::from_millis(350));
        }
    }

    /// Tree read reusing an existing COM session (used by the polling wait).
    fn read_foreground_with(session: &Session) -> Result<UiaTree, String> {
        let root = root_element(session)?;
        let walker = unsafe { session.automation.ControlViewWalker() }
            .map_err(|e| format!("UIA tree walker unavailable: {e}"))?;
        let info = crate::computer::active_window().ok();
        let mut tree = UiaTree {
            window: info.as_ref().map(|w| w.title.clone()).unwrap_or_default(),
            process: info.as_ref().map(|w| w.process.clone()).unwrap_or_default(),
            nodes: Vec::new(),
        };
        let mut counter = 0usize;
        let mut stack: Vec<(IUIAutomationElement, usize)> = vec![(root, 0)];
        while let Some((element, depth)) = stack.pop() {
            if counter >= MAX_NODES || depth > MAX_DEPTH {
                continue;
            }
            let node = describe(&element)?;
            if !node.name.is_empty() || !node.actions.is_empty() {
                counter += 1;
                let mut with_id = node;
                with_id.id = format!("e{counter}");
                tree.nodes.push(with_id);
            }
            let mut children = Vec::new();
            let mut child =
                unsafe { walker.GetFirstChildElementBuildCache(&element, &session.cache) }.ok();
            while let Some(element_child) = child {
                children.push(element_child.clone());
                child =
                    unsafe { walker.GetNextSiblingElementBuildCache(&element_child, &session.cache) }
                        .ok()
                        ;
            }
            for element_child in children.into_iter().rev() {
                stack.push((element_child, depth + 1));
            }
        }
        Ok(tree)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, control_type: &str, name: &str) -> UiaNode {
        UiaNode {
            id: id.into(),
            control_type: control_type.into(),
            name: name.into(),
            x: 10,
            y: 20,
            width: 100,
            height: 30,
            enabled: true,
            offscreen: false,
            actions: vec!["invoke"],
        }
    }

    #[test]
    fn control_types_map_to_friendly_names() {
        assert_eq!(control_type_name(50000), "button");
        assert_eq!(control_type_name(50007), "edit");
        assert_eq!(control_type_name(50030), "text");
        assert_eq!(control_type_name(12345), "custom");
    }

    #[test]
    fn names_are_truncated_on_char_boundaries() {
        let long = "a".repeat(80);
        let trimmed = trim_name(&long);
        assert_eq!(trimmed.chars().count(), NAME_LIMIT + 1);
        assert!(trimmed.ends_with('…'));
        assert_eq!(trim_name("Save"), "Save");
        assert!(trim_name("bad\u{7}name").chars().all(|c| !c.is_control()));
    }

    #[test]
    fn text_matching_supports_alternation_and_case() {
        assert!(text_matches("Save|Retry", "Save As"));
        assert!(text_matches("save", "Click SAVE now"));
        assert!(!text_matches("Save|Retry", "Cancel"));
        assert!(!text_matches("", "anything"));
        assert!(!text_matches(" | ", "anything"));
    }

    #[test]
    fn rendering_lists_window_and_controls() {
        let tree = UiaTree {
            window: "Untitled - Notepad".into(),
            process: "notepad.exe".into(),
            nodes: vec![
                node("e1", "edit", "Text Editor"),
                UiaNode { offscreen: true, ..node("e2", "button", "Save") },
            ],
        };
        let text = render_tree(&tree);
        assert!(text.contains("Window: \"Untitled - Notepad\" (notepad.exe)"));
        assert!(text.contains("e1 edit \"Text Editor\" @ (10,20, 100x30) [invoke]"));
        assert!(text.contains("offscreen"));
    }

    #[test]
    fn click_targets_are_validated_against_identity() {
        let stored = node("e3", "button", "Save");
        let moved = UiaNode { x: 500, y: 500, ..node("e3", "button", "Save") };
        assert!(validate_click_target(&stored, &moved).is_ok());
        let renamed = UiaNode { name: "Save As".into(), ..node("e3", "button", "Save") };
        assert!(validate_click_target(&stored, &renamed).is_err());
        let retyped = UiaNode { control_type: "text".into(), ..node("e3", "button", "Save") };
        assert!(validate_click_target(&stored, &retyped).is_err());
    }

    #[test]
    fn find_by_id_locates_nodes() {
        let tree = UiaTree {
            window: "w".into(),
            process: String::new(),
            nodes: vec![node("e1", "button", "OK")],
        };
        assert!(find_by_id(&tree, "e1").is_some());
        assert!(find_by_id(&tree, "e9").is_none());
    }

    #[test]
    fn read_ui_result_advises_direct_activation() {
        let tree = UiaTree {
            window: "Calculator".into(),
            process: String::new(),
            nodes: vec![node("e1", "button", "9")],
        };
        let text = read_ui_result(&tree);
        assert!(text.contains("click_control"));
        let empty = UiaTree { window: "Blank".into(), process: String::new(), nodes: vec![] };
        assert!(read_ui_result(&empty).contains("no accessible controls"));
    }
}
