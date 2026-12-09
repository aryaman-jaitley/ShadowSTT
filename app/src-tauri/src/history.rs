//! The last 50 dictations, saved as one JSON file, so nothing you said is lost.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const MAX: usize = 50;

#[derive(Serialize, Deserialize, Clone)]
pub struct Entry {
    pub id: i64,
    pub time: String,
    pub text: String,
    /// What Whisper heard, fillers included.
    pub raw: String,
    pub seconds: f32,
    pub pasted: bool,
    pub wav: String,
    /// Milliseconds from letting go of the key to the text being ready.
    pub final_ms: u64,
}

pub fn load(path: &PathBuf) -> Vec<Entry> {
    std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

pub fn push(path: &PathBuf, entry: Entry) -> Result<(), String> {
    let mut all = load(path);
    all.insert(0, entry);
    all.truncate(MAX);
    save(path, &all)
}

pub fn save(path: &PathBuf, all: &[Entry]) -> Result<(), String> {
    let json = serde_json::to_string_pretty(all).map_err(|e| e.to_string())?;
    std::fs::write(path, json).map_err(|e| e.to_string())
}
