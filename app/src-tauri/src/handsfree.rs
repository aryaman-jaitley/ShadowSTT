//! Hands-free listening for Kage, steps H1 and H2 (see docs/kage-hands-free.md).
//!
//! H1  Voice activity: a cheap loudness detector with an adaptive noise floor watches the
//!     always-open mic and cuts out each spoken sentence ("utterance"). Silence, fans and
//!     steady hum never leave this step.
//! H2  Name spotter: each utterance goes to the small Whisper model (on the GPU, with its
//!     own voice detector, which drops music and noise), with a hint that contains "Kage".
//!     The text is then checked for the name and its sound-alikes.
//!
//! H3  Wake judge (intent.rs): a small local language model decides TO Kage vs ABOUT Kage.
//! H4  Wake: the bar opens in Kage mode. If the sentence already holds a request
//!     ("Kage, mute"), it's done at once; if it's only a call ("Hey Kage"), Kage waits
//!     for the request. Afterwards Kage keeps listening for 8 s: no name needed.
//! H5  Fast lane (intent.rs): simple requests are done locally and offline.
//!
//! Nothing is pasted and nothing leaves the laptop.

use crate::{audio, engine, intent, AppState};
use serde::Serialize;
use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

/// The hint Whisper reads before the audio, so it spells the name "Kage".
pub const KAGE_PROMPT: &str = "Kage, what's up? Hey Kage. Okay Kage, thanks.";

const FRAME_MS: usize = 30;
const START_FRAMES: usize = 3; // 90 ms of voice starts an utterance
const END_SILENCE_MS: usize = 600; // this much quiet ends it
const PRE_PAD_MS: usize = 300; // audio kept from just before the voice started
const MAX_UTTERANCE_S: usize = 10;
const MIN_UTTERANCE_S: f32 = 0.4;
const MIN_LEVEL: f32 = 0.003; // never treat anything quieter than this as voice
const VOICE_OVER_FLOOR: f32 = 2.5; // voice = this many times louder than the room

#[derive(Serialize, Clone)]
pub struct Heard {
    pub time: String,
    pub text: String,
    /// The word that matched, as Whisper wrote it.
    pub word: Option<String>,
    /// "name" for a clear match, "sounds-like" for an ordinary word that sounds like it (e.g. "cage").
    pub kind: Option<&'static str>,
    pub seconds: f32,
    /// From the end of the sentence to the decision.
    pub decide_ms: u64,
    /// "woke", "follow-up", "not to Kage", or "" when the name wasn't heard.
    pub decision: String,
    /// What Kage did or said.
    pub reply: Option<String>,
}

#[derive(Serialize, Clone, Default)]
pub struct Stats {
    pub utterances: u64,
    pub noise: u64,
    pub hits: u64,
    pub woke: u64,
    pub avg_decide_ms: u64,
}

#[derive(Default)]
pub struct HandsFree {
    /// Last sentences heard, newest first. Kept in memory only, never saved.
    pub recent: Mutex<VecDeque<Heard>>,
    pub stats: Mutex<Stats>,
    /// Until when Kage listens without needing its name (after a wake or an answer).
    pub window_until: Mutex<Option<Instant>>,
    /// The sentence before, so the judge has context ("Who set the timer?" "Kage did.").
    pub previous: Mutex<String>,
}

/// How long Kage keeps listening for a follow-up without its name.
const CONVERSATION_WINDOW: Duration = Duration::from_secs(8);

// ------------------------------------------------------------------ H1: voice activity

struct Vad {
    frame: usize,
    buf: Vec<f32>,
    floor: f32,
    in_speech: bool,
    voiced_run: usize,
    quiet_run: usize,
    pre: VecDeque<f32>,
    utt: Vec<f32>,
    rate: usize,
}

impl Vad {
    fn new(rate: u32) -> Vad {
        let rate = rate as usize;
        Vad {
            frame: rate * FRAME_MS / 1000,
            buf: Vec::new(),
            floor: 0.01,
            in_speech: false,
            voiced_run: 0,
            quiet_run: 0,
            pre: VecDeque::new(),
            utt: Vec::new(),
            rate,
        }
    }

    /// Feed audio; returns utterances that just ended.
    fn feed(&mut self, samples: &[f32]) -> Vec<Vec<f32>> {
        let mut out = Vec::new();
        for &v in samples {
            self.buf.push(v);
            if self.buf.len() == self.frame {
                let f = std::mem::take(&mut self.buf);
                if let Some(u) = self.frame_in(&f) {
                    out.push(u);
                }
            }
        }
        out
    }

    fn frame_in(&mut self, f: &[f32]) -> Option<Vec<f32>> {
        let e = audio::rms(f);
        let threshold = (self.floor * VOICE_OVER_FLOOR).max(MIN_LEVEL);
        if !self.in_speech {
            // The room's noise floor: drops fast, rises slowly (so voices don't raise it).
            self.floor = if e < self.floor { e.max(0.0002) } else { self.floor + (e - self.floor) * 0.01 };
            self.pre.extend(f);
            let max_pre = self.rate * PRE_PAD_MS / 1000;
            while self.pre.len() > max_pre {
                self.pre.pop_front();
            }
            self.voiced_run = if e > threshold { self.voiced_run + 1 } else { 0 };
            if self.voiced_run >= START_FRAMES {
                self.in_speech = true;
                self.quiet_run = 0;
                self.utt = self.pre.drain(..).collect();
            }
            None
        } else {
            self.utt.extend_from_slice(f);
            // A little below the start threshold still counts as voice (soft word endings).
            self.quiet_run = if e > threshold * 0.7 { 0 } else { self.quiet_run + 1 };
            let ended = self.quiet_run * FRAME_MS >= END_SILENCE_MS;
            if ended || self.utt.len() >= self.rate * MAX_UTTERANCE_S {
                self.in_speech = false;
                self.voiced_run = 0;
                let u = std::mem::take(&mut self.utt);
                return (u.len() as f32 >= self.rate as f32 * MIN_UTTERANCE_S).then_some(u);
            }
            None
        }
    }
}

// ------------------------------------------------------------------ H2: name spotter

/// Lowercase letters only, accents dropped, "h" removed, repeated letters collapsed,
/// a leading "c" read as "k". "Kaage", "Kahge", "KAGE!" and "Kagé" all become "kage".
fn sound_key(word: &str) -> String {
    let mut s: String = word
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'á' | 'à' | 'â' | 'ä' | 'ā' => 'a',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            _ => c,
        })
        .filter(|c| c.is_ascii_alphabetic())
        .filter(|c| *c != 'h')
        .collect();
    if s.ends_with("s") && s.len() > 4 {
        s.pop(); // Kage's
    }
    let mut out = String::new();
    for c in s.chars() {
        if !out.ends_with(c) {
            out.push(c);
        }
    }
    if out.starts_with('c') {
        out.replace_range(0..1, "k");
    }
    out
}

/// Spellings of "kah-geh" after sound_key. Kept tight on purpose: "Kate", "cake" and
/// "kale" must not match.
const NAME_KEYS: &[&str] = &["kage", "kagey", "kagay", "kagi", "kagei", "kagge"];
const DEVANAGARI: &[&str] = &["कागे", "कागी", "कागय"];

/// Finds the name in a sentence. Returns the word as written and how sure the match is.
pub fn spot_name(text: &str) -> Option<(String, &'static str)> {
    for raw in text.split(|c: char| c.is_whitespace() || c == ',' || c == '.' || c == '?' || c == '!') {
        if raw.is_empty() {
            continue;
        }
        if DEVANAGARI.iter().any(|d| raw.contains(d)) {
            return Some((raw.to_string(), "name"));
        }
        let key = sound_key(raw);
        if NAME_KEYS.contains(&key.as_str()) {
            // "cage" is a real English word, so it's only a maybe; step H3 will decide.
            let kind = if raw.to_lowercase().starts_with('c') { "sounds-like" } else { "name" };
            return Some((raw.trim_matches(|c: char| !c.is_alphanumeric()).to_string(), kind));
        }
    }
    None
}

// ------------------------------------------------------------------ the listening loop

/// Test mode: SHADOWSTT_FAKE_LISTEN=<16 kHz wav> is "heard" in real time instead of the mic.
fn fake_listen() -> Option<Vec<f32>> {
    let path = std::env::var("SHADOWSTT_FAKE_LISTEN").ok()?;
    let mut r = hound::WavReader::open(path).ok()?;
    Some(r.samples::<i16>().filter_map(|s| s.ok()).map(|s| s as f32 / 32768.0).collect())
}

pub fn spawn(app: AppHandle) {
    std::thread::spawn(move || {
        let st = app.state::<AppState>();
        let fake = fake_listen();
        let mut fake_started: Option<Instant> = None;
        let mut fake_pos = 0usize;
        let mut pos = 0u64;
        let mut vad: Option<Vad> = None;
        let mut was_on = false;
        loop {
            std::thread::sleep(Duration::from_millis(100));
            let on = st.settings.lock().unwrap().hands_free;
            let busy = st.recording.load(Ordering::SeqCst) || !st.engine_ready.load(Ordering::SeqCst);
            if !on || busy {
                // Off, or you're dictating: skip everything heard meanwhile.
                vad = None;
                pos = st.recorder.read_since(u64::MAX).2;
                was_on = on;
                continue;
            }
            if !was_on {
                eprintln!("[kage] listening");
                was_on = true;
            }
            let (chunk, rate) = match &fake {
                Some(f) => {
                    let t0 = *fake_started.get_or_insert_with(Instant::now);
                    let upto = ((t0.elapsed().as_secs_f32() * 16000.0) as usize).min(f.len());
                    let c = f[fake_pos.min(upto)..upto].to_vec();
                    fake_pos = upto;
                    (c, audio::TARGET_RATE)
                }
                None => {
                    let (c, rate, end) = st.recorder.read_since(pos);
                    pos = end;
                    (c, rate)
                }
            };
            let v = match &mut vad {
                Some(v) if v.rate == rate as usize => v,
                _ => vad.insert(Vad::new(rate)),
            };
            for utt in v.feed(&chunk) {
                let ended = Instant::now();
                handle(&app, utt, rate, ended);
            }
        }
    });
}

fn handle(app: &AppHandle, utt: Vec<f32>, rate: u32, ended: Instant) {
    let st = app.state::<AppState>();
    let hf = app.state::<HandsFree>();
    let samples = audio::resample(&utt, rate, audio::TARGET_RATE);
    let seconds = samples.len() as f32 / audio::TARGET_RATE as f32;
    let Ok(wav) = audio::wav_bytes(&samples) else { return };
    let language = st.settings.lock().unwrap().whisper_language().to_string();
    let in_window = hf.window_until.lock().unwrap().map(|t| Instant::now() < t).unwrap_or(false);
    // In a conversation, use the big model: this sentence is a request, accuracy matters.
    let port = if in_window { engine::FINAL_PORT } else { engine::LIVE_PORT };
    let t = match engine::transcribe(port, &wav, &language, KAGE_PROMPT) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("[kage] speech engine error: {e}");
            return;
        }
    };
    if t.text.trim().is_empty() || !t.is_expected_language() {
        hf.stats.lock().unwrap().noise += 1;
        eprintln!("[kage] {seconds:.1} s of sound, no speech ({})", t.language);
        return;
    }
    let text = t.text.trim().to_string();
    let previous = std::mem::replace(&mut *hf.previous.lock().unwrap(), text.clone());
    let spot = spot_name(&text);

    // H3: name heard (outside a conversation) -> is the speaker talking TO Kage?
    let mut decision = String::new();
    let mut request: Option<String> = None;
    if spot.is_none() && in_window {
        decision = "follow-up".into();
        request = Some(text.clone());
    } else if spot.is_some() {
        match intent::judge(&previous, &text) {
            Ok((true, ms)) => {
                eprintln!("[kage] judge: TO Kage ({ms} ms)");
                decision = "woke".into();
                request = Some(strip_call(&text, &spot.as_ref().unwrap().0));
            }
            Ok((false, ms)) => {
                eprintln!("[kage] judge: not to Kage ({ms} ms)");
                decision = "not to Kage".into();
            }
            Err(e) => eprintln!("[kage] judge error: {e}"),
        }
    }

    // "Type for me" mode: waking starts a dictation of what you say next (pasted like the
    // shortcut). The rest of the wake sentence, if any, goes first.
    let dictate = st.settings.lock().unwrap().kage_mode != "agent";
    let mut reply = None;
    if dictate && decision == "woke" {
        let req = request.take().unwrap_or_default();
        // Keep the audio said while Kage was deciding, so your first words aren't lost.
        let backfill = ended.elapsed().as_secs_f32() + 0.3;
        crate::start_voice_dictation(app, req, backfill);
        reply = Some("(typing what you say)".to_string());
    } else if dictate {
        request = None; // no follow-up window in this mode
    }

    // H4 + H5: wake, and do the request if there is one.
    if let Some(req) = request {
        let call_only = req.split_whitespace().count() == 0;
        let action = if call_only { None } else { intent::parse_action(&req).ok() };
        eprintln!("[kage] request {req:?} -> {action:?}");
        let follow_up = decision == "follow-up";
        match action {
            // Just "Hey Kage": wake up and wait for the request.
            None => reply = Some("I'm listening…".to_string()),
            // Chatter during the follow-up window that isn't a request: ignore it quietly.
            Some(a) if follow_up && (a.name == "other" || a.name == "greeting") => {
                decision = "ignored (not a request)".into();
            }
            Some(a) => {
                let app2 = app.clone();
                reply = Some(intent::run(&a, move |msg| crate::show_kage(&app2, "Kage", &msg, 5000)).unwrap_or_else(|| {
                    "I can't do that yet. Soon I'll ask Claude for things like this.".to_string()
                }));
            }
        }
        if let Some(r) = &reply {
            *hf.window_until.lock().unwrap() = Some(Instant::now() + CONVERSATION_WINDOW);
            let label = if r.ends_with('…') { "Kage is listening" } else { "Kage" };
            crate::show_kage(app, label, r, if r.ends_with('…') { CONVERSATION_WINDOW.as_millis() as u64 } else { 4000 });
        }
    }

    let decide_ms = ended.elapsed().as_millis() as u64;
    let heard = Heard {
        time: chrono::Local::now().format("%H:%M:%S").to_string(),
        text: text.clone(),
        word: spot.as_ref().map(|s| s.0.clone()),
        kind: spot.as_ref().map(|s| s.1),
        seconds,
        decide_ms,
        decision: decision.clone(),
        reply: reply.clone(),
    };
    eprintln!("[kage] {seconds:.1} s, {decide_ms} ms, {decision:?}, reply {reply:?}: {text}");
    {
        let mut s = hf.stats.lock().unwrap();
        s.utterances += 1;
        s.avg_decide_ms = (s.avg_decide_ms * (s.utterances - 1) + decide_ms) / s.utterances;
        if spot.is_some() {
            s.hits += 1;
        }
        if decision == "woke" {
            s.woke += 1;
        }
    }
    {
        let mut r = hf.recent.lock().unwrap();
        r.push_front(heard);
        r.truncate(40);
    }
    let _ = app.emit("kage://heard", ());
}

/// "Okay Kage, mute." -> "mute."   "Hey Kage." -> ""   "What's the time, Kage?" -> "What's the time"
fn strip_call(text: &str, name: &str) -> String {
    const CALLS: &[&str] = &["hey", "hi", "ok", "okay", "alright", "yo", "arre", "accha", "haan", "hmm", "umm", "so", "and"];
    let words: Vec<&str> = text.split_whitespace().collect();
    let squash = |w: &str| w.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect::<String>();
    let name = squash(name);
    let kept: Vec<&str> = words.iter().copied().filter(|w| squash(w) != name).collect();
    let mut start = 0;
    while start < kept.len() && CALLS.contains(&squash(kept[start]).as_str()) {
        start += 1;
    }
    let rest = kept[start..].join(" ");
    let rest = rest.trim_matches(|c: char| c == ',' || c == '.' || c == ' ' || c == '!').to_string();
    // A bare "thanks" or "are you there?" stays as text: the fast lane calls it a greeting.
    rest
}

#[cfg(test)]
mod tests {
    use super::spot_name;

    #[test]
    fn spots_the_name() {
        for s in ["Kage, what's up?", "What's the weather, Kage?", "hey kaage", "Kahge can do that", "KAGE!", "Kagé", "Kage's idea", "कागे, टाइम क्या है?"] {
            assert!(spot_name(s).is_some(), "{s}");
        }
        assert_eq!(spot_name("the bird is in the cage").unwrap().1, "sounds-like");
    }

    #[test]
    fn strips_the_call() {
        use super::strip_call;
        assert_eq!(strip_call("Okay Kage, mute.", "Kage"), "mute");
        assert_eq!(strip_call("Hey Kage.", "Kage"), "");
        assert_eq!(strip_call("What's the weather, Kage?", "Kage"), "What's the weather");
        assert_eq!(strip_call("Kage yaar, volume kam kar do.", "Kage"), "yaar, volume kam kar do");
    }

    #[test]
    fn ignores_lookalikes() {
        for s in ["Kate said hi", "I baked a cake", "kale salad", "page two", "keg party", "go to the garage", "Kagan"] {
            assert!(spot_name(s).is_none(), "{s}");
        }
    }
}
