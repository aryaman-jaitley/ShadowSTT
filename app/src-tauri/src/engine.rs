//! The speech engine: two whisper.cpp servers running beside the app.
//! - live:  Whisper base, re-reads the recording every ~0.3 s for the live words
//! - final: Whisper large-v3-turbo, reads the whole recording once when you let go
//! Both keep their model loaded, so there is no load wait per request.

use std::process::{Child, Command};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const LIVE_PORT: u16 = 18081;
pub const FINAL_PORT: u16 = 18082;
/// Kage's small language model (llama.cpp server), see intent.rs.
pub const LLM_PORT: u16 = crate::intent::LLM_PORT;
pub const LLM_MODEL: &str = "qwen2.5-3b-instruct-q4_k_m.gguf";

/// A starting hint written with fillers in it, so Whisper is less likely to delete them.
pub const FILLER_PROMPT: &str = "Umm, so, uh, I was, hmm, thinking. Haan, matlab, uh, okay.";

/// The hint for dictation: fillers, plus your own words (names etc.) so Whisper spells them
/// your way. Whisper reads the hint as "text that came just before", so words in it are
/// much more likely to be written exactly like that.
pub fn dictation_prompt(words: &[String]) -> String {
    let words: Vec<&str> = words.iter().map(|w| w.trim()).filter(|w| !w.is_empty()).collect();
    if words.is_empty() {
        FILLER_PROMPT.to_string()
    } else {
        format!("{FILLER_PROMPT} {}.", words.join(", "))
    }
}

/// Writes your words exactly as you typed them in the list ("cekura" -> "Cekura").
pub fn fix_word_case(text: &str, words: &[String]) -> String {
    let mut out = Vec::new();
    for token in text.split(' ') {
        let core: String = token.chars().filter(|c| c.is_alphanumeric()).collect();
        let fixed = words.iter().map(|w| w.trim()).find(|w| !w.is_empty() && !w.contains(' ') && w.eq_ignore_ascii_case(&core));
        out.push(match fixed {
            Some(w) => token.replacen(core.as_str(), w, 1),
            None => token.to_string(),
        });
    }
    out.join(" ")
}

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

pub struct Engine {
    children: Mutex<Vec<Child>>,
}

impl Engine {
    pub fn start() -> Result<Engine, String> {
        let e = Engine { children: Mutex::new(Vec::new()) };
        // Start fresh: servers left from an earlier run may have lost the GPU while the
        // laptop slept, and would then run 50x slower on the CPU.
        e.restart()?;
        Ok(e)
    }

    /// True if both servers answer.
    pub fn healthy() -> bool {
        is_up(LIVE_PORT) && is_up(FINAL_PORT) && is_up(LLM_PORT)
    }

    /// Starts whichever server isn't running (first launch, or after one died) and waits
    /// until both answer.
    pub fn ensure(&self) -> Result<(), String> {
        let exe = format!("{ROOT}/engine/cuda/Release/whisper-server.exe");
        let models = format!("{ROOT}/models");
        let vad = format!("{models}/ggml-silero-v5.1.2.bin");
        // The live server uses voice detection, so silence never turns into made-up words
        // and it doubles as the "was anything said?" check. The final server doesn't:
        // in testing, voice detection cut off the last word of real recordings.
        let llama = format!("{ROOT}/engine/llama/llama-server.exe");
        let llm = format!("{models}/{LLM_MODEL}");
        let live_model = format!("{models}/ggml-base-q8_0.bin");
        let final_model = format!("{models}/ggml-large-v3-turbo-q5_0.bin");
        let servers: [(u16, &str, Vec<&str>); 3] = [
            (LIVE_PORT, &exe, vec!["-m", &live_model, "-l", "auto", "-nt", "--vad", "-vm", &vad, "-vp", "200"]),
            (FINAL_PORT, &exe, vec!["-m", &final_model, "-l", "auto", "-nt"]),
            // All layers on the GPU, a short context (one sentence at a time), one request at a time.
            (LLM_PORT, &llama, vec!["-m", &llm, "-ngl", "99", "-c", "2048", "-np", "1"]),
        ];
        let mut children = self.children.lock().unwrap();
        // Forget servers that have exited.
        children.retain_mut(|c| matches!(c.try_wait(), Ok(None)));
        for (port, program, args) in servers {
            if is_up(port) {
                continue; // already running (maybe from an earlier run); reuse it
            }
            let mut cmd = Command::new(program);
            cmd.args(&args).args(["--port", &port.to_string()]);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: no console pops up
            }
            eprintln!("[shadowstt] starting speech server on port {port}");
            children.push(cmd.spawn().map_err(|e| format!("Could not start the speech engine: {e}"))?);
        }
        drop(children);
        let deadline = Instant::now() + Duration::from_secs(60);
        while !Engine::healthy() {
            if Instant::now() > deadline {
                return Err("The speech engine took too long to start".into());
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        Ok(())
    }

    /// Stops every speech server (ours or left over from an earlier run) and starts fresh ones.
    /// Used when the servers lost the GPU (after sleep or a driver reset) and became slow.
    pub fn restart(&self) -> Result<(), String> {
        self.stop();
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let _ = Command::new("taskkill")
                .args(["/IM", "whisper-server.exe", "/IM", "llama-server.exe", "/F"])
                .creation_flags(0x0800_0000)
                .output();
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while (is_up(LIVE_PORT) || is_up(FINAL_PORT) || is_up(LLM_PORT)) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(200));
        }
        self.ensure()
    }

    pub fn stop(&self) {
        for c in self.children.lock().unwrap().iter_mut() {
            let _ = c.kill();
        }
    }
}

fn is_up(port: u16) -> bool {
    // llama-server answers /health with 200 only once its model is loaded.
    let path = if port == LLM_PORT { "/health" } else { "/" };
    ureq::get(&format!("http://127.0.0.1:{port}{path}")).timeout(Duration::from_millis(1500)).call().is_ok()
}

pub struct Transcript {
    pub text: String,
    /// Whisper's name for the language it heard, e.g. "english", "hindi".
    pub language: String,
}

impl Transcript {
    /// Whisper turns background noise into confident text in random languages
    /// (we saw Icelandic). Anything outside the languages you speak counts as noise.
    pub fn is_expected_language(&self) -> bool {
        matches!(self.language.as_str(), "english" | "hindi" | "urdu" | "")
    }
}

/// Sends 16 kHz WAV bytes to one of the servers and returns the text and detected language.
pub fn transcribe(port: u16, wav: &[u8], language: &str, prompt: &str) -> Result<Transcript, String> {
    let boundary = "----dictation7d1a9f";
    let mut body = Vec::with_capacity(wav.len() + 1024);
    let field = |body: &mut Vec<u8>, name: &str, value: &str| {
        body.extend_from_slice(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").as_bytes(),
        );
    };
    field(&mut body, "response_format", "verbose_json");
    field(&mut body, "language", language);
    field(&mut body, "temperature", "0");
    if !prompt.is_empty() {
        field(&mut body, "prompt", prompt);
    }
    body.extend_from_slice(
        format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.wav\"\r\nContent-Type: audio/wav\r\n\r\n")
            .as_bytes(),
    );
    body.extend_from_slice(wav);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    let resp = ureq::post(&format!("http://127.0.0.1:{port}/inference"))
        .set("Content-Type", &format!("multipart/form-data; boundary={boundary}"))
        .timeout(Duration::from_secs(60))
        .send_bytes(&body)
        .map_err(|e| format!("Speech engine error: {e}"))?;
    let v: serde_json::Value = resp.into_json().map_err(|e| e.to_string())?;
    let text = v.get("text").and_then(|t| t.as_str()).unwrap_or("");
    let language = v.get("language").and_then(|t| t.as_str()).unwrap_or("").to_lowercase();
    Ok(Transcript { text: strip_noise_tags(text), language })
}

/// Removes things like [BLANK_AUDIO], (music), [Music] that Whisper writes for non-speech.
fn strip_noise_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut depth = 0;
    for ch in text.chars() {
        match ch {
            '[' | '(' => depth += 1,
            ']' | ')' if depth > 0 => depth -= 1,
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Hesitation sounds removed from the pasted text when "keep fillers" is off.
/// "haan" and "matlab" are only dimmed in the live view: they often carry meaning.
const REMOVABLE: &[&str] = &["um", "umm", "ummm", "uh", "uhh", "uhm", "hmm", "hm", "mm", "er", "erm", "ah"];

pub fn remove_fillers(text: &str) -> String {
    let kept: Vec<&str> = text
        .split_whitespace()
        .filter(|w| {
            let core: String = w.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
            !REMOVABLE.contains(&core.as_str())
        })
        .collect();
    let mut s = kept.join(" ");
    // Tidy what removal can leave behind: ", ," / leading comma / lowercase start.
    while s.contains(", ,") {
        s = s.replace(", ,", ",");
    }
    let s = s.trim_start_matches([',', ' ']).to_string();
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}
