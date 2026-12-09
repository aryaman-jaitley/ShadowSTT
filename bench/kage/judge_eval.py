"""Scores the Kage wake judge on the labelled sentences in intent-set.tsv.

Usage: python judge_eval.py <port> <label>
Needs a llama-server running on <port>. Uses the exact prompt the app uses
(app/src-tauri/src/prompts/judge.txt) and the same request shape as intent.rs.
"""
import csv, json, sys, time, urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PROMPT = (ROOT / "app/src-tauri/src/prompts/judge.txt").read_text(encoding="utf-8")
port, label = int(sys.argv[1]), sys.argv[2]


def user_text(prev, sentence):
    return (f'Sentence before: "{prev}"\n' if prev else "") + f'Sentence: "{sentence}"'


def judge(prev, sentence):
    body = {
        "messages": [{"role": "system", "content": PROMPT}, {"role": "user", "content": user_text(prev, sentence)}],
        "temperature": 0,
        "max_tokens": 12,
        "response_format": {"type": "json_object", "schema": {"type": "object", "properties": {"role": {"type": "string", "enum": ["called", "subject", "mentioned", "cage"]}}, "required": ["role"]}},
    }
    req = urllib.request.Request(f"http://127.0.0.1:{port}/v1/chat/completions", json.dumps(body).encode(), {"Content-Type": "application/json"})
    t = time.perf_counter()
    out = json.load(urllib.request.urlopen(req, timeout=60))
    ms = (time.perf_counter() - t) * 1000
    return json.loads(out["choices"][0]["message"]["content"])["role"] == "called", ms


rows = list(csv.DictReader(open(Path(__file__).with_name("intent-set.tsv"), encoding="utf-8"), delimiter="\t"))
judge("", "warm up")
tp = fp = tn = fn = 0
times, wrong = [], []
for r in rows:
    want = r["wake"] == "1"
    got, ms = judge(r["previous sentence"], r["sentence"])
    times.append(ms)
    if want and got: tp += 1
    elif want: fn += 1; wrong.append(("MISSED", r["sentence"]))
    elif got: fp += 1; wrong.append(("FALSE WAKE", r["sentence"]))
    else: tn += 1
times.sort()
n = len(rows)
print(f"{label}: accuracy {(tp + tn) / n:.0%} ({tp + tn}/{n}) | missed calls {fn}/{tp + fn} | false wakes {fp}/{fp + tn} | "
      f"median {times[n // 2]:.0f} ms, slowest {times[-1]:.0f} ms")
for kind, s in wrong:
    print(f"   {kind}: {s}")
