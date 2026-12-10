//! User settings, saved as settings.json next to History.

use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// Shortcut in the form "ctrl+alt+Space" (key names are KeyboardEvent.code names).
    pub hotkey: String,
    /// "hold": hold the keys while talking. "toggle": press once to start, again to stop.
    pub mode: String,
    /// "auto" (English or Hindi, whichever you speak), "en" or "hi".
    pub language: String,
    /// Show um/uh/haan in the live bar (dimmed).
    pub show_fillers_live: bool,
    /// Keep um/uh in the pasted text.
    pub keep_fillers: bool,
    /// Leave the bar on screen after pasting; close it with the X.
    pub keep_bar: bool,
    /// "bottom" or "top".
    pub bar_position: String,
    /// Microphone name; empty = Windows default.
    pub mic: String,
    pub start_with_windows: bool,
    /// Hands-free: the mic stays on and listens for "Kage".
    pub hands_free: bool,
    /// What Kage does when called: "dictate" (types what you say next, like the shortcut)
    /// or "agent" (does simple actions; asks Claude later).
    pub kage_mode: String,
    /// After Kage types something, press Enter (sends it, e.g. to Claude).
    pub kage_enter: bool,
    /// Your words: names and terms ShadowSTT should always spell your way.
    pub custom_words: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            hotkey: "ctrl+alt+Space".into(),
            mode: "hold".into(),
            language: "auto".into(),
            show_fillers_live: true,
            keep_fillers: false,
            keep_bar: false,
            bar_position: "bottom".into(),
            mic: String::new(),
            start_with_windows: false,
            hands_free: false,
            kage_mode: "dictate".into(),
            kage_enter: false,
            custom_words: vec!["Kage".into(), "ShadowSTT".into()],
        }
    }
}

impl Settings {
    /// The value sent to Whisper's language field.
    pub fn whisper_language(&self) -> &str {
        match self.language.as_str() {
            "en" => "en",
            "hi" => "hi",
            _ => "auto",
        }
    }
}

pub fn load(path: &Path) -> Settings {
    std::fs::read_to_string(path)
        .ok()
        // Tolerate a byte-order mark (Notepad and PowerShell add one).
        .and_then(|s| serde_json::from_str(s.trim_start_matches('\u{feff}')).ok())
        .unwrap_or_default()
}

pub fn save(path: &Path, s: &Settings) -> Result<(), String> {
    let json = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
    std::fs::write(path, json).map_err(|e| e.to_string())
}

/// Adds or removes the app from Windows startup (HKCU\...\Run, no admin needed).
pub fn set_start_with_windows(on: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
        let mut cmd = std::process::Command::new("reg");
        if on {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let value = format!("\"{}\" --hidden", exe.display());
            cmd.args(["add", key, "/v", "ShadowSTT", "/t", "REG_SZ", "/d", &value, "/f"]);
        } else {
            cmd.args(["delete", key, "/v", "ShadowSTT", "/f"]);
        }
        cmd.creation_flags(0x0800_0000);
        let out = cmd.output().map_err(|e| e.to_string())?;
        // Deleting a value that isn't there fails; that's fine.
        if on && !out.status.success() {
            return Err("Couldn't add the app to Windows startup".into());
        }
    }
    Ok(())
}
