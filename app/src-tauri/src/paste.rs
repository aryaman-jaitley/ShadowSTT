//! Putting text into the app you were typing in.
//! Copies the text, presses Ctrl+V for you, then puts your old clipboard back.
//! Windows blocks key presses into apps running as administrator, so for those
//! the text is left on the clipboard and the bar says "Copied, press Ctrl+V".

use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq)]
pub enum Outcome {
    Pasted,
    CopiedOnly,
}

pub fn paste(text: &str) -> Result<Outcome, String> {
    let mut cb = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    let previous = cb.get_text().ok();
    cb.set_text(text.to_string()).map_err(|e| e.to_string())?;

    if win::foreground_is_elevated() {
        return Ok(Outcome::CopiedOnly);
    }
    // Test safety lock: with SHADOWSTT_PASTE_ONLY_INTO set, only ever paste into the window
    // with exactly that title (the test box), never into whatever else is in front.
    let front = win::foreground_title();
    eprintln!("[shadowstt] pasting into window: {front:?}");
    if let Ok(only) = std::env::var("SHADOWSTT_PASTE_ONLY_INTO") {
        if front != only {
            eprintln!("[shadowstt] test lock: not pasting into {front:?}");
            if let Some(prev) = previous {
                let _ = cb.set_text(prev);
            }
            return Ok(Outcome::CopiedOnly);
        }
    }
    win::wait_for_modifiers_released(Duration::from_millis(1500));
    std::thread::sleep(Duration::from_millis(30));
    win::press_ctrl_v();
    // Give the target app time to read the clipboard before restoring it.
    std::thread::sleep(Duration::from_millis(300));
    if let Some(prev) = previous {
        let _ = cb.set_text(prev);
    }
    Ok(Outcome::Pasted)
}

pub fn copy(text: &str) -> Result<(), String> {
    arboard::Clipboard::new().and_then(|mut c| c.set_text(text.to_string())).map_err(|e| e.to_string())
}

#[cfg(windows)]
mod win {
    use super::*;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows_sys::Win32::System::Threading::{OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_CONTROL, VK_LWIN,
        VK_MENU, VK_RWIN, VK_SHIFT,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId};

    pub fn foreground_title() -> String {
        let mut buf = [0u16; 256];
        let n = unsafe { GetWindowTextW(GetForegroundWindow(), buf.as_mut_ptr(), buf.len() as i32) };
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }

    /// Waits until Ctrl, Alt, Shift and Win are all up, so we don't send Ctrl+Alt+V.
    pub fn wait_for_modifiers_released(timeout: Duration) {
        let start = Instant::now();
        while start.elapsed() < timeout {
            let held = [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN]
                .iter()
                .any(|&vk| unsafe { GetAsyncKeyState(vk as i32) } as u16 & 0x8000 != 0);
            if !held {
                return;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
    }

    fn key(vk: u16, up: bool) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: if up { KEYEVENTF_KEYUP } else { 0 }, time: 0, dwExtraInfo: 0 },
            },
        }
    }

    pub fn press_ctrl_v() {
        let inputs = [key(VK_CONTROL, false), key(0x56, false), key(0x56, true), key(VK_CONTROL, true)];
        unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32) };
    }

    /// True if the window you're typing in belongs to an app running as administrator.
    pub fn foreground_is_elevated() -> bool {
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_null() {
                return false;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            let proc: HANDLE = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if proc.is_null() {
                return false;
            }
            let mut token: HANDLE = std::ptr::null_mut();
            let opened = OpenProcessToken(proc, TOKEN_QUERY, &mut token) != 0;
            CloseHandle(proc);
            if !opened {
                return true; // we may not look inside an elevated app's token
            }
            let mut elev = TOKEN_ELEVATION { TokenIsElevated: 0 };
            let mut len = 0u32;
            let ok = GetTokenInformation(
                token,
                TokenElevation,
                &mut elev as *mut _ as *mut _,
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut len,
            ) != 0;
            CloseHandle(token);
            ok && elev.TokenIsElevated != 0
        }
    }
}

#[cfg(not(windows))]
mod win {
    use super::*;
    pub fn wait_for_modifiers_released(_: Duration) {}
    pub fn press_ctrl_v() {}
    pub fn foreground_title() -> String {
        String::new()
    }
    pub fn foreground_is_elevated() -> bool {
        false
    }
}
