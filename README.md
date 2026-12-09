# ShadowSTT

Local speech-to-text for Windows, with a hands-free voice agent called **Kage** ("shadow" in Japanese, said "kah-geh").

Press a shortcut, or just say **"Hey Kage"**, then talk in English, Hindi or Hinglish. The text appears wherever your cursor is: Slack, VS Code, Claude Code, email. Everything runs offline on your own GPU.

> Status: working prototype (v0.1), used daily. See [What's built](#whats-built) and [Roadmap](#roadmap).

## What's built

**Dictation**
- Global shortcut, either hold-to-talk or press on / press off
- Glass bar that shows your words live as you speak, with fillers ("umm", "haan") dimmed. No length limit.
- A larger model writes the final text, which is pasted into the active app. Your clipboard is put back afterwards.
- History, settings (shortcut, language, mic, bar position, filler handling) and an option to start with Windows
- Self-healing: if the speech engine loses the GPU after sleep and slows down, it restarts on its own

**Kage, hands-free, with no fixed wake phrase.** Kage wakes when you talk *to* it, not *about* it:

| You say | Kage |
|---|---|
| "Kage, what's the time?" / "What's the weather, Kage?" / "Hey Kage" | wakes |
| "Ya, Kage can do that" (said to a friend) / "I named it Kage" / "the bird is in its cage" | stays asleep |

Each step runs only when the step before it fires:

```
mic ─► voice detection ─► speech-to-text ─► "Kage" in it? ─► intent judge (local LLM) ─► act
       (always on, ~0%     (Whisper base,     (sound-alike     "is the speaker talking       │
        CPU)                with a name hint)  matcher)         TO Kage, or ABOUT it?")       ▼
                                                                          Type for me  or  Assistant
```

- **Type for me:** "Hey Kage …" starts a hands-free dictation and pastes the text when you pause. It can also press Enter for you, e.g. to send a message to Claude.
- **Assistant:** simple offline actions: time, date, volume, media keys, timers, and opening apps or folders.

## Measured results

All numbers come from this repo's test scripts on an RTX 4070 laptop GPU.

| What | Result |
|---|---|
| End of speech → text pasted (11 s clip) | **0.85 s**, word for word |
| 48 s dictation → pasted, with Kage listening | **1.3 s** |
| Kage intent judge, 80 hand-labelled English and Hinglish sentences | **92%** accuracy; 0/40 real calls missed, 6/40 false wakes |
| Time per judge decision | ~0.1 s |
| CPU while Kage listens | ~0.01% |

**Choosing the judge model** (same 80 sentences; script: `bench/kage/judge_eval.py`):

| Model (Q4_K_M, llama.cpp) | Prompt | Accuracy | Missed calls | False wakes |
|---|---|---|---|---|
| Qwen2.5-0.5B | yes/no | 50% | 0/40 | 40/40 |
| Qwen2.5-1.5B | yes/no | 79% | 8/40 | 9/40 |
| Qwen2.5-3B | yes/no | 90% | 5/40 | 3/40 |
| **Qwen2.5-3B** | **"what role does the name play?"** | **92%** | **0/40** | **6/40** |

Two more findings:
- **The name hint matters.** Without it, Whisper spelled "Kage" 5 different wrong ways. With the hint it got the name right 5 out of 5 times, and invented 0 names in clips without it.
- **A silent failure, found and fixed.** After sleep, the speech servers lost the GPU and ran about 50 times slower (57 s pastes). The app now detects this and restarts them.

Caveat: the judge prompt was tuned while looking at this test set, so 92% is optimistic. A held-out set of real recordings is next.

## Tech stack

- **App:** Tauri 2, with a Rust core (mic, hotkey, paste, engine control) and a React + TypeScript UI
- **Speech-to-text:** [whisper.cpp](https://github.com/ggml-org/whisper.cpp) on CUDA. Whisper base for live words and the Kage listener, large-v3-turbo for final text, and Silero VAD.
- **Intent judge and actions:** Qwen2.5-3B-Instruct via [llama.cpp](https://github.com/ggml-org/llama.cpp)'s server, with JSON-schema constrained output
- **Windows:** SendInput for pasting and media keys; Start-menu shortcuts for "open app"

## Setup (Windows, NVIDIA GPU)

The models and engine binaries (~8 GB) are not in the repo. Download them into these folders:

| Put in | What | From |
|---|---|---|
| `engine/cuda/Release/` | whisper.cpp Windows CUDA 12.4 build (`whisper-server.exe` and its DLLs) | whisper.cpp releases |
| `engine/llama/` | llama.cpp `bin-win-cuda-12.4-x64` zip plus the matching `cudart` zip (`llama-server.exe`) | llama.cpp releases |
| `models/` | `ggml-base-q8_0.bin`, `ggml-large-v3-turbo-q5_0.bin` | huggingface.co/ggerganov/whisper.cpp |
| `models/` | `ggml-silero-v5.1.2.bin` | huggingface.co/ggml-org/whisper-vad |
| `models/` | `qwen2.5-3b-instruct-q4_k_m.gguf` | huggingface.co/Qwen/Qwen2.5-3B-Instruct-GGUF |

Then, with Rust and Node installed:

```powershell
cd app
npm install
npx tauri build --no-bundle     # -> app/src-tauri/target/release/shadowstt.exe
# or, for live reload while developing:
powershell -ExecutionPolicy Bypass -File ..\run.ps1
```

## Testing

- **Test mode:** with `SHADOWSTT_FAKE_MIC=<16 kHz wav>` the app reads that file instead of the mic, through exactly the same code. `SHADOWSTT_FAKE_LISTEN` does the same for Kage.
- **Paste lock:** `SHADOWSTT_PASTE_ONLY_INTO=<window title>` makes test runs paste only into their own test box.
- **Scripts:**
  - `bench/e2e-test.ps1`: end-to-end paste test
  - `bench/close-test.ps1`: the bar's close button
  - `bench/kage/judge_eval.py`: judge accuracy
  - `cargo test`: name spotter and request parsing

## Project layout

```
app/src-tauri/src/   Rust core: audio.rs, engine.rs, paste.rs, handsfree.rs (Kage), intent.rs (judge + actions), lib.rs
app/src-tauri/src/prompts/   the judge and action prompts (shared with the eval script)
app/src/             React screens: overlay bar, History, Kage tab, Settings
bench/               test audio, labelled sentences, eval scripts
docs/                kage-hands-free.md: design and results
```

## Roadmap

- Word error rate for English vs Hinglish, measured on real recordings
- Personal vocabulary (names), learned from your corrections
- Faster wake (now 1.1–1.5 s, goal 0.7 s)
- Agent lane: multi-step tasks sent to Claude with safe tools and confirmation
- Animated pet (dog or cat) that sleeps and wakes with Kage
- Full evaluation layer: false wakes per hour, latency per stage, real-voice test sets

## Credits

The press, speak, release and paste flow was inspired by [Handy](https://github.com/cjpais/Handy) (MIT). Speech: whisper.cpp (MIT) and OpenAI Whisper (MIT). LLM runtime: llama.cpp (MIT). Model: Qwen2.5 (Qwen license).
