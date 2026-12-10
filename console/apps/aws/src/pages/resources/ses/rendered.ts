// What TestRenderEmailTemplate answers (a whole MIME message, as SES builds it), read into its subject, text and HTML for the
// template's Preview tab. Only what SES itself writes is read: one level of multipart, 7bit, 8bit or quoted-printable parts.

export type Rendered = { subject: string; text: string | null; html: string | null };

/** The head and body of a MIME entity: the header lines unfolded, the body after the first empty line. */
function split(entity: string): { headers: Map<string, string>; body: string } {
  const at = entity.search(/\r?\n\r?\n/);
  const head = at < 0 ? entity : entity.slice(0, at);
  const body = at < 0 ? "" : entity.slice(at).replace(/^\r?\n\r?\n/, "");
  const headers = new Map<string, string>();
  for (const line of head.replace(/\r?\n[ \t]+/g, " ").split(/\r?\n/)) {
    const colon = line.indexOf(":");
    if (colon > 0) headers.set(line.slice(0, colon).trim().toLowerCase(), line.slice(colon + 1).trim());
  }
  return { headers, body };
}

/** Quoted-printable text as UTF-8. */
export function unquote(qp: string): string {
  const joined = qp.replace(/=\r?\n/g, "");
  const bytes: number[] = [];
  for (let i = 0; i < joined.length; i++) {
    const hex = joined.slice(i + 1, i + 3);
    if (joined[i] === "=" && /^[0-9A-Fa-f]{2}$/.test(hex)) {
      bytes.push(parseInt(hex, 16));
      i += 2;
    } else {
      for (const b of new TextEncoder().encode(joined[i])) bytes.push(b);
    }
  }
  return new TextDecoder().decode(new Uint8Array(bytes));
}

const decode = (headers: Map<string, string>, body: string) => ((headers.get("content-transfer-encoding") ?? "").toLowerCase() === "quoted-printable" ? unquote(body) : body).replace(/\r\n/g, "\n").replace(/\n$/, "");

/** The subject, text and HTML of a rendered message. */
export function readRendered(mime: string): Rendered {
  const top = split(mime);
  const out: Rendered = { subject: top.headers.get("subject") ?? "", text: null, html: null };
  const take = (headers: Map<string, string>, body: string) => {
    const type = (headers.get("content-type") ?? "text/plain").toLowerCase();
    if (type.startsWith("text/html")) out.html = decode(headers, body);
    else if (type.startsWith("text/plain")) out.text = decode(headers, body);
  };
  const boundary = /boundary="?([^";]+)"?/i.exec(top.headers.get("content-type") ?? "")?.[1];
  if (!boundary) {
    take(top.headers, top.body);
    return out;
  }
  for (const part of top.body.split(`--${boundary}`).slice(1)) {
    if (part.startsWith("--")) break;
    const p = split(part.replace(/^\r?\n/, ""));
    take(p.headers, p.body);
  }
  return out;
}

/** A first try at a template's data: each name it asks for, with a value of the shape it is used as (a list for `#each`, true for
 * `#if` and `#unless`, an object for `#with` or a dotted path, else the name itself). */
export function sampleData(...parts: (string | undefined)[]): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const p of parts) {
    for (const m of (p ?? "").matchAll(/\{\{\s*(?:#(if|unless|each|with)\s+)?([A-Za-z_][\w.]*)\s*\}\}/g)) {
      const [, block, path] = m;
      const name = path?.split(".")[0];
      if (!name || !path || name === "else" || name === "this") continue;
      const steps = path.split(".");
      if (steps.length > 1) {
        // `order.id`: an object holding the leaf, beside what the object already holds.
        let at = (typeof out[name] === "object" && out[name] !== null && !Array.isArray(out[name]) ? out[name] : (out[name] = {})) as Record<string, unknown>;
        for (const step of steps.slice(1, -1)) at = (typeof at[step] === "object" && at[step] !== null ? at[step] : (at[step] = {})) as Record<string, unknown>;
        const leaf = steps[steps.length - 1] as string;
        if (!(leaf in at)) at[leaf] = leaf;
        continue;
      }
      if (name in out) continue;
      out[name] = block === "each" ? ["first", "second"] : block === "if" || block === "unless" ? true : block === "with" ? {} : name;
    }
  }
  return out;
}
