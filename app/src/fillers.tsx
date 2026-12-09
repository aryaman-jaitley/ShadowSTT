// Words shown dimmed in the live view. Hesitation sounds plus common Hindi fillers.
const FILLERS = new Set([
  "um", "umm", "ummm", "uh", "uhh", "uhm", "hmm", "hm", "mm", "er", "erm", "ah",
  "haan", "matlab", "accha", "acha",
]);

const core = (w: string) => w.toLowerCase().replace(/[^\p{L}\p{N}]/gu, "");

/** Renders text with filler words wrapped in a dimmed span. */
export function WithFillers({ text }: { text: string }) {
  const words = text.split(/\s+/).filter(Boolean);
  return (
    <>
      {words.map((w, i) => (
        <span key={i} className={FILLERS.has(core(w)) ? "filler" : undefined}>
          {w}{" "}
        </span>
      ))}
    </>
  );
}

/** The same text without filler words (for "show fillers while talking" off). */
export function stripFillers(text: string): string {
  return text.split(/\s+/).filter((w) => w && !FILLERS.has(core(w))).join(" ");
}
