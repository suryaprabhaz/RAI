//! Windows desktop automation primitives used by the agent runtime.
//!
//! Everything here talks to Win32 directly through small `extern "system"`
//! bindings (the same approach the hotkey module uses), so no extra Windows
//! crates are pulled in. All functions are blocking and cheap; callers in the
//! async agent loop run them inside `spawn_blocking`.

use serde::Serialize;

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WindowInfo {
    pub title: String,
    pub process: String,
    pub pid: u32,
}

#[derive(Clone, Debug)]
pub struct Capture {
    pub png: Vec<u8>,
    /// RGBA pixels at the same dimensions as `png`, for local visual checks.
    pub rgba: Vec<u8>,
    pub image_width: u32,
    pub image_height: u32,
    pub screen_width: u32,
    pub screen_height: u32,
}

#[cfg(windows)]
mod win {
    use super::{Capture, WindowInfo};
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::sync::Mutex;
    use std::time::Duration;

    type Hwnd = *mut c_void;
    type Hdc = *mut c_void;
    type Hgdiobj = *mut c_void;
    type Handle = *mut c_void;
    type Bool = i32;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    struct CursorInfo {
        cb_size: u32,
        flags: u32,
        h_cursor: *mut c_void,
        pt_screen_pos: Point,
    }

    #[repr(C)]
    struct BitmapInfoHeader {
        bi_size: u32,
        bi_width: i32,
        bi_height: i32,
        bi_planes: u16,
        bi_bit_count: u16,
        bi_compression: u32,
        bi_size_image: u32,
        bi_x_pels_per_meter: i32,
        bi_y_pels_per_meter: i32,
        bi_clr_used: u32,
        bi_clr_important: u32,
    }

    #[repr(C)]
    struct BitmapInfo {
        bmi_header: BitmapInfoHeader,
        bmi_colors: [u32; 1],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct MouseInput {
        dx: i32,
        dy: i32,
        mouse_data: u32,
        dw_flags: u32,
        time: u32,
        dw_extra_info: usize,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct KeybdInput {
        w_vk: u16,
        w_scan: u16,
        dw_flags: u32,
        time: u32,
        dw_extra_info: usize,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct HardwareInput {
        u_msg: u32,
        w_param_l: u16,
        w_param_h: u16,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    union InputUnion {
        mi: MouseInput,
        ki: KeybdInput,
        hi: HardwareInput,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Input {
        r#type: u32,
        u: InputUnion,
    }

    #[repr(C)]
    struct DwmBlurBehind {
        dw_flags: u32,
        f_enable: Bool,
        h_rgn_blur: *mut c_void,
        f_transition_on_maximized: Bool,
    }

    #[link(name = "user32")]
    extern "system" {
        fn SetCursorPos(x: i32, y: i32) -> Bool;
        fn SendInput(count: u32, inputs: *const Input, size: i32) -> u32;
        fn GetForegroundWindow() -> Hwnd;
        fn GetWindowTextW(hwnd: Hwnd, buffer: *mut u16, max: i32) -> i32;
        fn GetWindowTextLengthW(hwnd: Hwnd) -> i32;
        fn GetWindowThreadProcessId(hwnd: Hwnd, pid: *mut u32) -> u32;
        fn GetSystemMetrics(index: i32) -> i32;
        fn EnumWindows(callback: extern "system" fn(Hwnd, isize) -> Bool, lparam: isize) -> Bool;
        fn IsWindowVisible(hwnd: Hwnd) -> Bool;
        fn GetWindowRect(hwnd: Hwnd, rect: *mut Rect) -> Bool;
        fn GetDC(hwnd: Hwnd) -> Hdc;
        fn ReleaseDC(hwnd: Hwnd, hdc: Hdc) -> i32;
        fn SetProcessDpiAwarenessContext(value: isize) -> Bool;
        fn VkKeyScanW(character: u16) -> i16;
        fn GetCursorInfo(info: *mut CursorInfo) -> Bool;
        fn ShowWindow(hwnd: Hwnd, command: i32) -> Bool;
        fn DrawIconEx(
            hdc: Hdc,
            x: i32,
            y: i32,
            icon: *mut c_void,
            width: i32,
            height: i32,
            step: u32,
            flicker_free: *mut c_void,
            flags: u32,
        ) -> Bool;
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn CreateCompatibleDC(hdc: Hdc) -> Hdc;
        fn CreateCompatibleBitmap(hdc: Hdc, width: i32, height: i32) -> *mut c_void;
        fn SelectObject(hdc: Hdc, object: Hgdiobj) -> Hgdiobj;
        fn BitBlt(
            dst: Hdc,
            x: i32,
            y: i32,
            width: i32,
            height: i32,
            src: Hdc,
            src_x: i32,
            src_y: i32,
            rop: u32,
        ) -> Bool;
        fn GetDIBits(
            hdc: Hdc,
            bitmap: *mut c_void,
            start: u32,
            lines: u32,
            bits: *mut u8,
            info: *mut BitmapInfo,
            usage: u32,
        ) -> i32;
        fn DeleteObject(object: Hgdiobj) -> Bool;
        fn DeleteDC(hdc: Hdc) -> Bool;
    }

    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmEnableBlurBehindWindow(hwnd: Hwnd, blur: *const DwmBlurBehind) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: Bool, pid: u32) -> Handle;
        fn QueryFullProcessImageNameW(
            process: Handle,
            flags: u32,
            buffer: *mut u16,
            size: *mut u32,
        ) -> Bool;
        fn CloseHandle(handle: Handle) -> Bool;
    }

    const INPUT_MOUSE: u32 = 0;
    const INPUT_KEYBOARD: u32 = 1;

    const KEYEVENTF_KEYUP: u32 = 0x0002;
    const KEYEVENTF_EXTENDEDKEY: u32 = 0x0001;
    const KEYEVENTF_UNICODE: u32 = 0x0004;

    const MOUSEEVENTF_LEFTDOWN: u32 = 0x0002;
    const MOUSEEVENTF_LEFTUP: u32 = 0x0004;
    const MOUSEEVENTF_RIGHTDOWN: u32 = 0x0008;
    const MOUSEEVENTF_RIGHTUP: u32 = 0x0010;
    const MOUSEEVENTF_MIDDLEDOWN: u32 = 0x0020;
    const MOUSEEVENTF_MIDDLEUP: u32 = 0x0040;
    const MOUSEEVENTF_WHEEL: u32 = 0x0800;

    const VK_SHIFT: u16 = 0x10;
    const VK_CONTROL: u16 = 0x11;
    const VK_MENU: u16 = 0x12;
    const VK_LWIN: u16 = 0x5B;

    static INPUT_LOCK: Mutex<()> = Mutex::new(());

    fn key_input(vk: u16, extended: bool, up: bool) -> Input {
        let mut flags = 0u32;
        if extended {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        if up {
            flags |= KEYEVENTF_KEYUP;
        }
        Input {
            r#type: INPUT_KEYBOARD,
            u: InputUnion {
                ki: KeybdInput {
                    w_vk: vk,
                    w_scan: 0,
                    dw_flags: flags,
                    time: 0,
                    dw_extra_info: 0,
                },
            },
        }
    }

    fn unicode_input(unit: u16, up: bool) -> Input {
        Input {
            r#type: INPUT_KEYBOARD,
            u: InputUnion {
                ki: KeybdInput {
                    w_vk: 0,
                    w_scan: unit,
                    dw_flags: KEYEVENTF_UNICODE | if up { KEYEVENTF_KEYUP } else { 0 },
                    time: 0,
                    dw_extra_info: 0,
                },
            },
        }
    }

    fn mouse_input(dx: i32, dy: i32, data: u32, flags: u32) -> Input {
        Input {
            r#type: INPUT_MOUSE,
            u: InputUnion {
                mi: MouseInput {
                    dx,
                    dy,
                    mouse_data: data,
                    dw_flags: flags,
                    time: 0,
                    dw_extra_info: 0,
                },
            },
        }
    }

    fn send(inputs: &[Input]) -> Result<(), String> {
        if inputs.is_empty() {
            return Ok(());
        }
        let sent = unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<Input>() as i32) };
        if sent as usize != inputs.len() {
            return Err(
                "Windows rejected the simulated input. The desktop may be locked or a higher-integrity window may be focused."
                    .into(),
            );
        }
        Ok(())
    }

    fn move_cursor_raw(x: i32, y: i32) -> Result<(), String> {
        if unsafe { SetCursorPos(x, y) } == 0 {
            return Err(format!("Windows could not move the cursor to ({x}, {y})."));
        }
        Ok(())
    }

    /// Called once at startup so cursor coordinates, screenshots and window
    /// bounds all share the same physical-pixel coordinate space.
    pub fn init_process() {
        unsafe {
            // DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2 = -4
            let _ = SetProcessDpiAwarenessContext(-4isize);
        }
    }

    /// Explicitly strips any legacy DWM blur from the window so the floating
    /// overlay is drawn purely by the web view (no desktop backdrop blur).
    pub fn disable_window_blur(hwnd: isize) {
        let blur = DwmBlurBehind {
            dw_flags: 0x0000_0001, // DWM_BB_ENABLE
            f_enable: 0,
            h_rgn_blur: std::ptr::null_mut(),
            f_transition_on_maximized: 0,
        };
        unsafe {
            let _ = DwmEnableBlurBehindWindow(hwnd as Hwnd, &blur);
        }
    }

    pub fn primary_screen_size() -> Result<(u32, u32), String> {
        let width = unsafe { GetSystemMetrics(0) };
        let height = unsafe { GetSystemMetrics(1) };
        if width <= 0 || height <= 0 {
            return Err("Could not read the primary display size.".into());
        }
        Ok((width as u32, height as u32))
    }

    /// Raw handle of the window the user is currently in. 0 means "none".
    pub fn foreground_hwnd() -> isize {
        unsafe { GetForegroundWindow() as isize }
    }

    /// Minimizes the foreground window without moving the mouse or keyboard
    /// focus, so local commands like "minimize window" stay predictable.
    pub fn minimize_foreground() -> Result<(), String> {
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd as isize == 0 {
            return Err("No window is in the foreground to minimize.".into());
        }
        // SW_MINIMIZE = 6.
        let ok = unsafe { ShowWindow(hwnd, 6) };
        if ok == 0 {
            return Err("The foreground window could not be minimized.".into());
        }
        Ok(())
    }

    pub fn move_mouse(x: i32, y: i32) -> Result<(), String> {
        let _guard = INPUT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        move_cursor_raw(x, y)
    }

    pub fn click(x: i32, y: i32, button: &str, double: bool) -> Result<(), String> {
        let (down, up) = match button {
            "left" => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
            "right" => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
            "middle" => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
            other => return Err(format!("Unsupported mouse button: {other}")),
        };
        let _guard = INPUT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        move_cursor_raw(x, y)?;
        std::thread::sleep(Duration::from_millis(35));
        let clicks = if double { 2 } else { 1 };
        for index in 0..clicks {
            send(&[mouse_input(0, 0, 0, down), mouse_input(0, 0, 0, up)])?;
            if index + 1 < clicks {
                std::thread::sleep(Duration::from_millis(70));
            }
        }
        Ok(())
    }

    pub fn scroll(amount: i32, x: Option<i32>, y: Option<i32>) -> Result<(), String> {
        let _guard = INPUT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if let (Some(x), Some(y)) = (x, y) {
            move_cursor_raw(x, y)?;
            std::thread::sleep(Duration::from_millis(30));
        }
        let mut remaining = amount;
        while remaining != 0 {
            let step = if remaining > 0 { remaining.min(3) } else { remaining.max(-3) };
            let data = (step * 120) as i32 as u32;
            send(&[mouse_input(0, 0, data, MOUSEEVENTF_WHEEL)])?;
            remaining -= step;
            if remaining != 0 {
                std::thread::sleep(Duration::from_millis(30));
            }
        }
        Ok(())
    }

    pub fn drag(from_x: i32, from_y: i32, to_x: i32, to_y: i32, duration_ms: u64) -> Result<(), String> {
        let _guard = INPUT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        move_cursor_raw(from_x, from_y)?;
        std::thread::sleep(Duration::from_millis(60));
        send(&[mouse_input(0, 0, 0, MOUSEEVENTF_LEFTDOWN)])?;
        let duration = duration_ms.clamp(120, 3000);
        let steps = ((duration / 15).clamp(8, 60)) as i32;
        for step in 1..=steps {
            let t = step as f64 / steps as f64;
            // Ease-in-out for a natural drag that still triggers drag-and-drop.
            let eased = if t < 0.5 { 2.0 * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(2) / 2.0 };
            let x = from_x + ((to_x - from_x) as f64 * eased).round() as i32;
            let y = from_y + ((to_y - from_y) as f64 * eased).round() as i32;
            move_cursor_raw(x, y)?;
            std::thread::sleep(Duration::from_millis(15));
        }
        move_cursor_raw(to_x, to_y)?;
        std::thread::sleep(Duration::from_millis(40));
        send(&[mouse_input(0, 0, 0, MOUSEEVENTF_LEFTUP)])?;
        Ok(())
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct KeyCombo {
        modifiers: Vec<u16>,
        main_vk: u16,
        main_extended: bool,
    }

    fn named_key(name: &str) -> Option<(u16, bool)> {
        let key = match name {
            "enter" | "return" => (0x0D, false),
            "tab" => (0x09, false),
            "esc" | "escape" => (0x1B, false),
            "space" => (0x20, false),
            "backspace" | "back" => (0x08, false),
            "delete" | "del" => (0x2E, true),
            "insert" | "ins" => (0x2D, true),
            "home" => (0x24, true),
            "end" => (0x23, true),
            "pageup" | "pgup" => (0x21, true),
            "pagedown" | "pgdn" => (0x22, true),
            "up" | "arrowup" => (0x26, true),
            "down" | "arrowdown" => (0x28, true),
            "left" | "arrowleft" => (0x25, true),
            "right" | "arrowright" => (0x27, true),
            "printscreen" | "prtsc" => (0x2C, true),
            "capslock" => (0x14, false),
            "numlock" => (0x90, false),
            "scrolllock" => (0x91, false),
            "pause" => (0x13, false),
            "plus" => (0xBB, false),
            "minus" => (0xBD, false),
            "comma" => (0xBC, false),
            "period" => (0xBE, false),
            "slash" => (0xBF, false),
            "backslash" => (0xDC, false),
            "semicolon" => (0xBA, false),
            "quote" => (0xDE, false),
            "bracketleft" => (0xDB, false),
            "bracketright" => (0xDD, false),
            "backtick" => (0xC0, false),
            "help" => (0x2F, true),
            // Media keys so local volume intents never need a PowerShell child process.
            "volumemute" | "mute" => (0xAD, false),
            "volumeup" => (0xAF, false),
            "volumedown" => (0xAE, false),
            "mediaplay" | "playpause" => (0xB3, false),
            "medianext" => (0xB0, false),
            "mediaprev" | "mediaprevious" => (0xB1, false),
            _ => {
                let lower = name.to_ascii_lowercase();
                if let Some(number) = lower.strip_prefix('f') {
                    if let Ok(n) = number.parse::<u16>() {
                        if (1..=24).contains(&n) {
                            return Some((0x70 + n - 1, false));
                        }
                    }
                }
                if let Some(digit) = lower.strip_prefix("num") {
                    if let Ok(n) = digit.parse::<u16>() {
                        if n <= 9 {
                            return Some((0x60 + n, false));
                        }
                    }
                }
                return None;
            }
        };
        Some(key)
    }

    fn modifier_key(token: &str) -> Option<u16> {
        match token {
            "ctrl" | "control" => Some(VK_CONTROL),
            "alt" | "menu" | "option" => Some(VK_MENU),
            "shift" => Some(VK_SHIFT),
            "win" | "meta" | "cmd" | "super" | "windows" => Some(VK_LWIN),
            _ => None,
        }
    }

    /// Parses combos such as `ctrl+shift+s`, `alt+tab`, `win+r`, `enter`, `f5`.
    /// Pure enough to unit test: the only OS call resolves a single character
    /// key to its virtual-key code.
    fn parse_key_combo(combo: &str) -> Result<KeyCombo, String> {
        let trimmed = combo.trim();
        if trimmed.is_empty() {
            return Err("The key combination is empty.".into());
        }
        let tokens: Vec<&str> = trimmed
            .split('+')
            .map(str::trim)
            .filter(|token| !token.is_empty())
            .collect();
        if tokens.is_empty() {
            // A literal "+" key.
            return Ok(KeyCombo {
                modifiers: Vec::new(),
                main_vk: 0xBB,
                main_extended: false,
            });
        }
        let mut modifiers: Vec<u16> = Vec::new();
        let mut stacked_shift = false;
        let mut main: Option<(u16, bool)> = None;
        for token in &tokens {
            if let Some(modifier) = modifier_key(&token.to_ascii_lowercase()) {
                if !modifiers.contains(&modifier) {
                    modifiers.push(modifier);
                }
                continue;
            }
            if main.is_some() {
                return Err(format!(
                    "Use one main key per combination (got both an earlier key and \"{token}\")."
                ));
            }
            let lower = token.to_ascii_lowercase();
            if let Some((vk, extended)) = named_key(&lower) {
                main = Some((vk, extended));
                continue;
            }
            let chars: Vec<char> = token.chars().collect();
            if chars.len() == 1 {
                let character = if chars[0].is_ascii_alphabetic() {
                    chars[0].to_ascii_lowercase()
                } else {
                    chars[0]
                };
                let mut units = [0u16; 2];
                let encoded = character.encode_utf16(&mut units);
                if encoded.len() != 1 {
                    return Err(format!("Unsupported key \"{token}\". Use a key name like enter or a single character."));
                }
                let scan = unsafe { VkKeyScanW(units[0]) };
                if scan == -1 {
                    return Err(format!("Unsupported key \"{token}\"."));
                }
                let vk = (scan as u16) & 0xFF;
                let state = ((scan as u16) >> 8) & 0xFF;
                if state & 1 != 0 {
                    stacked_shift = true;
                }
                if state & 2 != 0 && !modifiers.contains(&VK_CONTROL) {
                    modifiers.push(VK_CONTROL);
                }
                if state & 4 != 0 && !modifiers.contains(&VK_MENU) {
                    modifiers.push(VK_MENU);
                }
                main = Some((vk, false));
                continue;
            }
            if let Some(rest) = lower.strip_prefix("vk") {
                if let Ok(vk) = rest.parse::<u16>() {
                    if (1..=0xFE).contains(&vk) {
                        main = Some((vk, false));
                        continue;
                    }
                }
            }
            return Err(format!("Unknown key \"{token}\". Use names like enter, esc, tab, ctrl, shift, alt, win, f1–f12, or single characters."));
        }
        let (main_vk, main_extended) = main.ok_or_else(|| {
            "The key combination needs a main key (for example ctrl+c or enter).".to_string()
        })?;
        if stacked_shift && !modifiers.contains(&VK_SHIFT) {
            modifiers.push(VK_SHIFT);
        }
        Ok(KeyCombo {
            modifiers,
            main_vk,
            main_extended,
        })
    }

    pub fn press_key(combo: &str) -> Result<(), String> {
        let parsed = parse_key_combo(combo)?;
        let _guard = INPUT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut events: Vec<Input> = Vec::new();
        for vk in &parsed.modifiers {
            events.push(key_input(*vk, false, false));
        }
        events.push(key_input(parsed.main_vk, parsed.main_extended, false));
        events.push(key_input(parsed.main_vk, parsed.main_extended, true));
        for vk in parsed.modifiers.iter().rev() {
            events.push(key_input(*vk, false, true));
        }
        send(&events)
    }

    pub fn type_text(text: &str) -> Result<(), String> {
        let _guard = INPUT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut batch: Vec<Input> = Vec::with_capacity(128);
        for character in text.chars() {
            match character {
                '\r' => continue,
                '\n' => {
                    batch.push(key_input(0x0D, false, false));
                    batch.push(key_input(0x0D, false, true));
                }
                '\t' => {
                    batch.push(key_input(0x09, false, false));
                    batch.push(key_input(0x09, false, true));
                }
                other => {
                    let mut units = [0u16; 2];
                    for unit in other.encode_utf16(&mut units) {
                        batch.push(unicode_input(*unit, false));
                        batch.push(unicode_input(*unit, true));
                    }
                }
            }
            if batch.len() >= 96 {
                send(&batch)?;
                batch.clear();
                std::thread::sleep(Duration::from_millis(6));
            }
        }
        if !batch.is_empty() {
            send(&batch)?;
        }
        Ok(())
    }

    fn process_name(pid: u32) -> String {
        if pid == 0 {
            return String::new();
        }
        const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return String::new();
            }
            let mut buffer = [0u16; 520];
            let mut size = buffer.len() as u32;
            let ok = QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut size) != 0;
            CloseHandle(handle);
            if !ok || size == 0 {
                return String::new();
            }
            let full = String::from_utf16_lossy(&buffer[..size as usize]);
            full.rsplit(['\\', '/']).next().unwrap_or(&full).to_string()
        }
    }

    fn window_title(hwnd: Hwnd) -> String {
        let length = unsafe { GetWindowTextLengthW(hwnd) };
        if length <= 0 {
            return String::new();
        }
        let mut buffer = vec![0u16; (length + 1) as usize];
        let written = unsafe { GetWindowTextW(hwnd, buffer.as_mut_ptr(), length + 1) };
        if written <= 0 {
            return String::new();
        }
        String::from_utf16_lossy(&buffer[..written as usize])
    }

    fn info_for(hwnd: Hwnd) -> Option<WindowInfo> {
        let title = window_title(hwnd).trim().to_string();
        if title.is_empty() {
            return None;
        }
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut pid);
        }
        Some(WindowInfo {
            title,
            process: process_name(pid),
            pid,
        })
    }

    pub fn active_window() -> Result<WindowInfo, String> {
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.is_null() {
            return Err("No foreground window is available.".into());
        }
        Ok(info_for(hwnd).unwrap_or(WindowInfo {
            title: String::new(),
            process: String::new(),
            pid: 0,
        }))
    }

    pub fn list_windows() -> Vec<WindowInfo> {
        extern "system" fn callback(hwnd: Hwnd, lparam: isize) -> Bool {
            let results = unsafe { &mut *(lparam as *mut Vec<WindowInfo>) };
            if results.len() >= 60 {
                return 0;
            }
            if unsafe { IsWindowVisible(hwnd) } == 0 {
                return 1;
            }
            let mut rect = Rect {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            if unsafe { GetWindowRect(hwnd, &mut rect) } == 0 {
                return 1;
            }
            // Skip tool windows and invisible slivers.
            if rect.right - rect.left < 80 || rect.bottom - rect.top < 60 {
                return 1;
            }
            if let Some(info) = info_for(hwnd) {
                results.push(info);
            }
            1
        }
        let mut results: Vec<WindowInfo> = Vec::new();
        unsafe {
            EnumWindows(callback, &mut results as *mut Vec<WindowInfo> as isize);
        }
        // De-duplicate identical titles (common with UWP host windows).
        let mut seen: Vec<String> = Vec::new();
        results.retain(|item| {
            let key = item.title.to_lowercase();
            if seen.contains(&key) {
                false
            } else {
                seen.push(key);
                true
            }
        });
        results.truncate(40);
        results
    }

    fn encode_png(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
        let mut output = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut output, width, height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.set_compression(png::Compression::Fast);
            let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
            writer.write_image_data(rgba).map_err(|e| e.to_string())?;
        }
        Ok(output)
    }

    fn bgra_to_rgba(bgra: &[u8]) -> Vec<u8> {
        let mut rgba = vec![0u8; bgra.len()];
        for (source, target) in bgra.chunks_exact(4).zip(rgba.chunks_exact_mut(4)) {
            target[0] = source[2];
            target[1] = source[1];
            target[2] = source[0];
            target[3] = 255;
        }
        rgba
    }

    /// Box-filter downscale so screenshots fit comfortably in model context
    /// while keeping text legible. Coordinates sent to the model use this
    /// scaled image's grid and are mapped back to the full screen by the agent.
    fn downscale_rgba(source: &[u8], width: u32, height: u32, max_width: u32) -> (Vec<u8>, u32, u32) {
        if width <= max_width || width == 0 || height == 0 {
            return (source.to_vec(), width, height);
        }
        // Never upscale: the output is capped at the requested width and the
        // source width (which is larger here).
        let target_w = max_width.max(1).min(width);
        let target_h = (((height as f64) * (target_w as f64) / (width as f64)).round() as u32).max(1);
        let mut output = vec![0u8; (target_w as usize) * (target_h as usize) * 4];
        let scale_x = width as f64 / target_w as f64;
        let scale_y = height as f64 / target_h as f64;
        for ty in 0..target_h {
            let sy0 = (ty as f64 * scale_y).floor() as u32;
            let sy1 = (((ty + 1) as f64 * scale_y).ceil() as u32).min(height).max(sy0 + 1);
            for tx in 0..target_w {
                let sx0 = (tx as f64 * scale_x).floor() as u32;
                let sx1 = (((tx + 1) as f64 * scale_x).ceil() as u32).min(width).max(sx0 + 1);
                let mut acc = [0u64; 4];
                let mut count = 0u64;
                for y in sy0..sy1 {
                    let row = (y as usize) * (width as usize) * 4;
                    for x in sx0..sx1 {
                        let index = row + (x as usize) * 4;
                        acc[0] += source[index] as u64;
                        acc[1] += source[index + 1] as u64;
                        acc[2] += source[index + 2] as u64;
                        acc[3] += source[index + 3] as u64;
                        count += 1;
                    }
                }
                let out_index = ((ty as usize) * (target_w as usize) + tx as usize) * 4;
                let count = count.max(1);
                output[out_index] = (acc[0] / count) as u8;
                output[out_index + 1] = (acc[1] / count) as u8;
                output[out_index + 2] = (acc[2] / count) as u8;
                output[out_index + 3] = (acc[3] / count).min(255) as u8;
            }
        }
        (output, target_w, target_h)
    }

    pub fn capture_screen(max_width: u32) -> Result<Capture, String> {
        let (screen_width, screen_height) = primary_screen_size()?;
        unsafe {
            let screen_dc = GetDC(std::ptr::null_mut());
            if screen_dc.is_null() {
                return Err("Could not access the screen for capture.".into());
            }
            let memory_dc = CreateCompatibleDC(screen_dc);
            if memory_dc.is_null() {
                ReleaseDC(std::ptr::null_mut(), screen_dc);
                return Err("Could not prepare a screen capture surface.".into());
            }
            let bitmap = CreateCompatibleBitmap(screen_dc, screen_width as i32, screen_height as i32);
            if bitmap.is_null() {
                DeleteDC(memory_dc);
                ReleaseDC(std::ptr::null_mut(), screen_dc);
                return Err("Could not allocate the screen capture bitmap.".into());
            }
            let old = SelectObject(memory_dc, bitmap);
            const SRCCOPY: u32 = 0x00CC_0020;
            let copied = BitBlt(
                memory_dc,
                0,
                0,
                screen_width as i32,
                screen_height as i32,
                screen_dc,
                0,
                0,
                SRCCOPY,
            );
            if copied != 0 {
                let mut cursor: CursorInfo = std::mem::zeroed();
                cursor.cb_size = size_of::<CursorInfo>() as u32;
                if GetCursorInfo(&mut cursor) != 0 && (cursor.flags & 1) != 0 && !cursor.h_cursor.is_null() {
                    // Draw the pointer so the model can see where the cursor is.
                    let _ = DrawIconEx(
                        memory_dc,
                        cursor.pt_screen_pos.x,
                        cursor.pt_screen_pos.y,
                        cursor.h_cursor,
                        0,
                        0,
                        0,
                        std::ptr::null_mut(),
                        3,
                    );
                }
            }
            let mut info: BitmapInfo = std::mem::zeroed();
            info.bmi_header.bi_size = size_of::<BitmapInfoHeader>() as u32;
            info.bmi_header.bi_width = screen_width as i32;
            info.bmi_header.bi_height = -(screen_height as i32); // top-down rows
            info.bmi_header.bi_planes = 1;
            info.bmi_header.bi_bit_count = 32;
            info.bmi_header.bi_compression = 0; // BI_RGB
            let mut pixels = vec![0u8; (screen_width as usize) * (screen_height as usize) * 4];
            let lines = if copied != 0 {
                GetDIBits(
                    memory_dc,
                    bitmap,
                    0,
                    screen_height,
                    pixels.as_mut_ptr(),
                    &mut info,
                    0,
                )
            } else {
                0
            };
            SelectObject(memory_dc, old);
            DeleteObject(bitmap);
            DeleteDC(memory_dc);
            ReleaseDC(std::ptr::null_mut(), screen_dc);
            if copied == 0 || lines == 0 {
                return Err("Windows could not copy the screen image.".into());
            }
            let rgba = bgra_to_rgba(&pixels);
            let (scaled, image_width, image_height) =
                downscale_rgba(&rgba, screen_width, screen_height, max_width);
            let png = encode_png(&scaled, image_width, image_height)?;
            Ok(Capture {
                png,
                rgba: scaled,
                image_width,
                image_height,
                screen_width,
                screen_height,
            })
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn key_combo_parser_handles_names_modifiers_and_punctuation() {
            let combo = parse_key_combo("Ctrl+Shift+Esc").unwrap();
            assert_eq!(combo.main_vk, 0x1B);
            assert_eq!(combo.modifiers, vec![VK_CONTROL, VK_SHIFT]);

            let combo = parse_key_combo("win+r").unwrap();
            assert_eq!(combo.main_vk, b'R' as u16);
            assert_eq!(combo.modifiers, vec![VK_LWIN]);

            let combo = parse_key_combo("alt+tab").unwrap();
            assert_eq!(combo.main_vk, 0x09);
            assert_eq!(combo.modifiers, vec![VK_MENU]);

            let combo = parse_key_combo("enter").unwrap();
            assert_eq!(combo.main_vk, 0x0D);

            let combo = parse_key_combo("ctrl+plus").unwrap();
            assert_eq!(combo.main_vk, 0xBB);
            assert_eq!(combo.modifiers, vec![VK_CONTROL]);

            // A shifted punctuation character pulls Shift in automatically.
            let combo = parse_key_combo("?").unwrap();
            assert_eq!(combo.main_vk, 0xBF);
            assert!(combo.modifiers.contains(&VK_SHIFT));
        }

        #[test]
        fn key_combo_parser_rejects_invalid_combinations() {
            assert!(parse_key_combo("").is_err());
            assert!(parse_key_combo("ctrl").is_err());
            assert!(parse_key_combo("ctrl+a+b").is_err());
            assert!(parse_key_combo("notakey").is_err());
        }

        #[test]
        fn downscale_preserves_aspect_ratio_and_average_colour() {
            // 4x2 red image downscaled to 2x1 must average to pure red.
            let mut source = Vec::new();
            for _ in 0..8 {
                source.extend_from_slice(&[255, 0, 0, 255]);
            }
            let (scaled, width, height) = downscale_rgba(&source, 4, 2, 2);
            assert_eq!((width, height), (2, 1));
            assert_eq!(scaled.len(), 2 * 1 * 4);
            assert_eq!(&scaled[0..4], &[255, 0, 0, 255]);

            // Images already within the width limit are returned untouched.
            let (same, width, height) = downscale_rgba(&source, 4, 2, 1280);
            assert_eq!((width, height), (4, 2));
            assert_eq!(same, source);
        }

        #[test]
        fn bgra_conversion_sets_opaque_alpha() {
            let rgba = bgra_to_rgba(&[10, 20, 30, 0, 1, 2, 3, 99]);
            assert_eq!(rgba, vec![30, 20, 10, 255, 3, 2, 1, 255]);
        }
    }
}

#[cfg(windows)]
pub use win::{
    active_window, capture_screen, click, disable_window_blur, drag, init_process, list_windows,
    foreground_hwnd, minimize_foreground, move_mouse, press_key, scroll, type_text,
};

#[cfg(not(windows))]
mod stub {
    use super::{Capture, WindowInfo};

    fn unavailable<T>() -> Result<T, String> {
        Err("Desktop automation is only available on Windows.".into())
    }

    pub fn init_process() {}
    pub fn disable_window_blur(_hwnd: isize) {}
    pub fn primary_screen_size() -> Result<(u32, u32), String> {
        unavailable()
    }
    pub fn foreground_hwnd() -> isize {
        0
    }
    pub fn minimize_foreground() -> Result<(), String> {
        unavailable()
    }
    pub fn move_mouse(_x: i32, _y: i32) -> Result<(), String> {
        unavailable()
    }
    pub fn click(_x: i32, _y: i32, _button: &str, _double: bool) -> Result<(), String> {
        unavailable()
    }
    pub fn scroll(_amount: i32, _x: Option<i32>, _y: Option<i32>) -> Result<(), String> {
        unavailable()
    }
    pub fn drag(_fx: i32, _fy: i32, _tx: i32, _ty: i32, _duration_ms: u64) -> Result<(), String> {
        unavailable()
    }
    pub fn press_key(_combo: &str) -> Result<(), String> {
        unavailable()
    }
    pub fn type_text(_text: &str) -> Result<(), String> {
        unavailable()
    }
    pub fn active_window() -> Result<WindowInfo, String> {
        unavailable()
    }
    pub fn list_windows() -> Vec<WindowInfo> {
        Vec::new()
    }
    pub fn capture_screen(_max_width: u32) -> Result<Capture, String> {
        unavailable()
    }
}

#[cfg(not(windows))]
pub use stub::{
    active_window, capture_screen, click, disable_window_blur, drag, foreground_hwnd, init_process,
    list_windows, minimize_foreground, move_mouse, press_key, primary_screen_size, scroll, type_text,
};

/// Width cap for screenshots sent to the model (also used by the UI preview).
pub const AGENT_SCREENSHOT_MAX_WIDTH: u32 = 1280;

/// Maps model coordinates (in the scaled screenshot grid) back to physical
/// screen pixels. Returns an error instead of silently clicking the wrong spot.
pub fn scale_point(
    x: f64,
    y: f64,
    image_width: u32,
    image_height: u32,
    screen_width: u32,
    screen_height: u32,
) -> Result<(i32, i32), String> {
    if x < 0.0 || y < 0.0 || x > image_width as f64 || y > image_height as f64 {
        return Err(format!(
            "Coordinates ({x:.0}, {y:.0}) are outside the screenshot ({}×{}). Use coordinates from the latest screenshot.",
            image_width, image_height
        ));
    }
    let sx = (x * screen_width as f64 / image_width as f64).round() as i64;
    let sy = (y * screen_height as f64 / image_height as f64).round() as i64;
    let sx = sx.clamp(0, screen_width.saturating_sub(1) as i64) as i32;
    let sy = sy.clamp(0, screen_height.saturating_sub(1) as i64) as i32;
    Ok((sx, sy))
}

#[cfg(test)]
mod scale_tests {
    use super::scale_point;

    #[test]
    fn scales_from_screenshot_grid_to_screen_pixels() {
        assert_eq!(scale_point(640.0, 360.0, 1280, 720, 1920, 1080).unwrap(), (960, 540));
        assert_eq!(scale_point(0.0, 0.0, 1280, 720, 1920, 1080).unwrap(), (0, 0));
        // No scaling needed when the screenshot matches the screen.
        assert_eq!(scale_point(100.0, 200.0, 1920, 1080, 1920, 1080).unwrap(), (100, 200));
    }

    #[test]
    fn rejects_coordinates_outside_the_screenshot() {
        assert!(scale_point(1281.0, 100.0, 1280, 720, 1920, 1080).is_err());
        assert!(scale_point(-1.0, 100.0, 1280, 720, 1920, 1080).is_err());
    }
}
