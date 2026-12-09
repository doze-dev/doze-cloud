// What the dashboard's account settings know: the issuer's public addresses, a web identity token read back into its header and
// claims, and the account's properties (`namespace/name` keys, one namespace per PutAccountProperties).

/** The issuer's OpenID Connect discovery document and its public keys, under the issuer URL. */
export function issuerLinks(issuer: string): { discovery: string; jwks: string } {
  const base = issuer.replace(/\/+$/, "");
  return { discovery: `${base}/.well-known/openid-configuration`, jwks: `${base}/.well-known/jwks.json` };
}

function fromBase64Url(part: string): string {
  const b64 = part.replace(/-/g, "+").replace(/_/g, "/");
  const padded = b64 + "=".repeat((4 - (b64.length % 4)) % 4);
  const bytes = Uint8Array.from(atob(padded), (c) => c.charCodeAt(0));
  return new TextDecoder().decode(bytes);
}

/** A JSON Web Token's header and claims, read without checking its signature; `null` when it is not one. */
export function decodeJwt(token: string): { header: Record<string, unknown>; claims: Record<string, unknown> } | null {
  const parts = token.trim().split(".");
  if (parts.length !== 3) return null;
  try {
    const header = JSON.parse(fromBase64Url(parts[0]!)) as unknown;
    const claims = JSON.parse(fromBase64Url(parts[1]!)) as unknown;
    if (typeof header !== "object" || header === null || typeof claims !== "object" || claims === null) return null;
    return { header: header as Record<string, unknown>, claims: claims as Record<string, unknown> };
  } catch {
    return null;
  }
}

/** The audiences a person typed, one a line or comma-separated, without blanks or repeats. */
export const audiencesOf = (text: string): string[] => [...new Set(text.split(/[\n,]/).map((a) => a.trim()).filter(Boolean))];

/** What is wrong with a token request, or `null`. The model allows 60 to 3600 seconds and one to ten audiences. */
export function tokenProblem(audiences: readonly string[], seconds: number): string | null {
  if (audiences.length === 0) return "Give at least one audience: who the token is for (the aud claim).";
  if (audiences.length > 10) return "At most 10 audiences.";
  if (!Number.isInteger(seconds) || seconds < 60 || seconds > 3600) return "The duration is 60 to 3600 seconds.";
  return null;
}

export type PropertyRow = { name: string; value: string };
export type Namespace = { namespace: string; rows: PropertyRow[] };

/** The properties GetAccountProperties gives, by namespace, each sorted by name. */
export function byNamespace(props: Record<string, string>): Namespace[] {
  const out = new Map<string, PropertyRow[]>();
  for (const [key, value] of Object.entries(props)) {
    const at = key.indexOf("/");
    const ns = at < 0 ? "" : key.slice(0, at);
    const name = at < 0 ? key : key.slice(at + 1);
    out.set(ns, [...(out.get(ns) ?? []), { name, value }]);
  }
  return [...out.entries()].sort(([a], [b]) => a.localeCompare(b)).map(([namespace, rows]) => ({ namespace, rows: rows.sort((a, b) => a.name.localeCompare(b.name)) }));
}

const PART = /^[^/\s][^/]*$/;

/** What is wrong with the properties a person is saving into `namespace`, or `null`. */
export function propertiesProblem(namespace: string, rows: readonly PropertyRow[]): string | null {
  const ns = namespace.trim();
  if (!ns) return "Give the namespace the properties belong to.";
  if (!PART.test(ns)) return "A namespace has no slash and does not begin with a space.";
  const named = rows.filter((r) => r.name.trim() || r.value);
  if (named.length === 0) return "Give at least one property.";
  const names = named.map((r) => r.name.trim());
  if (names.some((n) => !n)) return "Every property needs a name.";
  if (names.some((n) => !PART.test(n))) return "A property name has no slash.";
  if (new Set(names).size !== names.length) return "Two properties have the same name.";
  return null;
}

/** PutAccountProperties' input: each row as `namespace/name`. */
export function propertiesInput(namespace: string, rows: readonly PropertyRow[]): { Properties: Record<string, string> } {
  const ns = namespace.trim();
  return { Properties: Object.fromEntries(rows.filter((r) => r.name.trim()).map((r) => [`${ns}/${r.name.trim()}`, r.value])) };
}
