mod audio;
mod engine;
mod handsfree;
mod intent;
mod history;
mod paste;
mod settings;
mod testlab;

use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, RunEvent, WebviewWindow, WindowEvent};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

const LIVE_EVERY: Duration = Duration::from_millis(300);
/// Whisper reads at most 30 s at a time. For longer dictations the live view "locks in"
/// the text so far at a quiet moment once the open part passes this length, and carries on.
const LIVE_WINDOW_SECONDS: f32 = 20.0;
const TAIL: Duration = Duration::from_millis(150); // keep recording briefly after you let go

/// Test mode: if SHADOWSTT_FAKE_MIC points to a 16 kHz mono WAV, the app uses that file
/// instead of the microphone, through exactly the same code. Used for automated tests.
fn fake_mic() -> Option<&'static Vec<f32>> {
    static FAKE: OnceLock<Option<Vec<f32>>> = OnceLock::new();
    FAKE.get_or_init(|| {
        let path = std::env::var("SHADOWSTT_FAKE_MIC").ok()?;
        let mut r = hound::WavReader::open(path).ok()?;
        Some(r.samples::<i16>().filter_map(|s| s.ok()).map(|s| s as f32 / 32768.0).collect())
    })
    .as_ref()
}
/// Tried in order when the saved shortcut is taken by another app.
const FALLBACK_HOTKEYS: &[&str] = &["ctrl+alt+Space", "alt+shift+Space", "ctrl+shift+Space", "ctrl+alt+KeyD", "F9"];

struct AppState {
    recorder: audio::Recorder,
    engine: OnceLock<engine::Engine>,
    engine_ready: AtomicBool,
    recording: AtomicBool,
    session: AtomicU64,
    /// The session the user closed with the X; its text is kept in History but not pasted.
    cancelled: AtomicU64,
    started: Mutex<Instant>,
    settings: Mutex<settings::Settings>,
    /// The shortcut currently registered with Windows.
    hotkey: Mutex<Option<Shortcut>>,
    hotkey_error: Mutex<Option<String>>,
    /// Toggle mode: ignore a second press that comes too fast (key bounce).
    last_toggle: Mutex<Instant>,
    /// "Keep bar on screen" is on, but you closed it with the X: stay hidden until next dictation.
    bar_closed: AtomicBool,
    kage_item: Mutex<Option<MenuItem<tauri::Wry>>>,
    /// Set when a dictation was much slower than it should be: the watchdog restarts the engine.
    engine_slow: AtomicBool,
    kage_stamp: AtomicU64,
    /// Kage dictation: words said in the wake sentence after the name ("Kage, fix the bug"),
    /// put in front of the text. Empty for the shortcut.
    voice_prefix: Mutex<String>,
    /// This session was started by voice (Kage), not the shortcut.
    voice_session: AtomicBool,
    /// Last moment the mic heard voice while recording (for "stop when you stop talking").
    last_voice: Mutex<Instant>,
}

fn current_settings(app: &AppHandle) -> settings::Settings {
    app.state::<AppState>().settings.lock().unwrap().clone()
}

/// "ctrl+alt+Space" -> "Ctrl + Alt + Space"
fn pretty_hotkey(h: &str) -> String {
    h.split('+')
        .map(|t| match t.to_lowercase().as_str() {
            "ctrl" | "control" => "Ctrl".to_string(),
            "alt" => "Alt".to_string(),
            "shift" => "Shift".to_string(),
            "super" | "win" | "meta" => "Win".to_string(),
            _ => t.trim_start_matches("Key").trim_start_matches("Digit").to_string(),
        })
        .collect::<Vec<_>>()
        .join(" + ")
}

/// Registers a new shortcut with Windows, replacing the old one. On failure the old one stays.
fn apply_hotkey(app: &AppHandle, text: &str) -> Result<(), String> {
    let new: Shortcut = text.parse().map_err(|_| format!("\"{}\" isn't a shortcut Windows accepts", pretty_hotkey(text)))?;
    let st = app.state::<AppState>();
    let mut cur = st.hotkey.lock().unwrap();
    if *cur == Some(new) {
        return Ok(());
    }
    let gs = app.global_shortcut();
    if let Some(old) = *cur {
        let _ = gs.unregister(old);
    }
    let result = gs.register(new);
    eprintln!("[shadowstt] register {text}: {:?}", result.as_ref().map_err(|e| e.to_string()));
    match result {
        Ok(()) => {
            *cur = Some(new);
            *st.hotkey_error.lock().unwrap() = None;
            if let Some(tray) = app.tray_by_id("tray") {
                let _ = tray.set_tooltip(Some(format!("ShadowSTT: {}", pretty_hotkey(text))));
            }
            Ok(())
        }
        Err(_) => {
            if let Some(old) = *cur {
                let _ = gs.register(old);
            }
            Err(format!("{} is already used by another app. Pick another.", pretty_hotkey(text)))
        }
    }
}

/// The app used to be called "Dictation" (data in %APPDATA%\com.local.dictation).
/// First run as ShadowSTT: copy History, settings and recordings over, and remove the old
/// Windows startup entry. The old folder is left in place, untouched.
fn migrate_from_old_name(app: &AppHandle) {
    let Ok(new) = app.path().app_data_dir() else { return };
    let Some(old) = new.parent().map(|p| p.join("com.local.dictation")) else { return };
    let _ = std::fs::create_dir_all(new.join("recordings"));
    if old.is_dir() && !new.join("settings.json").exists() && !new.join("history.json").exists() {
        for f in ["settings.json", "history.json"] {
            let _ = std::fs::copy(old.join(f), new.join(f));
        }
        if let Ok(rd) = std::fs::read_dir(old.join("recordings")) {
            for e in rd.flatten() {
                let _ = std::fs::copy(e.path(), new.join("recordings").join(e.file_name()));
            }
        }
        // History entries point at the old recordings folder; point them at the new one.
        let hist = new.join("history.json");
        if let Ok(text) = std::fs::read_to_string(&hist) {
            let _ = std::fs::write(&hist, text.replace("com.local.dictation", "com.shadowstt.app"));
        }
        eprintln!("[shadowstt] copied data from the old app folder");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("reg")
            .args(["delete", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run", "/v", "Dictation", "/f"])
            .creation_flags(0x0800_0000)
            .output();
    }
}

fn settings_path(app: &AppHandle) -> PathBuf {
    data_dir(app).join("settings.json")
}

#[derive(Serialize, Clone, Default)]
struct StatePayload {
    state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    seconds: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<String>,
}

#[derive(Serialize, Clone)]
struct Partial {
    text: String,
    paused: bool,
}

#[derive(Serialize, Clone)]
struct EngineStatus {
    ready: bool,
    message: String,
}

fn data_dir(app: &AppHandle) -> PathBuf {
    let dir = app.path().app_data_dir().expect("no app data dir");
    let _ = std::fs::create_dir_all(dir.join("recordings"));
    dir
}

fn history_path(app: &AppHandle) -> PathBuf {
    data_dir(app).join("history.json")
}

// ---------------------------------------------------------------- commands for the window

#[tauri::command]
fn list_history(app: AppHandle) -> Vec<history::Entry> {
    history::load(&history_path(&app))
}

#[tauri::command]
fn clear_history(app: AppHandle) -> Result<(), String> {
    history::save(&history_path(&app), &[])
}

#[tauri::command]
fn copy_text(text: String) -> Result<(), String> {
    paste::copy(&text)
}

#[tauri::command]
fn kage_recent(app: AppHandle) -> (Vec<handsfree::Heard>, handsfree::Stats) {
    let hf = app.state::<handsfree::HandsFree>();
    let recent = hf.recent.lock().unwrap().iter().cloned().collect();
    let stats = hf.stats.lock().unwrap().clone();
    (recent, stats)
}

/// Shows Kage in the bar (unless you're dictating): a label, a line of text, then hides.
pub(crate) fn show_kage(app: &AppHandle, label: &str, text: &str, for_ms: u64) {
    let st = app.state::<AppState>();
    if st.recording.load(Ordering::SeqCst) {
        return;
    }
    let session = st.session.load(Ordering::SeqCst);
    if let Some(w) = app.get_webview_window("overlay") {
        place_overlay(&w, &current_settings(app).bar_position);
        show_overlay(&w);
    }
    emit_state(app, StatePayload { state: "kage", text: Some(text.to_string()), message: Some(label.to_string()), ..Default::default() });
    // A newer Kage message replaces this one; only the latest hides the bar.
    let stamp = st.kage_stamp.fetch_add(1, Ordering::SeqCst) + 1;
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(for_ms));
        if app.state::<AppState>().kage_stamp.load(Ordering::SeqCst) == stamp {
            hide_later(&app, session, Duration::ZERO);
        }
    });
}

fn update_kage_tray(app: &AppHandle, on: bool) {
    if let Some(item) = app.state::<AppState>().kage_item.lock().unwrap().as_ref() {
        let _ = item.set_text(if on { "Kage: listening (click to stop)" } else { "Kage: off (click to listen)" });
    }
    if let Some(tray) = app.tray_by_id("tray") {
        let hk = pretty_hotkey(&current_settings(app).hotkey);
        let _ = tray.set_tooltip(Some(if on { format!("ShadowSTT: {hk} · Kage listening") } else { format!("ShadowSTT: {hk}") }));
    }
}

#[tauri::command]
fn get_settings(app: AppHandle) -> settings::Settings {
    current_settings(&app)
}

#[tauri::command]
fn list_mics() -> Vec<String> {
    audio::list_inputs()
}

#[tauri::command]
fn quit_app(app: AppHandle) {
    app.exit(0);
}

/// While you're typing a new shortcut in Settings, the old one shouldn't start a dictation.
#[tauri::command]
fn pause_hotkey(app: AppHandle, paused: bool) {
    let st = app.state::<AppState>();
    let current = *st.hotkey.lock().unwrap();
    if let Some(h) = current {
        let gs = app.global_shortcut();
        let _ = if paused { gs.unregister(h) } else { gs.register(h) };
    }
}

/// Saves settings and applies each change right away. Returns what was actually saved.
#[tauri::command]
fn save_settings(app: AppHandle, new: settings::Settings) -> Result<settings::Settings, String> {
    let st = app.state::<AppState>();
    let old = current_settings(&app);
    let mut new = new;
    let mut problem = None;
    if new.hotkey != old.hotkey {
        if let Err(e) = apply_hotkey(&app, &new.hotkey) {
            new.hotkey = old.hotkey.clone();
            problem = Some(e);
        }
    }
    if new.mic != old.mic {
        st.recorder.set_device(&new.mic);
    }
    if new.start_with_windows != old.start_with_windows {
        if let Err(e) = settings::set_start_with_windows(new.start_with_windows) {
            new.start_with_windows = old.start_with_windows;
            problem = Some(e);
        }
    }
    *st.settings.lock().unwrap() = new.clone();
    settings::save(&settings_path(&app), &new)?;
    if new.hands_free != old.hands_free {
        update_kage_tray(&app, new.hands_free);
    }
    let _ = app.emit("dictation://settings", new.clone());

    // The bar: move it, and show or hide it to match "keep bar on screen".
    if let Some(w) = app.get_webview_window("overlay") {
        let recording = st.recording.load(Ordering::SeqCst);
        if new.bar_position != old.bar_position {
            place_overlay(&w, &new.bar_position);
        }
        if new.keep_bar && !old.keep_bar {
            st.bar_closed.store(false, Ordering::SeqCst);
            place_overlay(&w, &new.bar_position);
            show_overlay(&w);
        } else if !new.keep_bar && old.keep_bar && !recording {
            hide_overlay(&w);
        }
    }
    match problem {
        Some(e) => Err(e),
        None => Ok(new),
    }
}

/// The X on the bar: hide it now. If you're mid-dictation, stop without pasting.
#[tauri::command]
fn close_overlay(app: AppHandle) {
    let st = app.state::<AppState>();
    st.bar_closed.store(true, Ordering::SeqCst);
    st.cancelled.store(st.session.load(Ordering::SeqCst), Ordering::SeqCst);
    if st.recording.swap(false, Ordering::SeqCst) {
        let _ = st.recorder.stop();
    }
    if let Some(w) = app.get_webview_window("overlay") {
        hide_overlay(&w);
    }
    emit_state(&app, StatePayload { state: "idle", ..Default::default() });
}

#[tauri::command]
fn engine_status(app: AppHandle) -> EngineStatus {
    let st = app.state::<AppState>();
    let ready = st.engine_ready.load(Ordering::SeqCst);
    let hotkey_problem = st.hotkey_error.lock().unwrap().clone();
    let message = if let Some(e) = hotkey_problem {
        e
    } else if !st.recorder.is_ok() {
        "Microphone not available".to_string()
    } else if ready {
        "Ready".to_string()
    } else {
        "Starting the speech engine…".to_string()
    };
    EngineStatus { ready, message }
}

// ---------------------------------------------------------------- the bar window

fn place_overlay(w: &WebviewWindow, position: &str) {
    if let (Ok(Some(mon)), Ok(size)) = (w.primary_monitor(), w.outer_size()) {
        let m = mon.size();
        let p = mon.position();
        let x = p.x + (m.width as i32 - size.width as i32) / 2;
        let y = if position == "top" {
            p.y + (12.0 * mon.scale_factor()) as i32
        } else {
            p.y + m.height as i32 - size.height as i32 - (88.0 * mon.scale_factor()) as i32
        };
        let _ = w.set_position(PhysicalPosition::new(x, y));
    }
}

/// Show the bar without taking keyboard focus away from the app you're typing in.
fn show_overlay(w: &WebviewWindow) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_SHOWNOACTIVATE};
        if let Ok(hwnd) = w.hwnd() {
            unsafe { ShowWindow(hwnd.0 as _, SW_SHOWNOACTIVATE) };
            return;
        }
    }
    let _ = w.show();
}

/// Hide the bar. Must match show_overlay: Tauri didn't do the showing, so it
/// thinks the bar is already hidden and its own hide() would do nothing.
fn hide_overlay(w: &WebviewWindow) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
        if let Ok(hwnd) = w.hwnd() {
            unsafe { ShowWindow(hwnd.0 as _, SW_HIDE) };
            return;
        }
    }
    let _ = w.hide();
}

fn emit_state(app: &AppHandle, p: StatePayload) {
    let _ = app.emit("dictation://state", p);
}

fn hide_later(app: &AppHandle, session: u64, after: Duration) {
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(after);
        let st = app.state::<AppState>();
        // Only if no new dictation started in the meantime.
        if st.session.load(Ordering::SeqCst) == session && !st.recording.load(Ordering::SeqCst) {
            let keep = st.settings.lock().unwrap().keep_bar && !st.bar_closed.load(Ordering::SeqCst);
            if !keep {
                if let Some(w) = app.get_webview_window("overlay") {
                    hide_overlay(&w);
                }
            }
            emit_state(&app, StatePayload { state: "idle", ..Default::default() });
        }
    });
}

// ---------------------------------------------------------------- hotkey down: start + live words

fn on_hotkey_down(app: &AppHandle) {
    let st = app.state::<AppState>();
    if st.recording.load(Ordering::SeqCst) {
        return; // key auto-repeat while held
    }
    st.voice_session.store(false, Ordering::SeqCst);
    st.voice_prefix.lock().unwrap().clear();
    start_dictation(app, 0.0);
}

/// Loudness that counts as your voice (your voice measures ~0.02, the room ~0.0002).
const VOICE_LEVEL: f32 = 0.004;
/// Kage dictation stops after this much quiet...
const VOICE_DONE_QUIET: Duration = Duration::from_millis(2000);

/// "Hey Kage" in "type for me" mode: record what you say next and paste it when you stop
/// talking. `prefix` = anything you already said after the name in the wake sentence.
/// `backfill` = seconds of audio to keep from before now (said while Kage was deciding).
pub(crate) fn start_voice_dictation(app: &AppHandle, prefix: String, backfill: f32) {
    let st = app.state::<AppState>();
    if st.recording.load(Ordering::SeqCst) {
        return;
    }
    st.voice_session.store(true, Ordering::SeqCst);
    *st.voice_prefix.lock().unwrap() = prefix.clone();
    *st.last_voice.lock().unwrap() = Instant::now() - Duration::from_secs(60);
    let session = start_dictation(app, backfill);
    if !prefix.is_empty() {
        let _ = app.emit("dictation://partial", Partial { text: prefix.clone(), paused: false });
    }
    // Stop when you stop talking. If nothing more is said: with a request already in the
    // wake sentence, paste that after 2 s; after a bare "Hey Kage", give up after 6 s.
    let app = app.clone();
    std::thread::spawn(move || {
        let st = app.state::<AppState>();
        let begun = Instant::now();
        let give_up = if prefix.is_empty() { Duration::from_secs(6) } else { Duration::from_secs(2) };
        loop {
            std::thread::sleep(Duration::from_millis(100));
            if st.session.load(Ordering::SeqCst) != session || !st.recording.load(Ordering::SeqCst) {
                return; // finished another way (the X, the shortcut)
            }
            // Test mode: judge loudness from the fake clip instead of the (silent) real mic.
            if let Some(f) = fake_mic() {
                let i = (st.started.lock().unwrap().elapsed().as_secs_f32() * audio::TARGET_RATE as f32) as usize;
                if i < f.len() && audio::rms(&f[i.saturating_sub(1600)..i.max(1)]) > VOICE_LEVEL {
                    *st.last_voice.lock().unwrap() = Instant::now();
                }
            }
            let last = *st.last_voice.lock().unwrap();
            let heard_any = last > begun;
            if heard_any && last.elapsed() >= VOICE_DONE_QUIET {
                eprintln!("[kage] you stopped talking; finishing");
                on_hotkey_up(&app);
                return;
            }
            if !heard_any && begun.elapsed() >= give_up {
                eprintln!("[kage] nothing more said");
                if prefix.is_empty() {
                    close_overlay(app.clone());
                } else {
                    // Paste just the request from the wake sentence.
                    st.cancelled.store(session, Ordering::SeqCst);
                    st.recording.store(false, Ordering::SeqCst);
                    let _ = st.recorder.stop();
                    finish_text(&app, session, prefix.clone(), prefix.clone(), 0.0, Instant::now(), None);
                }
                return;
            }
        }
    });
}

/// Starts recording + live words. Returns the session number.
fn start_dictation(app: &AppHandle, backfill: f32) -> u64 {
    let st = app.state::<AppState>();
    if st.recording.swap(true, Ordering::SeqCst) {
        return st.session.load(Ordering::SeqCst);
    }
    let session = st.session.fetch_add(1, Ordering::SeqCst) + 1;
    st.bar_closed.store(false, Ordering::SeqCst);
    let language = current_settings(app).whisper_language().to_string();
    let prompt = engine::dictation_prompt(&current_settings(app).custom_words);
    eprintln!("[shadowstt] hotkey down, session {session}, mic ok: {}", st.recorder.is_ok());
    st.recorder.start_with_backfill(backfill);
    *st.started.lock().unwrap() = Instant::now();
    if let Some(w) = app.get_webview_window("overlay") {
        place_overlay(&w, &current_settings(app).bar_position);
        show_overlay(&w);
    }
    let label = st.voice_session.load(Ordering::SeqCst).then(|| "Kage is listening".to_string());
    emit_state(app, StatePayload { state: "listening", message: label, ..Default::default() });

    // Live words: every 0.3 s, send the open part of the recording to the fast model.
    // Text before `commit_at` is locked in, so live words never stop, however long you talk.
    let app = app.clone();
    std::thread::spawn(move || {
        let st = app.state::<AppState>();
        let rate = audio::TARGET_RATE as usize;
        // Kage dictation: the request from the wake sentence leads the live words.
        let mut committed = st.voice_prefix.lock().unwrap().clone();
        let mut commit_at = 0usize;
        let mut next = Instant::now() + LIVE_EVERY;
        loop {
            let now = Instant::now();
            if next > now {
                std::thread::sleep(next - now);
            }
            next = Instant::now() + LIVE_EVERY;
            let live = || st.session.load(Ordering::SeqCst) == session && st.recording.load(Ordering::SeqCst);
            if !live() {
                break;
            }
            if !st.engine_ready.load(Ordering::SeqCst) {
                continue;
            }
            let samples = match fake_mic() {
                Some(f) => {
                    let n = (st.started.lock().unwrap().elapsed().as_secs_f32() * rate as f32) as usize;
                    f[..n.min(f.len())].to_vec()
                }
                None => st.recorder.snapshot(),
            };
            if samples.len() <= commit_at {
                continue;
            }
            let open = &samples[commit_at..];
            let secs = open.len() as f32 / rate as f32;
            if secs < 0.6 || audio::rms(open) < 0.002 {
                continue; // too short or silent so far
            }
            // Open part too long: lock in everything up to the quietest moment
            // between 14 s and the end, so a word isn't cut in half.
            if secs > LIVE_WINDOW_SECONDS {
                let cut = audio::quietest_point(open, 14 * rate, open.len() - rate / 2);
                if let Ok(wav) = audio::wav_bytes(&open[..cut]) {
                    if let Ok(t) = engine::transcribe(engine::LIVE_PORT, &wav, &language, &prompt) {
                        if t.is_expected_language() && !t.text.is_empty() {
                            if !committed.is_empty() {
                                committed.push(' ');
                            }
                            committed.push_str(&t.text);
                        }
                        commit_at += cut;
                        eprintln!("[shadowstt] live: locked in {:.1} s", cut as f32 / rate as f32);
                    }
                }
                continue;
            }
            let Ok(wav) = audio::wav_bytes(open) else { continue };
            if let Ok(t) = engine::transcribe(engine::LIVE_PORT, &wav, &language, &prompt) {
                if t.is_expected_language() && live() {
                    let text = match (committed.is_empty(), t.text.is_empty()) {
                        (true, _) => t.text,
                        (false, true) => committed.clone(),
                        (false, false) => format!("{committed} {}", t.text),
                    };
                    let _ = app.emit("dictation://partial", Partial { text, paused: false });
                }
            }
        }
    });
    session
}

// ---------------------------------------------------------------- hotkey up: final text + paste

fn on_hotkey_up(app: &AppHandle) {
    let st = app.state::<AppState>();
    if !st.recording.swap(false, Ordering::SeqCst) {
        return;
    }
    let session = st.session.load(Ordering::SeqCst);
    let released_at = Instant::now();
    let cfg = current_settings(app);
    let language = cfg.whisper_language().to_string();
    let prompt = engine::dictation_prompt(&cfg.custom_words);
    let app = app.clone();
    std::thread::spawn(move || {
        let st = app.state::<AppState>();
        std::thread::sleep(TAIL);
        let mut samples = st.recorder.stop();
        if let Some(f) = fake_mic() {
            samples = f.clone();
        }
        let seconds = samples.len() as f32 / audio::TARGET_RATE as f32;
        eprintln!("[shadowstt] released: {seconds:.2} s recorded, loudness {:.4}", audio::rms(&samples));
        // Kage dictation: the request already said in the wake sentence ("Kage, fix the bug").
        let prefix = std::mem::take(&mut *st.voice_prefix.lock().unwrap());
        let fail = |msg: &str| {
            if !prefix.is_empty() {
                // Nothing usable came after it: paste just the request.
                return finish_text(&app, session, prefix.clone(), prefix.clone(), seconds, released_at, None);
            }
            eprintln!("[shadowstt] stopped: {msg}");
            emit_state(&app, StatePayload { state: "error", message: Some(msg.into()), ..Default::default() });
            hide_later(&app, session, Duration::from_millis(1600));
        };
        if seconds < 0.4 {
            return fail("Too short. Hold the keys while you talk.");
        }
        if audio::rms(&samples) < 0.002 {
            return fail("Didn't hear anything. Check your microphone.");
        }
        emit_state(&app, StatePayload { state: "finishing", seconds: Some(seconds), ..Default::default() });

        // Wait for the engine if it's still starting up (first seconds after launch).
        let wait_until = Instant::now() + Duration::from_secs(30);
        while !st.engine_ready.load(Ordering::SeqCst) && Instant::now() < wait_until {
            std::thread::sleep(Duration::from_millis(100));
        }

        let wav = match audio::wav_bytes(&samples) {
            Ok(w) => w,
            Err(e) => return fail(&e),
        };
        // Run the accurate model and the "was anything said?" check side by side.
        let gate = {
            let wav = wav.clone();
            let language = language.clone();
            std::thread::spawn(move || {
                let t0 = Instant::now();
                let r = engine::transcribe(engine::LIVE_PORT, &wav, &language, "");
                eprintln!("[shadowstt] speech check took {} ms", t0.elapsed().as_millis());
                r
            })
        };
        let t_final = Instant::now();
        let final_t = match engine::transcribe(engine::FINAL_PORT, &wav, &language, &prompt) {
            Ok(t) => t,
            // The engine may have stopped: start it again and retry once.
            Err(first) => {
                eprintln!("[shadowstt] final pass failed ({first}); restarting engine and retrying");
                emit_state(&app, StatePayload { state: "finishing", seconds: Some(seconds), message: Some("Restarting the speech engine…".into()), ..Default::default() });
                let restarted = st.engine.get().map(|e| e.ensure().is_ok()).unwrap_or(false);
                match restarted.then(|| engine::transcribe(engine::FINAL_PORT, &wav, &language, &prompt)) {
                    Some(Ok(t)) => t,
                    _ => return fail("The speech engine isn't responding. It's restarting; try again in a few seconds."),
                }
            }
        };
        let final_took = t_final.elapsed();
        eprintln!("[shadowstt] final pass took {} ms", final_took.as_millis());
        // On the GPU the final pass takes about 1/40 of the audio's length. Far slower means
        // the engine fell back to the CPU: restart it (after this paste).
        if final_took > Duration::from_secs_f32(3.0 + seconds * 0.2) {
            eprintln!("[shadowstt] final pass was slow; engine will restart");
            st.engine_slow.store(true, Ordering::SeqCst);
        }
        let heard_speech = gate.join().ok().and_then(|r| r.ok()).map(|t| !t.text.trim().is_empty()).unwrap_or(true);
        eprintln!("[shadowstt] language: {}, speech heard: {heard_speech}", final_t.language);
        if !heard_speech || !final_t.is_expected_language() {
            return fail("Didn't hear any speech.");
        }
        let raw = engine::fix_word_case(&final_t.text, &cfg.custom_words);
        eprintln!("[shadowstt] final text in {} ms: {raw}", released_at.elapsed().as_millis());
        let text = if cfg.keep_fillers { raw.clone() } else { engine::remove_fillers(&raw) };
        if text.is_empty() {
            return fail("Didn't catch any words.");
        }
        let (raw, text) = if prefix.is_empty() { (raw, text) } else { (format!("{prefix} {raw}"), format!("{prefix} {text}")) };
        finish_text(&app, session, raw, text, seconds, released_at, Some(wav));
    });
}

/// The end of every dictation: paste (unless closed with the X), press Enter if Kage should
/// send it, save to History, update the bar.
fn finish_text(app: &AppHandle, session: u64, raw: String, text: String, seconds: f32, released_at: Instant, wav: Option<Vec<u8>>) {
    let st = app.state::<AppState>();
    let cfg = current_settings(app);
    let final_ms = released_at.elapsed().as_millis() as u64;
    let by_voice = st.voice_session.load(Ordering::SeqCst);

    // Closed with the X while finishing: keep it in History, don't paste.
    let closed = st.cancelled.load(Ordering::SeqCst) == session && (wav.is_some() || st.bar_closed.load(Ordering::SeqCst));
    let (pasted, message) = if closed {
        (false, String::new())
    } else {
        let _ = app.emit("dictation://partial", Partial { text: raw.clone(), paused: false });
        let outcome = paste::paste(&text);
        let mut message = match &outcome {
            Ok(paste::Outcome::Pasted) => "Pasted".to_string(),
            Ok(paste::Outcome::CopiedOnly) => "Copied, press Ctrl+V".to_string(),
            Err(e) => format!("Couldn't paste: {e}. It's in History."),
        };
        let pasted = matches!(outcome, Ok(paste::Outcome::Pasted));
        if pasted && by_voice && cfg.kage_enter {
            std::thread::sleep(Duration::from_millis(120));
            intent::keys::tap(intent::keys::ENTER, 1);
            message = "Sent".into();
        }
        (pasted, message)
    };

    // Keep the audio and the text, so nothing is lost and we can test accuracy later.
    let now = chrono::Local::now();
    let wav_path = match &wav {
        Some(w) => {
            let p = data_dir(app).join("recordings").join(now.format("rec-%Y%m%d-%H%M%S.wav").to_string());
            let _ = std::fs::write(&p, w);
            p.to_string_lossy().into_owned()
        }
        None => String::new(),
    };
    let _ = history::push(
        &history_path(app),
        history::Entry {
            id: now.timestamp_millis(),
            time: now.format("%d %b, %H:%M").to_string(),
            text: text.clone(),
            raw,
            seconds,
            pasted,
            wav: wav_path,
            final_ms,
        },
    );
    let _ = app.emit("dictation://history-changed", ());
    if closed {
        return;
    }
    emit_state(app, StatePayload { state: "done", seconds: Some(seconds), message: Some(message), text: Some(text) });
    // Pasted: vanish right away (or, with "keep bar on screen", show "Pasted" briefly).
    // Otherwise stay briefly so the message can be read.
    let quick = pasted && !cfg.keep_bar;
    hide_later(app, session, if quick { Duration::ZERO } else { Duration::from_millis(1600) });
}

// ---------------------------------------------------------------- app setup

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        // Opening the app again (e.g. from the desktop shortcut) shows the running one.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.show();
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
        }))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    eprintln!("[shadowstt] shortcut event {:?} {:?}", shortcut, event.state());
                    let Some(st) = app.try_state::<AppState>() else { return };
                    if *st.hotkey.lock().unwrap() != Some(*shortcut) {
                        return;
                    }
                    let toggle = st.settings.lock().unwrap().mode == "toggle";
                    match (event.state(), toggle) {
                        (ShortcutState::Pressed, false) => on_hotkey_down(app),
                        (ShortcutState::Released, false) => on_hotkey_up(app),
                        (ShortcutState::Pressed, true) => {
                            {
                                let mut last = st.last_toggle.lock().unwrap();
                                if last.elapsed() < Duration::from_millis(300) {
                                    return;
                                }
                                *last = Instant::now();
                            }
                            if st.recording.load(Ordering::SeqCst) {
                                on_hotkey_up(app)
                            } else {
                                on_hotkey_down(app)
                            }
                        }
                        (ShortcutState::Released, true) => {}
                    }
                })
                .build(),
        )
        .setup(move |app| {
            migrate_from_old_name(app.handle());
            let cfg = settings::load(&settings_path(app.handle()));
            // Startup entry: refresh it so it points at this exe under the new name.
            if cfg.start_with_windows {
                let _ = settings::set_start_with_windows(true);
            }
            let handle = app.handle().clone();
            let recorder = audio::Recorder::spawn(cfg.mic.clone(), move |rms| {
                let _ = handle.emit_to("overlay", "dictation://level", rms);
                if rms > VOICE_LEVEL {
                    if let Some(st) = handle.try_state::<AppState>() {
                        *st.last_voice.lock().unwrap() = Instant::now();
                    }
                }
            });
            app.manage(AppState {
                recorder,
                engine: OnceLock::new(),
                engine_ready: AtomicBool::new(false),
                recording: AtomicBool::new(false),
                session: AtomicU64::new(0),
                cancelled: AtomicU64::new(0),
                started: Mutex::new(Instant::now()),
                settings: Mutex::new(cfg.clone()),
                hotkey: Mutex::new(None),
                hotkey_error: Mutex::new(None),
                last_toggle: Mutex::new(Instant::now()),
                bar_closed: AtomicBool::new(false),
                kage_item: Mutex::new(None),
                engine_slow: AtomicBool::new(false),
                kage_stamp: AtomicU64::new(0),
                voice_prefix: Mutex::new(String::new()),
                voice_session: AtomicBool::new(false),
                last_voice: Mutex::new(Instant::now()),
            });
            app.manage(handsfree::HandsFree::default());

            // The windows are made only now, after the app's state exists: a window that
            // loads fast could otherwise ask for settings before they're loaded (crash).
            for wc in app.config().app.windows.clone() {
                tauri::WebviewWindowBuilder::from_config(app.handle(), &wc)?.build()?;
            }

            // Start the two speech servers in the background; the window shows progress.
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                let st = handle.state::<AppState>();
                let status = match engine::Engine::start() {
                    Ok(e) => {
                        let _ = st.engine.set(e);
                        st.engine_ready.store(true, Ordering::SeqCst);
                        EngineStatus { ready: true, message: "Ready".into() }
                    }
                    Err(e) => EngineStatus { ready: false, message: e },
                };
                let _ = handle.emit("dictation://engine", status);

                // Watchdog: if a speech server stops (crash, killed, GPU reset after sleep),
                // start it again. Two failed checks in a row, so a busy server isn't mistaken.
                // Also restart it after the laptop wakes from sleep, or after a slow dictation:
                // both mean the servers may have lost the GPU and fallen back to the CPU (50x slower).
                let mut misses = 0;
                let mut last_tick = std::time::SystemTime::now();
                loop {
                    std::thread::sleep(Duration::from_secs(4));
                    let gap = last_tick.elapsed().unwrap_or_default();
                    last_tick = std::time::SystemTime::now();
                    let woke = gap > Duration::from_secs(30);
                    let slow = st.engine_slow.swap(false, Ordering::SeqCst);
                    let fresh = woke || slow;
                    if !fresh {
                        if engine::Engine::healthy() {
                            misses = 0;
                            continue;
                        }
                        misses += 1;
                        if misses < 2 {
                            continue;
                        }
                    }
                    misses = 0;
                    // Never pull the engine away in the middle of a dictation.
                    while st.recording.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(500));
                    }
                    eprintln!("[shadowstt] restarting speech engine (woke from sleep: {woke}, slow: {slow})");
                    st.engine_ready.store(false, Ordering::SeqCst);
                    let _ = handle.emit("dictation://engine", ());
                    let ok = match st.engine.get() {
                        Some(e) if fresh => e.restart().is_ok(),
                        Some(e) => e.ensure().is_ok(),
                        None => match engine::Engine::start() {
                            Ok(e) => st.engine.set(e).is_ok(),
                            Err(_) => false,
                        },
                    };
                    st.engine_ready.store(ok, Ordering::SeqCst);
                    let _ = handle.emit("dictation://engine", ());
                }
            });

            let open = MenuItem::with_id(app, "open", "Open ShadowSTT", true, None::<&str>)?;
            let kage = MenuItem::with_id(app, "kage", "Kage: off (click to listen)", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &kage, &quit])?;
            *app.state::<AppState>().kage_item.lock().unwrap() = Some(kage);
            TrayIconBuilder::with_id("tray")
                .icon(app.default_window_icon().unwrap().clone())
                .tooltip(format!("ShadowSTT: {}", pretty_hotkey(&cfg.hotkey)))
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, e| match e.id.as_ref() {
                    "open" => {
                        if let Some(w) = app.get_webview_window("main") {
                            let _ = w.show();
                            let _ = w.set_focus();
                        }
                    }
                    "kage" => {
                        let mut s = current_settings(app);
                        s.hands_free = !s.hands_free;
                        let _ = save_settings(app.clone(), s);
                    }
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, e| {
                    if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                        if let Some(w) = tray.app_handle().get_webview_window("main") {
                            let _ = w.show();
                            let _ = w.set_focus();
                        }
                    }
                })
                .build(app)?;

            if let Some(w) = app.get_webview_window("overlay") {
                // Clickable (for the X), but clicking never takes focus from the app you're typing in.
                #[cfg(windows)]
                if let Ok(hwnd) = w.hwnd() {
                    use windows_sys::Win32::UI::WindowsAndMessaging::{
                        GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_NOACTIVATE,
                    };
                    unsafe {
                        let h = hwnd.0 as _;
                        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
                        SetWindowLongPtrW(h, GWL_EXSTYLE, ex | WS_EX_NOACTIVATE as isize);
                    }
                }
                place_overlay(&w, &cfg.bar_position);
                if cfg.keep_bar {
                    show_overlay(&w);
                }
            }

            // The shortcut. If another app already owns it (Claude's desktop app uses
            // Ctrl+Alt+Space for its quick entry), use the first free one and say so.
            let handle = app.handle().clone();
            if let Err(first_error) = apply_hotkey(&handle, &cfg.hotkey) {
                let st = handle.state::<AppState>();
                let fallback = FALLBACK_HOTKEYS.iter().find(|h| **h != cfg.hotkey && apply_hotkey(&handle, h).is_ok());
                *st.hotkey_error.lock().unwrap() = Some(match fallback {
                    Some(h) => {
                        let mut s = st.settings.lock().unwrap();
                        s.hotkey = h.to_string();
                        let _ = settings::save(&settings_path(&handle), &s);
                        format!(
                            "{} is used by another app, so the shortcut is now {}. Change it in Settings.",
                            pretty_hotkey(&cfg.hotkey),
                            pretty_hotkey(h)
                        )
                    }
                    None => first_error,
                });
            }

            update_kage_tray(app.handle(), cfg.hands_free);
            handsfree::spawn(app.handle().clone());

            // Started with Windows: stay in the tray. Otherwise open the window.
            if !std::env::args().any(|a| a == "--hidden") {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.show();
                    let _ = w.set_focus();
                }
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "main" {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            list_history,
            clear_history,
            copy_text,
            engine_status,
            close_overlay,
            get_settings,
            save_settings,
            list_mics,
            pause_hotkey,
            quit_app,
            kage_recent,
            testlab::test_recorded,
            testlab::test_rec_start,
            testlab::test_rec_stop,
            testlab::test_rec_cancel,
            testlab::test_run
        ])
        .build(tauri::generate_context!())
        .expect("error while building the app");

    app.run(|app, event| {
        // Stop the speech servers when the app quits.
        if let RunEvent::Exit = event {
            if let Some(e) = app.state::<AppState>().engine.get() {
                e.stop();
            }
        }
    });
}
