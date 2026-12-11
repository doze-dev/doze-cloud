// SES's sent mail as SES's doze-only address answers it (crates/aws-ses/src/local.rs), and what the pages say of it.
import type { Tone } from "@doze/ui/components/app/status-dot";

export type MailEvent = { type: string; timestamp: string; recipients: string[]; detail: Record<string, unknown> | null; publishedTo: string[] };
export type Relay = { state: string; to: string[]; skipped: string[]; error: string | null; timestamp: string };
export type Sent = {
  id: string;
  region: string;
  timestamp: string;
  source: string;
  from: string[];
  to: string[];
  cc: string[];
  bcc: string[];
  replyTo: string[];
  subject: string | null;
  api: string;
  template: string | null;
  configurationSet: string | null;
  tags: Record<string, string>;
  size: number;
  outcome: string | null;
  events: MailEvent[];
  relay: Relay | null;
};
export type Attachment = { index: number; filename: string | null; contentType: string | null; size: number; contentId: string | null; inline: boolean };
export type Parsed = { headers: { name: string; value: string }[]; text: string | null; html: string | null; attachments: Attachment[] };
export type Message = Sent & { message: Parsed; raw: string };

/** What the list asks for: each filter given must hold (`to` and `from` take `*` globs; `subject` is "contains"; `q`, the
 * reader's search box, is "contains" over the subject, the sender and every recipient, never the body). */
export type Filter = { to?: string; from?: string; subject?: string; q?: string };

/** One address among the recipients of the kept mail (`GET /_doze/ses/recipients`). */
export type Recipient = { address: string; count: number; latest: string };
export type Recipients = { recipients: Recipient[]; messages: number; more: boolean };

const OUTCOMES: Record<string, { word: string; tone: Tone }> = {
  Delivery: { word: "Delivered", tone: "ok" },
  Bounce: { word: "Bounced", tone: "bad" },
  Complaint: { word: "Complaint", tone: "warn" },
  Reject: { word: "Rejected", tone: "bad" },
  "Rendering Failure": { word: "Did not render", tone: "bad" },
  Send: { word: "Sent", tone: "info" },
};

/** How a message's last event is shown: a word and a tone. */
export function outcomeOf(outcome: string | null): { word: string; tone: Tone } {
  return (outcome && OUTCOMES[outcome]) || { word: outcome ?? "Kept", tone: "idle" };
}

/** Every recipient, To then Cc then Bcc, each once. */
export function recipients(m: Pick<Sent, "to" | "cc" | "bcc">): string[] {
  return [...new Set([...m.to, ...m.cc, ...m.bcc])];
}

/** The query of the list's address: the filters given, trimmed; none for an empty one. */
export function queryOf(f: Filter, limit = 200): string {
  const q = new URLSearchParams();
  for (const k of ["to", "from", "subject", "q"] as const) {
    const v = f[k]?.trim();
    if (v) q.set(k, v);
  }
  q.set("limit", String(limit));
  return q.toString();
}

/** Whether the HTML asks for an image from the network (an `<img>`, a `background`, or a CSS `url()` over http). */
export function remoteImages(html: string | null): number {
  if (!html) return 0;
  const tags = html.match(/<img\b[^>]*\bsrc\s*=\s*["']?\s*(https?:)?\/\//gi)?.length ?? 0;
  const backgrounds = html.match(/\bbackground\s*=\s*["']?\s*(https?:)?\/\//gi)?.length ?? 0;
  const css = html.match(/url\(\s*["']?\s*(https?:)?\/\//gi)?.length ?? 0;
  return tags + backgrounds + css;
}

/** A size as people read it. */
export function sizeWords(bytes: number): string {
  if (bytes < 1024) return `${bytes}\u00a0B`;
  const one = (n: number) => n.toFixed(1).replace(/\.0$/, "");
  if (bytes < 1024 * 1024) return `${one(bytes / 1024)}\u00a0KB`;
  return `${one(bytes / (1024 * 1024))}\u00a0MB`;
}

/** One line on what became of the relay copy. */
export function relayWords(r: Relay | null): string | null {
  if (!r) return null;
  const skipped = r.skipped.length ? ` ${r.skipped.length} left out (not on the allowlist).` : "";
  if (r.state === "sent") return `A copy went through the relay to ${r.to.join(", ")}.${skipped}`;
  if (r.state === "failed") return `The relay refused the copy: ${r.error ?? "no reason given"}.${skipped}`;
  if (r.state === "skipped") return "No copy was relayed: no recipient is on the allowlist.";
  return `A copy is on its way through the relay to ${r.to.join(", ")}.${skipped}`;
}

/** What an event says beyond its type: a bounce's kind and status, a complaint's type, a failure's reason. */
export function eventWords(e: MailEvent): string {
  const d = e.detail ?? {};
  const s = (k: string) => (typeof d[k] === "string" ? (d[k] as string) : null);
  if (e.type === "Bounce") {
    const first = Array.isArray(d.bouncedRecipients) ? (d.bouncedRecipients[0] as Record<string, unknown> | undefined) : undefined;
    const r = (k: string) => (typeof first?.[k] === "string" ? (first[k] as string) : null);
    return [s("bounceType"), s("bounceSubType"), r("status"), r("diagnosticCode")].filter(Boolean).join(" · ");
  }
  if (e.type === "Complaint") return s("complaintFeedbackType") ?? "abuse";
  if (e.type === "Rendering Failure") return s("errorMessage") ?? "";
  if (e.type === "Reject") return s("reason") ?? "";
  return "";
}

/** Who a message is from, as one address: its From (the first), else the envelope sender. */
export function senderOf(m: Pick<Sent, "from" | "source">): string {
  return m.from[0] ?? m.source;
}

/** The address in `Name <a@b>`, or the text trimmed. */
export function bare(text: string): string {
  const m = /<([^<>]+)>\s*$/.exec(text.trim());
  return (m?.[1] ?? text).trim();
}

/** Whether an address is the mailbox simulator's (`bounce+x@simulator.amazonses.com`): its sends are never relayed. */
export const simulated = (address: string) => bare(address).toLowerCase().endsWith("@simulator.amazonses.com");

/** Whether `address` matches the allowlist glob `pattern`, any case, as the relay reads it: `*` any run, `?` one character. */
export function glob(pattern: string, address: string): boolean {
  const re = pattern.toLowerCase().replace(/[.+^${}()|[\]\\]/g, "\\$&").replace(/\*/g, ".*").replace(/\?/g, ".");
  return new RegExp(`^${re}$`).test(bare(address).toLowerCase());
}

/** What the relay would do with a copy to `to`: the allowlist pattern it matches, or why it would not go. */
export type RelayFate = { will: true; pattern: string } | { will: false; why: "off" | "simulator" | "not-allowed" | "empty" };
export function relayFate(relay: { allow: string[] } | null, to: string): RelayFate {
  if (!relay) return { will: false, why: "off" };
  if (!to.trim()) return { will: false, why: "empty" };
  if (simulated(to)) return { will: false, why: "simulator" };
  const pattern = relay.allow.find((p) => glob(p, to));
  return pattern ? { will: true, pattern } : { will: false, why: "not-allowed" };
}

const dayKey = (d: Date) => `${d.getFullYear()}-${d.getMonth()}-${d.getDate()}`;

/** The heading of a day of mail: `Today, 11 Dec`, `Yesterday, 10 Dec`, else `Tue 9 Dec` (with the year when it is not this one). */
export function dayWords(iso: string, now = new Date()): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  const date = d.toLocaleDateString("en-GB", { day: "numeric", month: "short", ...(d.getFullYear() === now.getFullYear() ? {} : { year: "numeric" }) });
  if (dayKey(d) === dayKey(now)) return `Today, ${date}`;
  const y = new Date(now);
  y.setDate(now.getDate() - 1);
  if (dayKey(d) === dayKey(y)) return `Yesterday, ${date}`;
  return `${d.toLocaleDateString("en-GB", { weekday: "short" })} ${date}`;
}

/** A message's time in the list: `just now` under a minute old, else the time of day (the day is the group's heading). */
export function timeWords(iso: string, now = Date.now()): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  if (now - d.getTime() < 60_000 && now >= d.getTime()) return "just now";
  return d.toLocaleTimeString("en-GB", { hour12: false });
}

/** A recipient's newest message: the time today, else the day. */
export function latestWords(iso: string, now = new Date()): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  if (dayKey(d) === dayKey(now)) return d.toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit", hour12: false });
  return d.toLocaleDateString("en-GB", { day: "numeric", month: "short" });
}

/** The messages (newest first) in runs of one day each, in order. */
export function byDay<T extends { timestamp: string }>(rows: readonly T[]): { day: string; rows: T[] }[] {
  const out: { key: string; day: string; rows: T[] }[] = [];
  for (const r of rows) {
    const d = new Date(r.timestamp);
    const key = Number.isNaN(d.getTime()) ? r.timestamp : dayKey(d);
    const last = out[out.length - 1];
    if (last?.key === key) last.rows.push(r);
    else out.push({ key, day: dayWords(r.timestamp), rows: [r] });
  }
  return out.map(({ day, rows }) => ({ day, rows }));
}

/** `text` cut where `q` occurs (any case): the odd pieces are the matches. */
export function pieces(text: string, q: string | undefined): string[] {
  const needle = q?.trim().toLowerCase();
  if (!needle) return [text];
  const out: string[] = [];
  const lower = text.toLowerCase();
  let from = 0;
  for (let at = lower.indexOf(needle); at >= 0; at = lower.indexOf(needle, at + needle.length)) {
    out.push(text.slice(from, at), text.slice(at, at + needle.length));
    from = at + needle.length;
  }
  out.push(text.slice(from));
  return out;
}

/** The first link of a message's HTML that goes somewhere (`http:`/`https:`), with its words: what the pane says opens in a new tab. */
export function firstLink(html: string | null): { text: string; href: string } | null {
  if (!html) return null;
  const m = /<a\b[^>]*\bhref\s*=\s*["']?(https?:\/\/[^"'\s>]+)["']?[^>]*>([\s\S]*?)<\/a>/i.exec(html);
  if (!m?.[1]) return null;
  const text = (m[2] ?? "").replace(/<[^>]*>/g, "").replace(/\s+/g, " ").trim();
  return { href: m[1].replace(/&amp;/g, "&"), text: text || m[1] };
}

/** About how tall a message's HTML draws (its blocks, its text at about 70 characters a line, its images), from 160 to 640
 * pixels: the frame is sandboxed with no script and a separate origin, so its content cannot be measured. */
export function frameHeight(html: string | null): number {
  if (!html) return 240;
  const blocks = (html.match(/<\/(p|h[1-6]|tr|li|div|table|blockquote)>|<br\s*\/?>/gi) ?? []).length;
  const text = html.replace(/<(style|head)[\s\S]*?<\/\1>|<[^>]+>/gi, " ").replace(/\s+/g, " ").trim().length;
  const images = (html.match(/<img\b/gi) ?? []).length;
  return Math.min(640, Math.max(160, 56 + blocks * 30 + Math.ceil(text / 70) * 20 + images * 110));
}
