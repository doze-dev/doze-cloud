// The keys a page answers to beyond the shell's own (SES's reader: `j k` move), said in the rail's footer above `⌘K jump or do`
// while the page is open. A page says them with `useKeyHint`; the footer reads them with `useKeyHints`.
import { useEffect, useSyncExternalStore } from "react";

export type KeyHint = { keys: string[]; words: string };

let hints: readonly KeyHint[] = [];
const listeners = new Set<() => void>();
const tell = () => listeners.forEach((l) => l());

/** Says `keys` do `words` while the calling component is mounted and `on`. */
export function useKeyHint(keys: string[], words: string, on = true): void {
  const id = keys.join(" ");
  useEffect(() => {
    if (!on) return;
    const hint = { keys: id.split(" "), words };
    hints = [...hints, hint];
    tell();
    return () => {
      hints = hints.filter((h) => h !== hint);
      tell();
    };
  }, [id, words, on]);
}

/** The hints of the pages open now. */
export function useKeyHints(): readonly KeyHint[] {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => hints,
  );
}
