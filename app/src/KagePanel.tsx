import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Settings } from "./settings";

type Heard = {
  time: string; text: string; word: string | null; kind: string | null;
  seconds: number; decide_ms: number; decision: string; reply: string | null;
};
type Stats = { utterances: number; noise: number; hits: number; woke: number; avg_decide_ms: number };

const woke = (d: string) => d === "woke" || d === "follow-up";

export default function KagePanel({ cfg }: { cfg: Settings | null }) {
  const [recent, setRecent] = useState<Heard[]>([]);
  const [stats, setStats] = useState<Stats>({ utterances: 0, noise: 0, hits: 0, woke: 0, avg_decide_ms: 0 });
  const [all, setAll] = useState(false);

  const refresh = () => invoke<[Heard[], Stats]>("kage_recent").then(([r, s]) => { setRecent(r); setStats(s); });
  useEffect(() => {
    refresh();
    const off = listen("kage://heard", () => refresh());
    return () => { off.then((f) => f()); };
  }, []);

  const on = cfg?.hands_free ?? false;
  const toggle = async () => {
    if (!cfg) return;
    await invoke("save_settings", { new: { ...cfg, hands_free: !on } });
  };
  const shown = all ? recent : recent.filter((h) => h.word || h.decision);

  return (
    <section className="kage">
      <div className="group kagehead">
        <div className={`kage-orb ${on ? "on" : ""}`} aria-hidden />
        <div className="rowtext">
          <div className="rowtitle">{on ? "Kage is listening" : "Kage is asleep"}</div>
          <div className="rowhint">
            {on
              ? "Call it by name: “Hey Kage …”, “Kage, …”, “…, Kage?”. Talking about Kage to someone else won’t wake it."
              : "Turn on to let Kage listen for its name. Runs fully on this laptop."}
          </div>
        </div>
        <button className={on ? "ghost" : "primary"} onClick={toggle}>{on ? "Stop listening" : "Start listening"}</button>
      </div>

      {cfg && (
        <div className="group kagemode">
          <div className="rowtext">
            <div className="rowtitle">When you call Kage</div>
            <div className="rowhint">
              {cfg.kage_mode === "dictate"
                ? "Type for me: say “Hey Kage”, then talk. When you stop for 2 s, it pastes what you said where your cursor is."
                : "Assistant: time, volume, timers, opening apps and folders. More (with Claude) coming."}
            </div>
          </div>
          <div className="seg" role="radiogroup" aria-label="When you call Kage">
            {(["dictate", "agent"] as const).map((m) => (
              <button key={m} role="radio" aria-checked={cfg.kage_mode === m} className={cfg.kage_mode === m ? "on" : ""}
                onClick={() => invoke("save_settings", { new: { ...cfg, kage_mode: m } })}>
                {m === "dictate" ? "Type for me" : "Assistant"}
              </button>
            ))}
          </div>
        </div>
      )}

      <div className="stats">
        <div><b className="num">{stats.utterances}</b><span>sentences heard</span></div>
        <div><b className="num">{stats.hits}</b><span>with “Kage”</span></div>
        <div><b className="num">{stats.woke}</b><span>times it woke</span></div>
        <div><b className="num">{stats.avg_decide_ms ? `${(stats.avg_decide_ms / 1000).toFixed(2)} s` : "–"}</b><span>avg. time to decide</span></div>
      </div>

      <div className="histhead">
        <h2>{all ? "Everything heard" : "Kage’s decisions"}</h2>
        <label className="toggle"><input type="checkbox" checked={all} onChange={(e) => setAll(e.target.checked)} /> Show every sentence (kept in memory only)</label>
      </div>
      {shown.length === 0 ? (
        <p className="muted">{on ? "Nothing yet. Try: “Kage, what’s the time?”" : "Nothing yet."}</p>
      ) : (
        <ul className="items">
          {shown.map((h, i) => (
            <li key={i}>
              <p className="text">{h.text}</p>
              {h.reply && <p className="reply">Kage: {h.reply}</p>}
              <div className="meta">
                <span>{h.time}</span>
                {h.decision
                  ? <span className={`tag ${woke(h.decision) ? "ok" : "maybe"}`}>{h.decision}</span>
                  : h.word ? <span className="tag maybe">heard “{h.word}”</span> : <span>no name</span>}
                <span className="num">{h.seconds.toFixed(1)} s</span>
                <span className="num">decided in {(h.decide_ms / 1000).toFixed(2)} s</span>
              </div>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
