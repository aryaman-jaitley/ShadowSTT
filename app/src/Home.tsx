import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { WithFillers } from "./fillers";
import SettingsPanel, { Keys } from "./SettingsPanel";
import KagePanel from "./KagePanel";
import TestLab from "./TestLab";
import { Settings, getSettings } from "./settings";

type Entry = {
  id: number; time: string; text: string; raw: string;
  seconds: number; pasted: boolean; final_ms: number;
};
type Engine = { ready: boolean; message: string };

export default function Home() {
  const [items, setItems] = useState<Entry[]>([]);
  const [engine, setEngine] = useState<Engine>({ ready: false, message: "Starting the speech engine…" });
  const [copied, setCopied] = useState<number | null>(null);
  const [showRaw, setShowRaw] = useState(false);
  const [tab, setTab] = useState<"history" | "kage" | "lab" | "settings">("history");
  const [cfg, setCfg] = useState<Settings | null>(null);

  const refresh = () => invoke<Entry[]>("list_history").then(setItems);

  useEffect(() => {
    refresh();
    invoke<Engine>("engine_status").then(setEngine);
    getSettings().then(setCfg);
    const offs = [
      listen<Engine>("dictation://engine", () => invoke<Engine>("engine_status").then(setEngine)),
      listen("dictation://history-changed", () => refresh()),
      listen<Settings>("dictation://settings", (e) => { setCfg(e.payload); invoke<Engine>("engine_status").then(setEngine); }),
    ];
    return () => offs.forEach((p) => p.then((f) => f()));
  }, []);

  const copy = async (e: Entry) => {
    await invoke("copy_text", { text: e.text });
    setCopied(e.id);
    setTimeout(() => setCopied(null), 1200);
  };

  const clear = async () => { await invoke("clear_history"); refresh(); };

  const how = cfg?.mode === "toggle" ? "Press" : "Hold";
  const after = cfg?.mode === "toggle" ? "talk, then press it again" : "talk, then let go";

  return (
    <main className="home">
      <header>
        <h1>ShadowSTT <span className="ver">v0.1</span></h1>
        <p>{how} {cfg ? <Keys hotkey={cfg.hotkey} /> : "…"} in any app, {after}. Your words are pasted where you were typing.</p>
      </header>

      <section className={`status ${engine.ready ? "ok" : "wait"}`}>
        <span className="dot small" /> {engine.message}
      </section>

      <nav className="tabs" role="tablist">
        <button role="tab" aria-selected={tab === "history"} className={tab === "history" ? "on" : ""} onClick={() => setTab("history")}>History</button>
        <button role="tab" aria-selected={tab === "kage"} className={tab === "kage" ? "on" : ""} onClick={() => setTab("kage")}>Kage{cfg?.hands_free && <span className="live-dot" aria-label="listening" />}</button>
        <button role="tab" aria-selected={tab === "lab"} className={tab === "lab" ? "on" : ""} onClick={() => setTab("lab")}>Test lab</button>
        <button role="tab" aria-selected={tab === "settings"} className={tab === "settings" ? "on" : ""} onClick={() => setTab("settings")}>Settings</button>
      </nav>

      {tab === "kage" ? <KagePanel cfg={cfg} /> : tab === "lab" ? <TestLab /> : tab === "settings" ? <SettingsPanel /> : (
      <section className="hist">
        <div className="histhead">
          <label className="toggle"><input id="show-raw" type="checkbox" checked={showRaw} onChange={(e) => setShowRaw(e.target.checked)} /> Show what was heard, fillers included</label>
          {items.length > 0 && <button className="ghost" onClick={clear}>Clear</button>}
        </div>
        {items.length === 0 ? (
          <p className="muted">Nothing yet. Open Notepad, use the shortcut and say a sentence.</p>
        ) : (
          <ul className="items">
            {items.map((e) => (
              <li key={e.id}>
                <p className="text">{showRaw ? <WithFillers text={e.raw} /> : e.text}</p>
                <div className="meta">
                  <span>{e.time}</span>
                  <span className="num">{e.seconds.toFixed(1)} s spoken</span>
                  <span className="num">ready in {(e.final_ms / 1000).toFixed(2)} s</span>
                  <span>{e.pasted ? "Pasted" : "Copied only"}</span>
                  <button onClick={() => copy(e)}>{copied === e.id ? "Copied" : "Copy"}</button>
                </div>
              </li>
            ))}
          </ul>
        )}
      </section>
      )}

      <footer className="foot">
        <span className="muted">Closing this window keeps ShadowSTT running in the tray.</span>
        <button className="ghost" onClick={() => invoke("quit_app")}>Quit ShadowSTT</button>
      </footer>
    </main>
  );
}
