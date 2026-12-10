import { invoke } from "@tauri-apps/api/core";

export type Settings = {
  hotkey: string;
  mode: "hold" | "toggle";
  language: "auto" | "en" | "hi";
  show_fillers_live: boolean;
  keep_fillers: boolean;
  keep_bar: boolean;
  bar_position: "bottom" | "top";
  mic: string;
  start_with_windows: boolean;
  hands_free: boolean;
  kage_mode: "dictate" | "agent";
  kage_enter: boolean;
  custom_words: string[];
};

export const getSettings = () => invoke<Settings>("get_settings");

/** "ctrl+alt+Space" -> ["Ctrl", "Alt", "Space"] */
export function hotkeyParts(h: string): string[] {
  return h.split("+").map((t) => {
    const l = t.toLowerCase();
    if (l === "ctrl" || l === "control") return "Ctrl";
    if (l === "alt") return "Alt";
    if (l === "shift") return "Shift";
    if (l === "super" || l === "meta") return "Win";
    return t.replace(/^Key/, "").replace(/^Digit/, "");
  });
}

/** Turns a key press into the shortcut format the app saves, or null if it isn't usable yet. */
export function hotkeyFromEvent(e: KeyboardEvent): string | null {
  const modifierCodes = ["Control", "Alt", "Shift", "Meta"];
  if (modifierCodes.some((m) => e.code.startsWith(m))) return null; // wait for the main key
  const mods: string[] = [];
  if (e.ctrlKey) mods.push("ctrl");
  if (e.altKey) mods.push("alt");
  if (e.shiftKey) mods.push("shift");
  if (e.metaKey) mods.push("super");
  const isF = /^F\d{1,2}$/.test(e.code);
  // A plain letter would type nothing anywhere else, so ask for a modifier (F-keys are fine alone).
  if (mods.length === 0 && !isF) return null;
  if (mods.length === 1 && mods[0] === "shift" && !isF) return null;
  return [...mods, e.code].join("+");
}
