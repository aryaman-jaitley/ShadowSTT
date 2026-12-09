//! Kage's small brain, steps H3 and H5 (see docs/kage-hands-free.md).
//!
//! H3  Wake judge: a small local language model (Qwen, run by llama.cpp on the GPU) reads a
//!     sentence that contains "Kage" and decides: talking TO Kage, or only ABOUT it?
//! H5  Fast lane: for a request, the same model picks one simple action (time, volume,
//!     open an app...) and this file does it right here, offline. Anything else gets
//!     "I can't do that yet" for now; the Claude lane comes later.

use serde_json::{json, Value};
use std::time::{Duration, Instant};

pub const LLM_PORT: u16 = 18083;
const JUDGE_PROMPT: &str = include_str!("prompts/judge.txt");
const ACTION_PROMPT: &str = include_str!("prompts/action.txt");

fn ask(system: &str, user: &str, schema: Value) -> Result<Value, String> {
    let body = json!({
        "messages": [{"role": "system", "content": system}, {"role": "user", "content": user}],
        "temperature": 0,
        "max_tokens": 40,
        "response_format": {"type": "json_object", "schema": schema},
    });
    let resp = ureq::post(&format!("http://127.0.0.1:{LLM_PORT}/v1/chat/completions"))
        .timeout(Duration::from_secs(10))
        .send_json(body)
        .map_err(|e| format!("Kage's brain isn't responding: {e}"))?;
    let v: Value = resp.into_json().map_err(|e| e.to_string())?;
    let content = v["choices"][0]["message"]["content"].as_str().ok_or("empty answer")?;
    serde_json::from_str(content).map_err(|e| e.to_string())
}

/// H3. Returns (talking to Kage?, milliseconds taken).
pub fn judge(previous: &str, sentence: &str) -> Result<(bool, u64), String> {
    let t = Instant::now();
    let user = if previous.is_empty() {
        format!("Sentence: \"{sentence}\"")
    } else {
        format!("Sentence before: \"{previous}\"\nSentence: \"{sentence}\"")
    };
    // The model names the role the word plays; only "called" wakes Kage. On 80 labelled
    // sentences this beat a plain yes/no answer (92% vs 90%, no missed calls).
    let schema = json!({
        "type": "object",
        "properties": {"role": {"type": "string", "enum": ["called", "subject", "mentioned", "cage"]}},
        "required": ["role"]
    });
    let v = ask(JUDGE_PROMPT, &user, schema)?;
    Ok((v["role"].as_str() == Some("called"), t.elapsed().as_millis() as u64))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Action {
    pub name: String,
    pub value: String,
}

const ACTIONS: &[&str] = &[
    "time", "date", "volume_up", "volume_down", "mute", "unmute", "play_pause", "next_track",
    "previous_track", "open_app", "open_folder", "timer", "greeting", "other",
];

/// H5, step 1: which simple action is this request?
pub fn parse_action(request: &str) -> Result<Action, String> {
    let schema = json!({
        "type": "object",
        "properties": {"action": {"type": "string", "enum": ACTIONS}, "value": {"type": "string"}},
        "required": ["action", "value"]
    });
    let v = ask(ACTION_PROMPT, &format!("Request: \"{request}\""), schema)?;
    Ok(Action {
        name: v["action"].as_str().unwrap_or("other").to_string(),
        value: v["value"].as_str().unwrap_or("").trim().to_string(),
    })
}

/// H5, step 2: do it. Returns what Kage says back, or None for "other".
pub fn run(action: &Action, on_timer_done: impl FnOnce(String) + Send + 'static) -> Option<String> {
    let now = chrono::Local::now();
    Some(match action.name.as_str() {
        "time" => format!("It's {}.", now.format("%-I:%M %p").to_string().to_lowercase()),
        "date" => format!("Today is {}.", now.format("%A, %-d %B")),
        "volume_up" => {
            keys::tap(keys::VOLUME_UP, 5);
            "Volume up.".into()
        }
        "volume_down" => {
            keys::tap(keys::VOLUME_DOWN, 5);
            "Volume down.".into()
        }
        "mute" | "unmute" => {
            keys::tap(keys::VOLUME_MUTE, 1);
            if action.name == "mute" { "Muted.".into() } else { "Unmuted.".into() }
        }
        "play_pause" => {
            keys::tap(keys::PLAY_PAUSE, 1);
            "Done.".into()
        }
        "next_track" => {
            keys::tap(keys::NEXT, 1);
            "Next.".into()
        }
        "previous_track" => {
            keys::tap(keys::PREV, 1);
            "Previous.".into()
        }
        "open_app" => match find_app(&action.value) {
            Some((name, path)) => {
                open(&path);
                format!("Opening {name}.")
            }
            None => format!("I couldn't find an app called \"{}\".", action.value),
        },
        "open_folder" => match find_folder(&action.value) {
            Some(path) => {
                open(&path);
                format!("Opening {}.", path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
            }
            None => format!("I couldn't find a folder called \"{}\".", action.value),
        },
        "timer" => {
            let secs: u64 = action.value.chars().filter(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap_or(0);
            if secs == 0 || secs > 24 * 3600 {
                return Some("How long should the timer be?".into());
            }
            let label = human_duration(secs);
            let done = label.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(secs));
                on_timer_done(format!("Your {done} timer is done."));
            });
            format!("Timer set for {label}.")
        }
        "greeting" => "I'm listening.".into(),
        _ => return None,
    })
}

fn human_duration(secs: u64) -> String {
    let (m, s) = (secs / 60, secs % 60);
    match (m, s) {
        (0, s) => format!("{s} seconds"),
        (1, 0) => "1 minute".into(),
        (m, 0) => format!("{m} minutes"),
        (m, s) => format!("{m} min {s} s"),
    }
}

fn open(path: &std::path::Path) {
    let _ = std::process::Command::new("explorer.exe").arg(path).spawn();
}

/// Lowercase letters and digits only: "Visual Studio Code" -> "visualstudiocode".
fn squash(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

/// Finds an app among the Start menu shortcuts (all users and yours). Only shortcuts are
/// opened, so Kage can start apps but can't run arbitrary programs.
fn find_app(name: &str) -> Option<(String, std::path::PathBuf)> {
    let want = squash(name);
    if want.is_empty() {
        return None;
    }
    let roots = [
        std::env::var("ProgramData").ok().map(|p| format!("{p}\\Microsoft\\Windows\\Start Menu\\Programs")),
        std::env::var("APPDATA").ok().map(|p| format!("{p}\\Microsoft\\Windows\\Start Menu\\Programs")),
    ];
    let mut best: Option<(usize, String, std::path::PathBuf)> = None;
    for root in roots.into_iter().flatten() {
        for path in walk(std::path::Path::new(&root), 3) {
            if path.extension().map(|e| e != "lnk").unwrap_or(true) {
                continue;
            }
            let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            let have = squash(&stem);
            if have.contains("uninstall") || have.is_empty() {
                continue;
            }
            // Exact name beats "starts with" beats "contains"; shorter names win ties.
            let rank = if have == want {
                0
            } else if have.starts_with(&want) {
                1
            } else if have.contains(&want) {
                2
            } else {
                continue;
            };
            let score = rank * 1000 + have.len();
            if best.as_ref().map(|b| score < b.0).unwrap_or(true) {
                best = Some((score, stem, path));
            }
        }
    }
    best.map(|(_, n, p)| (n, p))
}

/// Known folders first, then a folder with that name up to two levels inside your home folder.
fn find_folder(name: &str) -> Option<std::path::PathBuf> {
    let home = std::path::PathBuf::from(std::env::var("USERPROFILE").ok()?);
    let want = squash(name);
    for known in ["Downloads", "Documents", "Desktop", "Pictures", "Music", "Videos"] {
        if want == squash(known) || want == squash(known.trim_end_matches('s')) {
            let p = home.join(known);
            if p.is_dir() {
                return Some(p);
            }
            if let Ok(od) = std::env::var("OneDrive") {
                let p = std::path::Path::new(&od).join(known);
                if p.is_dir() {
                    return Some(p);
                }
            }
        }
    }
    let mut best: Option<(usize, std::path::PathBuf)> = None;
    for dir in walk_dirs(&home, 2) {
        let have = squash(&dir.file_name().unwrap_or_default().to_string_lossy());
        if have.starts_with('.') || have.is_empty() {
            continue;
        }
        let rank = if have == want { 0 } else if have.contains(&want) || want.contains(&have) && have.len() >= 4 { 1 } else { continue };
        let score = rank * 1000 + dir.components().count();
        if best.as_ref().map(|b| score < b.0).unwrap_or(true) {
            best = Some((score, dir));
        }
    }
    best.map(|b| b.1)
}

fn walk(root: &std::path::Path, depth: usize) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(root) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                if depth > 0 {
                    out.extend(walk(&p, depth - 1));
                }
            } else {
                out.push(p);
            }
        }
    }
    out
}

fn walk_dirs(root: &std::path::Path, depth: usize) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(root) {
        for e in rd.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            if p.is_dir() && !name.starts_with('.') && name != "AppData" && name != "node_modules" {
                out.push(p.clone());
                if depth > 1 {
                    out.extend(walk_dirs(&p, depth - 1));
                }
            }
        }
    }
    out
}

/// Media and volume keys, pressed like the keys on a laptop keyboard.
pub(crate) mod keys {
    pub const ENTER: u16 = 0x0D;
    pub const VOLUME_MUTE: u16 = 0xAD;
    pub const VOLUME_DOWN: u16 = 0xAE;
    pub const VOLUME_UP: u16 = 0xAF;
    pub const NEXT: u16 = 0xB0;
    pub const PREV: u16 = 0xB1;
    pub const PLAY_PAUSE: u16 = 0xB3;

    pub fn tap(vk: u16, times: usize) {
        #[cfg(windows)]
        {
            use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
                SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
            };
            let key = |up: bool| INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: if up { KEYEVENTF_KEYUP } else { 0 }, time: 0, dwExtraInfo: 0 },
                },
            };
            for _ in 0..times {
                let inputs = [key(false), key(true)];
                unsafe { SendInput(2, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32) };
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
        }
    }
}
