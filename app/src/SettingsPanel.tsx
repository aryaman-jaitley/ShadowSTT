import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Settings, getSettings, hotkeyFromEvent, hotkeyParts } from "./settings";

export function Keys({ hotkey }: { hotkey: string }) {
  return (
    <span className="keys">
      {hotkeyParts(hotkey).map((k, i) => (
        <span key={i}>{i > 0 && <span className="plus">+</span>}<kbd>{k}</kbd></span>
      ))}
    </span>
  );
}

function Seg<T extends string>({ value, options, onChange, name }: {
  value: T; name: string; options: { value: T; label: string }[]; onChange: (v: T) => void;
}) {
  return (
    <div className="seg" role="radiogroup" aria-label={name}>
      {options.map((o) => (
        <button key={o.value} role="radio" aria-checked={value === o.value}
          className={value === o.value ? "on" : ""} onClick={() => onChange(o.value)}>
          {o.label}
        </button>
      ))}
    </div>
  );
}

function Switch({ checked, onChange, label }: { checked: boolean; onChange: (v: boolean) => void; label: string }) {
  return (
    <button role="switch" aria-checked={checked} aria-label={label}
      className={`switch ${checked ? "on" : ""}`} onClick={() => onChange(!checked)}>
      <i />
    </button>
  );
}

function Row({ title, hint, children }: { title: string; hint?: string; children: React.ReactNode }) {
  return (
    <div className="row">
      <div className="rowtext">
        <div className="rowtitle">{title}</div>
        {hint && <div className="rowhint">{hint}</div>}
      </div>
      <div className="rowctl">{children}</div>
    </div>
  );
}

function WordsBox({ words, onSave }: { words: string[]; onSave: (w: string[]) => void }) {
  const [text, setText] = useState(words.join(", "));
  useEffect(() => setText(words.join(", ")), [words.join("|")]);
  const commit = () => {
    const w = text.split(",").map((x) => x.trim()).filter(Boolean);
    if (w.join("|") !== words.join("|")) onSave(w);
  };
  return (
    <input className="words" value={text} onChange={(e) => setText(e.target.value)} onBlur={commit}
      onKeyDown={(e) => { if (e.key === "Enter") (e.target as HTMLInputElement).blur(); }}
      placeholder="Kage, ShadowSTT, Cekura, Priya" aria-label="Your words" />
  );
}

export default function SettingsPanel() {
  const [s, setS] = useState<Settings | null>(null);
  const [mics, setMics] = useState<string[]>([]);
  const [recording, setRecording] = useState(false);
  const [error, setError] = useState("");
  const [saved, setSaved] = useState(false);

  useEffect(() => {
    getSettings().then(setS);
    invoke<string[]>("list_mics").then(setMics);
  }, []);

  const save = async (patch: Partial<Settings>) => {
    if (!s) return;
    const next = { ...s, ...patch };
    setS(next);
    setError("");
    try {
      setS(await invoke<Settings>("save_settings", { new: next }));
      setSaved(true);
      setTimeout(() => setSaved(false), 1200);
    } catch (e) {
      setError(String(e));
      getSettings().then(setS);
    }
  };

  // Listening for a new shortcut: the old one is paused so it doesn't start a dictation.
  useEffect(() => {
    if (!recording) return;
    invoke("pause_hotkey", { paused: true });
    const onKey = (e: KeyboardEvent) => {
      e.preventDefault();
      if (e.code === "Escape") { setRecording(false); return; }
      const h = hotkeyFromEvent(e);
      if (h) { setRecording(false); save({ hotkey: h }); }
    };
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.removeEventListener("keydown", onKey, true);
      invoke("pause_hotkey", { paused: false });
    };
  }, [recording, s]);

  if (!s) return null;

  return (
    <section className="settings">
      <div className="group">
        <h3>Shortcut</h3>
        <Row title="Dictation key" hint={recording ? "Press the new keys. Esc to cancel." : "Use at least one of Ctrl, Alt or Win, or an F-key."}>
          {recording ? <span className="listening-key">Press keys…</span> : <Keys hotkey={s.hotkey} />}
          <button onClick={() => setRecording((r) => !r)}>{recording ? "Cancel" : "Change"}</button>
        </Row>
        <Row title="How the key works" hint={s.mode === "hold" ? "Hold while you talk, let go to paste." : "Press once to start, press again to paste. Good for long notes."}>
          <Seg name="How the key works" value={s.mode} onChange={(v) => save({ mode: v })}
            options={[{ value: "hold", label: "Hold" }, { value: "toggle", label: "Press on / off" }]} />
        </Row>
      </div>

      <div className="group">
        <h3>Speech</h3>
        <Row title="Language" hint={s.language === "hi" ? "Writes Hindi in Devanagari." : s.language === "en" ? "Fastest and most accurate for English." : "Picks English or Hindi each time you speak."}>
          <Seg name="Language" value={s.language} onChange={(v) => save({ language: v })}
            options={[{ value: "auto", label: "Auto" }, { value: "en", label: "English" }, { value: "hi", label: "Hindi" }]} />
        </Row>
        <Row title="Microphone">
          <select value={s.mic} onChange={(e) => save({ mic: e.target.value })} aria-label="Microphone">
            <option value="">Windows default</option>
            {mics.map((m) => <option key={m} value={m}>{m}</option>)}
            {s.mic && !mics.includes(s.mic) && <option value={s.mic}>{s.mic} (not plugged in)</option>}
          </select>
        </Row>
        <Row title="Show fillers while talking" hint="um, uh, haan appear dimmed in the bar.">
          <Switch label="Show fillers while talking" checked={s.show_fillers_live} onChange={(v) => save({ show_fillers_live: v })} />
        </Row>
        <Row title="Keep um and uh in the pasted text" hint="Off: they're removed before pasting.">
          <Switch label="Keep um and uh in the pasted text" checked={s.keep_fillers} onChange={(v) => save({ keep_fillers: v })} />
        </Row>
      </div>

      <div className="group">
        <h3>Your words</h3>
        <Row title="Names and words to spell your way" hint="Separate with commas. ShadowSTT hints these to the speech model and writes them exactly like this.">
          <WordsBox words={s.custom_words} onSave={(w) => save({ custom_words: w })} />
        </Row>
      </div>

      <div className="group">
        <h3>The bar</h3>
        <Row title="Keep the bar on screen" hint="Off: it disappears the moment text is pasted. On: it stays; close it with its X.">
          <Switch label="Keep the bar on screen" checked={s.keep_bar} onChange={(v) => save({ keep_bar: v })} />
        </Row>
        <Row title="Position">
          <Seg name="Position" value={s.bar_position} onChange={(v) => save({ bar_position: v })}
            options={[{ value: "bottom", label: "Bottom" }, { value: "top", label: "Top" }]} />
        </Row>
      </div>

      <div className="group">
        <h3>Hands-free (Kage)</h3>
        <Row title="Listen for Kage" hint="The mic stays on and Kage notices when you say its name. Everything runs on this laptop; nothing is saved or sent. Also in the tray menu.">
          <Switch label="Listen for Kage" checked={s.hands_free} onChange={(v) => save({ hands_free: v })} />
        </Row>
        <Row title="When you call Kage" hint={s.kage_mode === "dictate"
          ? "Say “Hey Kage”, then talk. When you stop for 2 s, Kage pastes what you said where your cursor is."
          : "Kage does simple things: time, volume, timers, opening apps and folders. More (with Claude) coming."}>
          <Seg name="When you call Kage" value={s.kage_mode} onChange={(v) => save({ kage_mode: v })}
            options={[{ value: "dictate", label: "Type for me" }, { value: "agent", label: "Assistant" }]} />
        </Row>
        {s.kage_mode === "dictate" && (
          <Row title="Press Enter after typing" hint="Sends it straight away, e.g. your message to Claude.">
            <Switch label="Press Enter after typing" checked={s.kage_enter} onChange={(v) => save({ kage_enter: v })} />
          </Row>
        )}
      </div>

      <div className="group">
        <h3>App</h3>
        <Row title="Start with Windows" hint="Starts quietly in the tray when you sign in.">
          <Switch label="Start with Windows" checked={s.start_with_windows} onChange={(v) => save({ start_with_windows: v })} />
        </Row>
      </div>

      <div className={`toast ${error ? "err" : saved ? "ok" : ""}`} role="status">{error || (saved ? "Saved" : "")}</div>
    </section>
  );
}
