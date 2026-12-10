// SES's sent mail as SES's doze-only address answers it (crates/aws-ses/src/local.rs), and what the pages say of it.
import type { Tone } from "@doze/ui/components/app/status-dot";

export type MailEvent = { type: string; timestamp: string; recipients: string[]; detail: Record<string, unknown> | null; publishedTo: string[] };
export type Relay = { state: string; to: string[]; skipped: string[]; error: string | null; timestamp: string };
export type Sent = {
  id: string;
  region: string;
  timestamp: string;
  source: string;
  from: string | null;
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

/** What the list asks for: each filter given must hold (`to` and `from` take `*` globs; `subject` is "contains"). */
export type Filter = { to?: string; from?: string; subject?: string };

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
  for (const k of ["to", "from", "subject"] as const) {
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
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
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
