# Kage: Hands-Free mode design

Status: H1-H5 built 10 Dec 2026 (handsfree.rs, intent.rs, prompts/). Real-voice testing next.

## H3 judge results (10 Dec 2026, bench/kage/intent-set.tsv: 80 hand-labelled sentences, 40 wake / 40 not)
| Model (llama.cpp, Q4_K_M, GPU) | Prompt | Accuracy | Missed calls | False wakes | Median time |
|---|---|---|---|---|---|
| Qwen2.5-0.5B | yes/no | 50% | 0/40 | 40/40 | 42 ms |
| Qwen2.5-1.5B | yes/no | 79% | 8/40 | 9/40 | 55 ms |
| Qwen2.5-3B | yes/no | 90% | 5/40 | 3/40 | 83 ms |
| Qwen2.5-1.5B | yes/no + examples | 82% | 6/40 | 8/40 | 57 ms |
| Qwen2.5-3B | yes/no + examples | 90% | 0/40 | 8/40 | 83 ms |
| Qwen2.5-1.5B | "role of the name" | 88% | 1/40 | 9/40 | 64 ms |
| **Qwen2.5-3B** | **"role of the name" (chosen)** | **92%** | **0/40** | **6/40** | **92 ms** |
Caveat: the prompt was tuned while looking at this set, so these numbers are optimistic; the user's recorded set is the honest test.
Remaining false wakes: "Ya, Kage can do that", "Kage, he said, is lazy", "We should ask Kage, it knows the time", "It's called Kage", "Tu bhi Kage use karke dekh", "Haan, Kage ye kar sakta hai".

End-to-end synthetic run (bench/kage/listen-test.wav): 7/8 handled right (time answered, weather -> "can't do that yet", "Hey Kage" -> listening, timer set, cage ignored, chatter in follow-up window ignored); 1 false wake ("Yeah, Kage can do that for you"). Decision 0.5-0.9 s after the sentence is judged over (+0.6 s quiet wait).
Fast lane actions: time, date, volume up/down/mute, play/pause/next/previous, open app (Start-menu shortcuts only), open folder (known + home folders 2 levels deep), timer, greeting; else "I can't do that yet" (Claude lane later).

## Results so far (8 Dec 2026)
- H1 voice activity: loudness detector with an adaptive noise floor (30 ms frames, starts after 90 ms
  of voice, ends after 600 ms of quiet, 300 ms pad before). CPU while listening: 0.01% of the CPU.
  Quiet room, 20 s: 2 noise bursts passed H1, both rejected as "no speech" by Whisper base + Silero VAD.
- H2 name spotter: Whisper base (GPU) with the hint "Kage, what's up? Hey Kage. Okay Kage, thanks."
  then a sound-alike matcher (unit-tested: Kage/Kaage/Kahge/Kagé/कागे match; Kate/cake/kale/garage don't;
  "cage" is a "maybe" for H3).
  - Without the hint Whisper wrote the name as Kaigae / Kaige / Kaegai / Kauhei. With it: "Kage" 5/5,
    "cage" stayed "cage", and no "Kage" was invented in 3 clips without the name.
  - 8-sentence synthetic test (bench/kage/listen-test.wav, Windows voice): 8/8 sentences cut correctly,
    5/5 names found, 0 false hits, 1 "maybe" (cage). Decision 0.24-0.42 s after the sentence was
    judged over (plus the 0.6 s quiet wait = about 0.85-1.0 s from your last word). H3 must tune the
    0.6 s wait to reach the 0.7 s target.
  - Not yet tested with a real voice. Test set to record next: docs below.

## Name
- Agent and on-screen pet: **Kage** (Japanese 影, "shadow"). Pronounced "kah-geh", never "cage".
- App name: **ShadowSTT** (decided 10 Dec 2026). Kage is its agent and pet.

## The rule: no fixed wake phrase
Kage wakes when you are **talking to** Kage, not when a set phrase is said.

| You say | Kage |
|---|---|
| "Kage, what's up?" | wakes |
| "Alright Kage, set a timer for 10 minutes" | wakes |
| "What's the weather, Kage?" | wakes (name at the end counts) |
| "Hey Kage" | wakes (just one of many ways) |
| "Ya, Kage can do that" (talking to a friend) | stays asleep |
| "I named my assistant Kage" | stays asleep |
| "Kage was really helpful yesterday" | stays asleep |
| A YouTube video says "kage" | stays asleep |

## How it works: a ladder, cheapest step always on

```
 ALWAYS ON (tiny)                                    ONLY WHEN NEEDED
 L0 Voice activity  ->  L1 Name spotter  ->  L2 Intent judge  ->  L3 Kage wakes
 "is someone           "was 'Kage' said       small local LLM:    overlay + pet wake up,
  speaking?"            anywhere in this       "is the speaker      big speech model takes
  Silero VAD            sentence?"             talking TO Kage?"    the full request,
  <1% CPU               keyword spotting       yes / no + intent    agent LLM answers
       ^
       +-- rolling audio buffer (last ~8 s) so the whole sentence is available
```

- **L0 Voice activity** (Silero VAD): ignores silence, fans, music without voice.
- **L1 Name spotter**: listens for the sound "kah-geh" anywhere in a sentence, start, middle or end.
  Candidates: sherpa-onnx keyword spotting (any word, no training) or a tiny speech model + fuzzy match.
- **L2 Intent judge**: a small local LLM (around 0.5B to 1.5B parameters, e.g. Qwen) reads the
  sentence (plus the one before it, for context) and answers one question:
  *Is the speaker addressing Kage, or talking about Kage to someone else?*
  Clues it uses: name as a call ("Kage," at start/end), a question or command aimed at it,
  second person ("can you", "what's"), versus third person ("Kage can", "Kage was").
- **L3 Wake**: pet wakes up, overlay opens, the big speech model transcribes the request,
  the agent answers.

### Why the LLM only runs when "Kage" is heard
You asked for a small agent always checking intent. The judge is always *ready*, but it only
*reads* sentences where the name was heard. A sentence without "Kage" can't be addressed to
Kage, so the result is the same, at a fraction of the CPU and heat. The one exception:

### Conversation window
After Kage answers, it stays listening for about 8 seconds. In that window the judge reads
everything, no name needed: "and also remind me at 6" counts as a follow-up.
Then Kage goes back to sleep.

## How we will know it works (measured, not guessed)
- A labelled test set: ~200 recorded sentences that mention Kage, half talking TO it, half ABOUT it,
  English and Hinglish, plus hours of normal room audio (TV, calls, cooking) without the name.
- Numbers: wrongly woke (false wakes per hour), missed calls (% of real calls ignored),
  time from end of sentence to Kage waking (target under 0.7 s).
- This doubles as internship evidence: an intent classifier checked against human labels.

## Risks
- Kage reads "cage" as a common English word: the name spotter must match the "kah-geh" sound.
- Small LLMs can be fooled by tricky sentences ("Kage, he said, is lazy"). The test set will show how often.
- Always-on listening means the mic is always open: show a clear indicator, and an off switch.
