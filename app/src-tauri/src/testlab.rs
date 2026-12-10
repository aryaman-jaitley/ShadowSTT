//! Test Lab: you read lines aloud, ShadowSTT scores itself on your real voice.
//!
//! Two test sets, saved in %APPDATA%\com.shadowstt.app\tests\<set>\ as one WAV per line
//! plus manifest.json (the line's text and label):
//! - "kage": lines said TO Kage, ABOUT Kage, or without the name. Scores the wake decision.
//! - "typing": lines to dictate. Scores word error rate (WER) by language and names spelled right.
//! Recordings go through exactly the same code as the live app (same servers, prompts, judge).

use crate::{audio, engine, handsfree, intent, AppState};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Instant;
use tauri::{AppHandle, Manager};

#[derive(Serialize, Deserialize, Clone)]
pub struct Line {
    pub id: String,
    pub text: String,
    /// kage: "to" | "about" | "none".  typing: "en" | "hinglish" | "fillers" | "names".
    pub label: String,
}

#[derive(Serialize, Clone)]
pub struct LineResult {
    pub id: String,
    pub text: String,
    pub label: String,
    pub heard: String,
    pub ok: bool,
    /// typing: word errors / reference words for this line.
    pub errors: usize,
    pub words: usize,
    pub ms: u64,
    pub note: String,
}

#[derive(Serialize, Clone, Default)]
pub struct Summary {
    pub lines: usize,
    /// kage
    pub accuracy: f32,
    pub missed: usize,
    pub calls: usize,
    pub false_wakes: usize,
    pub not_calls: usize,
    pub name_heard: usize,
    pub name_lines: usize,
    /// typing: WER per group, e.g. [("en", 0.04), ("hinglish", 0.21)]
    pub wer: Vec<(String, f32)>,
    pub names_right: usize,
    pub names_total: usize,
    pub avg_ms: u64,
}

fn dir(app: &AppHandle, set: &str) -> PathBuf {
    let d = app.path().app_data_dir().expect("data dir").join("tests").join(set);
    let _ = std::fs::create_dir_all(&d);
    d
}

fn manifest(app: &AppHandle, set: &str) -> Vec<Line> {
    std::fs::read_to_string(dir(app, set).join("manifest.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

#[tauri::command]
pub fn test_recorded(app: AppHandle, set: String) -> Vec<String> {
    manifest(&app, &set).into_iter().map(|l| l.id).collect()
}

#[tauri::command]
pub fn test_rec_start(app: AppHandle) -> Result<(), String> {
    let st = app.state::<AppState>();
    if st.recording.swap(true, Ordering::SeqCst) {
        return Err("Busy: a dictation is running".into());
    }
    st.recorder.start_with_backfill(0.0);
    Ok(())
}

#[tauri::command]
pub fn test_rec_stop(app: AppHandle, set: String, line: Line) -> Result<f32, String> {
    let st = app.state::<AppState>();
    std::thread::sleep(std::time::Duration::from_millis(150)); // keep the last syllable
    let samples = st.recorder.stop();
    st.recording.store(false, Ordering::SeqCst);
    let seconds = samples.len() as f32 / audio::TARGET_RATE as f32;
    if seconds < 0.5 {
        return Err("Too short, try again".into());
    }
    std::fs::write(dir(&app, &set).join(format!("{}.wav", line.id)), audio::wav_bytes(&samples)?).map_err(|e| e.to_string())?;
    let mut m = manifest(&app, &set);
    m.retain(|l| l.id != line.id);
    m.push(line);
    let json = serde_json::to_string_pretty(&m).map_err(|e| e.to_string())?;
    std::fs::write(dir(&app, &set).join("manifest.json"), json).map_err(|e| e.to_string())?;
    Ok(seconds)
}

#[tauri::command]
pub fn test_rec_cancel(app: AppHandle) {
    let st = app.state::<AppState>();
    let _ = st.recorder.stop();
    st.recording.store(false, Ordering::SeqCst);
}

/// Runs a whole set. Slow work, so it runs off the UI thread (async command).
#[tauri::command]
pub async fn test_run(app: AppHandle, set: String) -> Result<(Vec<LineResult>, Summary), String> {
    let lines = manifest(&app, &set);
    if lines.is_empty() {
        return Err("Record some lines first".into());
    }
    let cfg = app.state::<AppState>().settings.lock().unwrap().clone();
    let language = cfg.whisper_language().to_string();
    let mut results = Vec::new();
    for l in &lines {
        let Ok(bytes) = std::fs::read(dir(&app, &set).join(format!("{}.wav", l.id))) else { continue };
        let t0 = Instant::now();
        let r = if set == "kage" { kage_line(l, &bytes, &language) } else { typing_line(l, &bytes, &language, &cfg.custom_words) };
        let mut r = r?;
        r.ms = t0.elapsed().as_millis() as u64;
        results.push(r);
    }
    let summary = if set == "kage" { kage_summary(&results) } else { typing_summary(&results, &cfg.custom_words) };
    Ok((results, summary))
}

fn kage_line(l: &Line, wav: &[u8], language: &str) -> Result<LineResult, String> {
    let t = engine::transcribe(engine::LIVE_PORT, wav, language, handsfree::KAGE_PROMPT)?;
    let heard = t.text.trim().to_string();
    let spot = handsfree::spot_name(&heard);
    let (woke, note) = match &spot {
        None => (false, "name not heard".to_string()),
        Some(_) => match intent::judge("", &heard) {
            Ok((w, _)) => (w, if w { "woke".into() } else { "judge: not to Kage".into() }),
            Err(e) => (false, e),
        },
    };
    let want = l.label == "to";
    Ok(LineResult {
        id: l.id.clone(),
        text: l.text.clone(),
        label: l.label.clone(),
        heard,
        ok: woke == want,
        errors: (spot.is_some()) as usize, // reused: 1 = name was heard
        words: 0,
        ms: 0,
        note,
    })
}

fn kage_summary(r: &[LineResult]) -> Summary {
    let calls = r.iter().filter(|x| x.label == "to").count();
    let not_calls = r.len() - calls;
    let missed = r.iter().filter(|x| x.label == "to" && !x.ok).count();
    let false_wakes = r.iter().filter(|x| x.label != "to" && !x.ok).count();
    let name_lines: Vec<_> = r.iter().filter(|x| x.label != "none").collect();
    Summary {
        lines: r.len(),
        accuracy: r.iter().filter(|x| x.ok).count() as f32 / r.len().max(1) as f32,
        missed,
        calls,
        false_wakes,
        not_calls,
        name_heard: name_lines.iter().filter(|x| x.errors == 1).count(),
        name_lines: name_lines.len(),
        avg_ms: r.iter().map(|x| x.ms).sum::<u64>() / r.len().max(1) as u64,
        ..Default::default()
    }
}

fn typing_line(l: &Line, wav: &[u8], language: &str, words: &[String]) -> Result<LineResult, String> {
    let t = engine::transcribe(engine::FINAL_PORT, wav, language, &engine::dictation_prompt(words))?;
    let heard = engine::fix_word_case(t.text.trim(), words);
    let reference = norm_words(&l.text);
    let hypothesis = norm_words(&heard);
    let errors = edit_distance(&reference, &hypothesis);
    Ok(LineResult {
        id: l.id.clone(),
        text: l.text.clone(),
        label: l.label.clone(),
        heard,
        ok: errors == 0,
        errors,
        words: reference.len(),
        ms: 0,
        note: String::new(),
    })
}

fn typing_summary(r: &[LineResult], words: &[String]) -> Summary {
    let mut groups: Vec<String> = r.iter().map(|x| x.label.clone()).collect();
    groups.sort();
    groups.dedup();
    let mut wer: Vec<(String, f32)> = groups
        .iter()
        .map(|g| {
            let (e, n) = r.iter().filter(|x| &x.label == g).fold((0, 0), |a, x| (a.0 + x.errors, a.1 + x.words));
            (g.clone(), e as f32 / n.max(1) as f32)
        })
        .collect();
    let (e, n) = r.iter().fold((0, 0), |a, x| (a.0 + x.errors, a.1 + x.words));
    wer.insert(0, ("all".into(), e as f32 / n.max(1) as f32));
    // Names: every capitalised word in a line that's also in your words list, or any word
    // from the list that appears in the line. Right = written exactly like that.
    let (mut right, mut total) = (0, 0);
    for x in r {
        for w in words.iter().map(|w| w.trim()).filter(|w| !w.is_empty()) {
            if x.text.to_lowercase().contains(&w.to_lowercase()) {
                total += 1;
                if x.heard.contains(w) {
                    right += 1;
                }
            }
        }
    }
    Summary {
        lines: r.len(),
        wer,
        names_right: right,
        names_total: total,
        avg_ms: r.iter().map(|x| x.ms).sum::<u64>() / r.len().max(1) as u64,
        ..Default::default()
    }
}

/// Words for comparing: Devanagari written in Roman letters, lowercase, no punctuation,
/// fillers kept (they're part of what you said), digits spelled the way people read them.
pub fn norm_words(text: &str) -> Vec<String> {
    let roman = romanize(text).to_lowercase();
    roman
        .split(|c: char| c.is_whitespace() || c == '-' || c == '/')
        .map(|w| w.chars().filter(|c| c.is_alphanumeric() || *c == '\'').collect::<String>())
        .map(|w| w.replace('\'', ""))
        .filter(|w| !w.is_empty())
        .collect()
}

/// Word-level edit distance: substitutions + insertions + deletions.
pub fn edit_distance(a: &[String], b: &[String]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        prev = cur;
    }
    prev[b.len()]
}

/// Rough Devanagari -> Roman, the way Hinglish is usually typed ("क्या है" -> "kya hai").
/// Not perfect; good enough to compare Whisper's Hindi output with Roman reference lines.
pub fn romanize(text: &str) -> String {
    fn cons(c: char) -> Option<&'static str> {
        Some(match c {
            'क' => "k", 'ख' => "kh", 'ग' => "g", 'घ' => "gh", 'ङ' => "n", 'च' => "ch", 'छ' => "chh", 'ज' => "j",
            'झ' => "jh", 'ञ' => "n", 'ट' => "t", 'ठ' => "th", 'ड' => "d", 'ढ' => "dh", 'ण' => "n", 'त' => "t",
            'थ' => "th", 'द' => "d", 'ध' => "dh", 'न' => "n", 'प' => "p", 'फ' => "ph", 'ब' => "b", 'भ' => "bh",
            'म' => "m", 'य' => "y", 'र' => "r", 'ल' => "l", 'व' => "v", 'श' => "sh", 'ष' => "sh", 'स' => "s",
            'ह' => "h",
            _ => return None,
        })
    }
    fn vowel(c: char) -> Option<&'static str> {
        Some(match c {
            'अ' => "a", 'आ' => "aa", 'इ' => "i", 'ई' => "ee", 'उ' => "u", 'ऊ' => "oo", 'ए' => "e", 'ऐ' => "ai",
            'ओ' => "o", 'औ' => "au", 'ऋ' => "ri", _ => return None,
        })
    }
    fn matra(c: char) -> Option<&'static str> {
        Some(match c {
            'ा' => "aa", 'ि' => "i", 'ी' => "ee", 'ु' => "u", 'ू' => "oo", 'े' => "e", 'ै' => "ai", 'ो' => "o",
            'ौ' => "au", 'ृ' => "ri", _ => return None,
        })
    }
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if let Some(k) = cons(c) {
            out.push_str(k);
            let next = chars.get(i + 1).copied();
            match next {
                Some('्') => i += 1, // no vowel
                Some(n) if matra(n).is_some() => {
                    out.push_str(matra(n).unwrap());
                    i += 1;
                }
                // Inherent "a", dropped at the end of a word (as spoken in Hindi).
                Some(n) if cons(n).is_some() || n == 'ं' || n == 'ँ' => out.push('a'),
                _ => {}
            }
        } else if let Some(v) = vowel(c) {
            out.push_str(v);
        } else if let Some(m) = matra(c) {
            out.push_str(m);
        } else if c == 'ं' || c == 'ँ' {
            out.push('n');
        } else if c == 'ः' || c == '़' {
        } else if c == '।' {
            out.push('.');
        } else {
            out.push(c);
        }
        i += 1;
    }
    // Common spellings people actually type.
    out.replace("aa ", "a ").replace("ee ", "i ").replace("hai.", "hai").replace("kyaa", "kya")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wer_basics() {
        let a = norm_words("Hi Priya, thanks for the call.");
        let b = norm_words("hi priya thanks for call");
        assert_eq!(edit_distance(&a, &b), 1);
    }
    #[test]
    fn romanizes_hindi() {
        assert_eq!(norm_words("क्या है"), vec!["kya", "hai"]);
        assert_eq!(norm_words("मुझे"), vec!["mujhe"]);
    }
}

/// Runs the scorers on the synthetic clips against the running servers.
/// `cargo test --lib live_scoring -- --ignored --nocapture` (needs the app's servers up).
#[cfg(test)]
mod live {
    use super::*;
    #[test]
    #[ignore]
    fn live_scoring() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../bench");
        let kage = [("s0", "to", "Kaagay, what's the time?"), ("s3", "about", "Ya, Kaagay can do that for you."), ("s5", "none", "The bird is sitting in its cage."), ("s7", "to", "Okay Kaagay, set a timer.")];
        let mut rs = Vec::new();
        for (f, label, text) in kage {
            let wav = std::fs::read(format!("{root}/kage/{f}.wav")).unwrap();
            let l = Line { id: f.into(), text: text.into(), label: label.into() };
            let r = kage_line(&l, &wav, "auto").unwrap();
            println!("kage {f} {label}: ok={} heard={:?} note={}", r.ok, r.heard, r.note);
            rs.push(r);
        }
        let s = kage_summary(&rs);
        println!("kage summary: accuracy {:.0}% missed {}/{} false {}/{}", s.accuracy * 100.0, s.missed, s.calls, s.false_wakes, s.not_calls);
        let wav = std::fs::read(format!("{root}/test-en.wav")).unwrap();
        let l = Line { id: "t".into(), label: "en".into(), text: "Hi Priya, thanks for the call today. I think we can ship the dictation app on Friday, after the review. Let me know if the overlay looks good on your screen.".into() };
        let words = vec!["Kage".to_string(), "Priya".to_string()];
        let r = typing_line(&l, &wav, "auto", &words).unwrap();
        let s = typing_summary(&[r.clone()], &words);
        println!("typing: {} errors of {} words, heard {:?}; WER {:?}; names {}/{}", r.errors, r.words, r.heard, s.wer, s.names_right, s.names_total);
    }
}
