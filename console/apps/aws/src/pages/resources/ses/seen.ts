// What this browser has seen of the sent mail, for the reader's "new" counts and dots: when it last looked at each list (Everyone,
// one recipient) and which messages it opened. Kept in localStorage, never on the server: a Mail has no read state, a test that
// reads /_doze/ses is not a reader, and two browsers keep their own. A message newer than the list's last look, and not opened, is
// new. The word is "new", never "unread".

/** The list of every message. */
export const EVERYONE = "*";
const KEY = "doze-aws.ses.seen";
/** The most opened ids kept (the store keeps at most 1,000 messages). */
const MOST_OPENED = 2000;

export type Seen = {
  /** When this browser first opened the reader: mail before it is never new. */
  since: number;
  /** When each list was last left, by list (`*` or a lower-case address). */
  looked: Record<string, number>;
  /** The messages opened, oldest first. */
  opened: string[];
};

export function readSeen(storage: Pick<Storage, "getItem"> | undefined, now: number): Seen {
  try {
    const v = JSON.parse(storage?.getItem(KEY) ?? "null") as Partial<Seen> | null;
    if (v && typeof v.since === "number") return { since: v.since, looked: v.looked ?? {}, opened: Array.isArray(v.opened) ? v.opened : [] };
  } catch {
    // A note this browser cannot read is started again.
  }
  return { since: now, looked: {}, opened: [] };
}

export function writeSeen(storage: Pick<Storage, "setItem"> | undefined, seen: Seen): void {
  try {
    storage?.setItem(KEY, JSON.stringify(seen));
  } catch {
    // Storage full or refused: the counts are only this tab's then.
  }
}

/** The list's key: `*` for Everyone, else the address in lower case. */
export const listKey = (to: string | undefined) => (to ? to.toLowerCase() : EVERYONE);

/** When `list` was last looked at: its own look, else when the reader was first opened. */
export const lookedAt = (seen: Seen, list: string) => seen.looked[list] ?? seen.since;

/** Whether a message is new in a list whose look started at `base`. */
export function isNew(m: { id: string; timestamp: string }, base: number, opened: ReadonlySet<string>): boolean {
  const t = Date.parse(m.timestamp);
  return !Number.isNaN(t) && t > base && !opened.has(m.id);
}

/** The seen note with `id` opened (the oldest dropped past the bound). */
export function opening(seen: Seen, id: string): Seen {
  if (seen.opened.includes(id)) return seen;
  const opened = [...seen.opened, id];
  return { ...seen, opened: opened.slice(Math.max(0, opened.length - MOST_OPENED)) };
}

/** The seen note with `list` looked at, at `at`. */
export const looking = (seen: Seen, list: string, at: number): Seen => ({ ...seen, looked: { ...seen.looked, [list]: at } });
