# Model timings, session 1 (3 Dec 2026)

Laptop: RTX 4070 Laptop GPU (8 GB), i9-14900HX, 32 GB RAM. whisper.cpp b5907, CUDA 12.4 build.
Test clip: test-en.wav, 11.4 s, English, Windows built-in voice (clean, synthetic; not a real mic).

| Model | File size | Load (once) | Transcribe 11.4 s | Text correct |
|---|---|---|---|---|
| Whisper base q8_0 | 82 MB | 193 ms | ~400 ms | yes, word for word |
| Whisper large-v3-turbo q5_0 | 574 MB | 689 ms | ~556 ms | yes, word for word |

Transcribe = total time minus load time, from whisper_print_timings.
Not yet measured: real mic audio, Hindi/Hinglish, fillers, GPU busy with a game.
Note: this whisper.cpp release also ships parakeet-cli.exe, worth a look for an English-only mode later.
