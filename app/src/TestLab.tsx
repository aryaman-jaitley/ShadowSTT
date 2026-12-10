import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

type Line = { id: string; text: string; label: string };
type Result = { id: string; text: string; label: string; heard: string; ok: boolean; errors: number; words: number; ms: number; note: string };
type Summary = {
  lines: number; accuracy: number; missed: number; calls: number; false_wakes: number; not_calls: number;
  name_heard: number; name_lines: number; wer: [string, number][]; names_right: number; names_total: number; avg_ms: number;
};
type SetName = "kage" | "typing";

const mk = (prefix: string, label: string, texts: string[]): Line[] => texts.map((text, i) => ({ id: `${prefix}${i + 1}`, text, label }));

// New lines, not the ones Kage was tuned on: this is the honest test.
const KAGE: Line[] = [
  ...mk("to", "to", [
    "Kage, what time is it?", "Hey Kage.", "Kage, turn the volume up.", "Okay Kage, open Chrome.",
    "What's the date today, Kage?", "Kage, set a timer for five minutes.", "Kage, mute.", "Can you open Notepad, Kage?",
    "Kage, pause the song.", "Hey Kage, are you awake?", "Kage, next song please.", "Thanks Kage.",
    "Kage, open my Documents folder.", "Kage, how are you?", "Alright Kage, start typing.", "Kage, play the music again.",
    "Kage, kitne baje hain?", "Arre Kage, Spotify khol do.", "Kage, aawaz thodi badha do.", "Kage yaar, gaana rok do.",
    "Kage, aaj kaunsa din hai?", "Haan Kage, sun rahe ho?", "Kage, das minute ka timer laga do.", "Kage bhai, Chrome khol.",
    "Kage, volume kam karo.", "Kage, mera Downloads folder kholo.", "Accha Kage, shuru karo.", "Kage, agla gaana chalao.",
    "Sun Kage, likhna shuru kar.", "Kage, shukriya.",
  ]),
  ...mk("ab", "about", [
    "I think Kage is pretty smart.", "Kage helped me write that email.", "My app's helper is called Kage.",
    "Have you seen Kage wake up?", "Kage runs on my laptop, not the cloud.", "I'm still teaching Kage new tricks.",
    "Kage sometimes wakes up by mistake.", "You should try talking to Kage.", "Yesterday Kage opened Spotify for me.",
    "Kage means shadow in Japanese.", "Kage bahut fast hai.", "Kal Kage ne mera timer lagaya.",
    "Maine Kage ko khud banaya.", "Kage se baat karke dekho.", "Kage ka naam mujhe pasand hai.",
    "Mere dost ko Kage accha laga.", "Kage abhi seekh raha hai.", "Ye Kage wala app hai.", "Kage kabhi kabhi galti karta hai.",
    "Haan, Kage ye bhi kar leta hai.",
  ]),
  ...mk("no", "none", [
    "Let's get some chai.", "The meeting starts at five.", "Mujhe neend aa rahi hai.", "Can you pass me the charger?",
    "Kal college jaana hai.", "The parrot is in its cage.", "This song is really good.", "Aaj bahut garmi hai.",
    "I need to finish my resume.", "Nicolas Cage is in that movie.",
  ]),
];

const TYPING: Line[] = [
  ...mk("en", "en", [
    "I'll send you the report by Friday evening.", "Can we move the meeting to tomorrow morning?",
    "The build failed because of a missing dependency.", "Please review my pull request when you get a chance.",
    "I'm running a little late, start without me.", "Let's grab lunch after the standup.",
    "The new feature is ready for testing.", "Remind me to call my mom tonight.",
  ]),
  ...mk("hi", "hinglish", [
    "Kal main office thoda late aaunga.", "Yaar ye bug abhi tak fix nahi hua.", "Aaj ka kaam khatam karke ghar chalte hain.",
    "Mujhe lagta hai ye feature kaafi accha hai.", "Bhai meeting kitne baje hai?", "Main thodi der mein call karta hoon.",
    "Ye code kaam kar raha hai, bas thoda slow hai.", "Chalo phir kal milte hain.",
  ]),
  ...mk("fi", "fillers", [
    "Umm, so I was thinking we could, uh, try a different approach.", "Haan, matlab, uh, wo file mil gayi.",
    "Uh, I don't know, maybe next week?", "Hmm, okay, let me, umm, check that.",
  ]),
  ...mk("na", "names", [
    "I applied to Cekura for the technical staff role.", "Kage is the helper inside ShadowSTT.",
    "Priya said the demo looked great.", "I'm building ShadowSTT with Tauri and Rust.",
    "Aryaman will send the update to Cekura today.", "Kage, ShadowSTT aur Cekura, teeno naam sahi likho.",
  ]),
];

const HINT: Record<string, string> = {
  to: "Say this TO Kage, like you're asking it.",
  about: "Say this like you're telling a friend about Kage.",
  none: "Just say it normally.",
  en: "Read it normally.", hinglish: "Read it normally, in Hinglish.", fillers: "Say the umms and uhs too.", names: "Read it normally.",
};

export default function TestLab() {
  const [set, setSet] = useState<SetName>("kage");
  const lines = set === "kage" ? KAGE : TYPING;
  const [done, setDone] = useState<string[]>([]);
  const [i, setI] = useState(0);
  const [rec, setRec] = useState(false);
  const [msg, setMsg] = useState("");
  const [running, setRunning] = useState(false);
  const [res, setRes] = useState<{ r: Result[]; s: Summary } | null>(null);
  const started = useRef(0);

  const refresh = () => invoke<string[]>("test_recorded", { set }).then(setDone);
  useEffect(() => {
    refresh(); setRes(null); setMsg("");
    invoke<string[]>("test_recorded", { set }).then((d) => {
      const first = lines.findIndex((l) => !d.includes(l.id));
      setI(first < 0 ? 0 : first);
    });
  }, [set]);

  const line = lines[i];
  const start = async () => {
    try { await invoke("test_rec_start"); started.current = performance.now(); setRec(true); setMsg(""); }
    catch (e) { setMsg(String(e)); }
  };
  const stop = async () => {
    setRec(false);
    try {
      await invoke<number>("test_rec_stop", { set, line });
      await refresh();
      setMsg("Saved ✓");
      setI((n) => Math.min(n + 1, lines.length - 1));
    } catch (e) { setMsg(String(e)); }
  };
  const run = async () => {
    setRunning(true); setRes(null); setMsg("");
    try { const [r, s] = await invoke<[Result[], Summary]>("test_run", { set }); setRes({ r, s }); }
    catch (e) { setMsg(String(e)); }
    setRunning(false);
  };

  // Space bar: press to start, press again to stop (when this tab is open).
  useEffect(() => {
    const k = (e: KeyboardEvent) => {
      if (e.code !== "Space" || e.repeat || (e.target as HTMLElement)?.tagName === "INPUT") return;
      e.preventDefault();
      rec ? stop() : start();
    };
    window.addEventListener("keydown", k);
    return () => window.removeEventListener("keydown", k);
  });

  const pct = (x: number) => `${Math.round(x * 100)}%`;
  const s = res?.s;

  return (
    <section className="lab">
      <div className="seg big" role="radiogroup" aria-label="Test">
        <button role="radio" aria-checked={set === "kage"} className={set === "kage" ? "on" : ""} onClick={() => setSet("kage")}>Kage test · {KAGE.length} lines</button>
        <button role="radio" aria-checked={set === "typing"} className={set === "typing" ? "on" : ""} onClick={() => setSet("typing")}>Typing test · {TYPING.length} lines</button>
      </div>

      <div className="labbar"><i style={{ width: `${(done.length / lines.length) * 100}%` }} /></div>
      <p className="muted small">{done.length} of {lines.length} recorded. Press <kbd>Space</kbd> to start, <kbd>Space</kbd> again to save.</p>

      <div className={`card-line ${rec ? "rec" : ""} lbl-${line.label}`}>
        <span className="hint">{HINT[line.label]}</span>
        <p className="say">“{line.text}”</p>
        <div className="row-btns">
          <button onClick={() => setI((n) => Math.max(0, n - 1))} disabled={rec || i === 0}>◀ Back</button>
          <button className={rec ? "stopbtn" : "recbtn"} onClick={rec ? stop : start}>{rec ? "■ Stop & save" : done.includes(line.id) ? "● Record again" : "● Record"}</button>
          <button onClick={() => setI((n) => Math.min(lines.length - 1, n + 1))} disabled={rec || i === lines.length - 1}>Skip ▶</button>
        </div>
        <span className="small muted">{line.id}{done.includes(line.id) ? " · recorded" : ""}{msg ? ` · ${msg}` : ""}</span>
      </div>

      <div className="runrow">
        <button className="primary" onClick={run} disabled={running || rec || done.length === 0}>{running ? "Scoring…" : `Score my ${done.length} recordings`}</button>
        <span className="small muted">Runs them through the real app: same models, same Kage judge.</span>
      </div>

      {s && set === "kage" && (
        <div className="stats">
          <div><b className="num">{pct(s.accuracy)}</b><span>right decisions</span></div>
          <div><b className="num">{s.missed}/{s.calls}</b><span>calls it missed</span></div>
          <div><b className="num">{s.false_wakes}/{s.not_calls}</b><span>woke by mistake</span></div>
          <div><b className="num">{s.name_heard}/{s.name_lines}</b><span>times it heard “Kage”</span></div>
        </div>
      )}
      {s && set === "typing" && (
        <div className="stats">
          {s.wer.map(([g, w]) => <div key={g}><b className="num">{pct(w)}</b><span>words wrong · {g}</span></div>)}
          <div><b className="num">{s.names_right}/{s.names_total}</b><span>names spelled right</span></div>
        </div>
      )}
      {res && (
        <ul className="items">
          {res.r.filter((x) => !x.ok).concat(res.r.filter((x) => x.ok)).map((x) => (
            <li key={x.id} className={x.ok ? "" : "bad"}>
              <p className="text">{x.ok ? "✓" : "✗"} “{x.text}”</p>
              <p className="small">heard: {x.heard || "(nothing)"}</p>
              <div className="meta"><span>{x.label}</span>{x.note && <span>{x.note}</span>}{set === "typing" && <span>{x.errors} wrong of {x.words}</span>}<span>{(x.ms / 1000).toFixed(2)} s</span></div>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
