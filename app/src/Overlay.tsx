import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import { WithFillers, stripFillers } from "./fillers";
import { Settings, getSettings } from "./settings";
import { Keys } from "./SettingsPanel";

type Phase = "idle" | "listening" | "finishing" | "done" | "error" | "kage";
type State = { state: Phase; seconds?: number; message?: string; text?: string };

const BARS = 24;

export default function Overlay() {
  const [st, setSt] = useState<State>({ state: "idle" });
  const [text, setText] = useState("");
  const [levels, setLevels] = useState<number[]>(() => Array(BARS).fill(0));
  const [elapsed, setElapsed] = useState(0);
  const startedAt = useRef(0);
  const [cfg, setCfg] = useState<Settings | null>(null);
  // Pause gap: you've gone quiet for a moment while still recording.
  const [quiet, setQuiet] = useState(false);
  const lastLoud = useRef(0);

  useEffect(() => {
    const offs = [
      listen<Settings>("dictation://settings", (e) => setCfg(e.payload)),
      listen<State>("dictation://state", (e) => {
        setSt(e.payload);
        if (e.payload.state === "listening") {
          startedAt.current = performance.now();
          setElapsed(0);
          setText("");
          setQuiet(false);
          lastLoud.current = performance.now();
          setLevels(Array(BARS).fill(0));
        }
      }),
      listen<{ text: string }>("dictation://partial", (e) => setText(e.payload.text)),
      // Mic loudness arrives about 30 times a second; keep a rolling strip of bars.
      listen<number>("dictation://level", (e) => {
        const v = Math.min(1, Math.sqrt(e.payload) * 3.2);
        if (v > 0.22) lastLoud.current = performance.now();
        setLevels((prev) => [...prev.slice(1), v]);
      }),
    ];
    getSettings().then(setCfg);
    return () => offs.forEach((p) => p.then((f) => f()));
  }, []);

  useEffect(() => {
    if (st.state !== "listening") return;
    const id = setInterval(() => {
      const now = performance.now();
      setElapsed((now - startedAt.current) / 1000);
      setQuiet(now - lastLoud.current > 1100);
    }, 100);
    return () => clearInterval(id);
  }, [st.state]);

  const label =
    st.state === "listening" ? st.message ?? "Listening" :
    st.state === "finishing" ? st.message ?? "Finishing" :
    st.state === "done" ? st.message ?? "Pasted" :
    st.state === "kage" ? st.message ?? "Kage" :
    st.state === "error" ? st.message ?? "Something went wrong" : "Ready";

  const rawText = st.state === "done" ? text || st.text || "" : st.state === "kage" ? st.text || "" : text;
  const showText = cfg && !cfg.show_fillers_live ? stripFillers(rawText) : rawText;
  const gap = st.state === "listening" && quiet && showText;

  return (
    <div className={`pill ${st.state} ${cfg?.bar_position === "top" ? "at-top" : ""}`}>
      <div className="top">
        <span className="dot" />
        <span className="label">{label}</span>
        <div className="wave" aria-hidden>
          {levels.map((v, i) => (
            <i key={i} style={{ transform: `scaleY(${st.state === "listening" ? 0.12 + v * 0.88 : 0.12})` }} />
          ))}
        </div>
        <span className="time">{st.state === "listening" ? `${elapsed.toFixed(1)} s` : ""}</span>
        <button className="close" aria-label="Close" title="Close (won't paste)" onClick={() => invoke("close_overlay")}>
          <svg viewBox="0 0 12 12" width="12" height="12" aria-hidden><path d="M2 2l8 8M10 2l-8 8" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" /></svg>
        </button>
      </div>
      <div className="words">
        {showText ? (
          <p>{st.state === "kage" ? <Highlight text={showText} word="Kage" /> : <WithFillers text={showText} />}{gap && <span className="gap" aria-label="pause">· · ·</span>}</p>
        ) : (
          <p className="placeholder">
            {st.state === "listening" ? "Start talking…" : st.state === "idle" && cfg ? <>{cfg.mode === "toggle" ? "Press" : "Hold"} <Keys hotkey={cfg.hotkey} /> to talk</> : ""}
          </p>
        )}
      </div>
    </div>
  );
}

/** The sentence with Kage's name picked out. */
function Highlight({ text, word }: { text: string; word: string }) {
  const i = word ? text.toLowerCase().indexOf(word.toLowerCase()) : -1;
  if (i < 0) return <>{text}</>;
  return <>{text.slice(0, i)}<b className="kage-name">{text.slice(i, i + word.length)}</b>{text.slice(i + word.length)}</>;
}
