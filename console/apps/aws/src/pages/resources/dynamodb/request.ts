// A table's key schema and indexes from DescribeTable, and the Scan or Query a page's form makes.
import { type AttributeValue, type KeyPart, keyValue } from "./json";
import type { IndexInfo, KeyAttr, TableInfo } from "./model";

/** The table (`index` empty) or one of its indexes, and its keys. */
export type Source = { index: string; keys: KeyPart[]; global: boolean; status: string };

const part = (k: KeyAttr, role: KeyPart["role"]): KeyPart => ({ name: k.name, role, type: k.type });
const keysOf = (hash: KeyAttr[], range: KeyAttr[]): KeyPart[] => [...hash.map((k) => part(k, "HASH")), ...range.map((k) => part(k, "RANGE"))];

/** The table and each index, by what DescribeTable said. */
export function sourcesOf(t: TableInfo): Source[] {
  const index = (i: IndexInfo): Source => ({ index: i.name, keys: keysOf(i.hashes, i.ranges), global: i.global, status: i.status });
  return [{ index: "", keys: keysOf([t.hash], t.range ? [t.range] : []), global: false, status: t.status }, ...t.global.map(index), ...t.local.map(index)];
}

export const SORT_OPS = ["=", "<", "<=", ">", ">=", "between", "begins_with"] as const;
export type SortOp = (typeof SORT_OPS)[number];

/** A condition on one key attribute after the first of its kind (a multi-attribute key): `=` for a partition attribute. */
export type KeyCond = { op: SortOp; v: string; v2: string };
export const BLANK_COND: KeyCond = { op: "=", v: "", v2: "" };

/** `pk` and `sortOp`, `sk`, `sk2` are the first partition and sort attributes'; `more` holds the others', by name. */
export type Form = { mode: "scan" | "query"; index: string; pk: string; sortOp: SortOp; sk: string; sk2: string; more: Record<string, KeyCond>; filter: string; names: string; values: string };

export const START: Form = { mode: "scan", index: "", pk: "", sortOp: "=", sk: "", sk2: "", more: {}, filter: "", names: "", values: "" };

function object(text: string, what: string): Record<string, unknown> | string {
  if (!text.trim()) return {};
  try {
    const v: unknown = JSON.parse(text);
    return typeof v === "object" && v !== null && !Array.isArray(v) ? (v as Record<string, unknown>) : `${what} is a JSON object.`;
  } catch {
    return `${what} is not JSON.`;
  }
}

/** The operation and input the form asks for (without paging), or the words of what is wrong. */
export function request(form: Form, source: Source): { op: "Scan" | "Query"; input: Record<string, unknown> } | string {
  const input: Record<string, unknown> = form.index ? { IndexName: form.index } : {};
  // The filter is the scan's: a query is by key alone (the form shows no filter for it).
  const scan = form.mode === "scan";
  const names = scan ? object(form.names, "ExpressionAttributeNames") : {};
  if (typeof names === "string") return names;
  const values = scan ? object(form.values, "ExpressionAttributeValues") : {};
  if (typeof values === "string") return values;
  const ownNames: Record<string, string> = {};
  const ownValues: Record<string, AttributeValue> = {};
  if (form.mode === "query") {
    const cond = keyCondition(form, source, ownNames, ownValues);
    if (cond.problem) return cond.problem;
    input.KeyConditionExpression = cond.text;
  }
  if (scan && form.filter.trim()) input.FilterExpression = form.filter.trim();
  const allNames = { ...names, ...ownNames };
  const allValues = { ...values, ...ownValues };
  if (Object.keys(allNames).length > 0) input.ExpressionAttributeNames = allNames;
  if (Object.keys(allValues).length > 0) input.ExpressionAttributeValues = allValues;
  return { op: form.mode === "query" ? "Query" : "Scan", input };
}

/** The key condition of a query: every partition attribute equal to its value, then the sort attributes' conditions left to right,
 * every one but the last an equality (the rules of a multi-attribute key; with one sort attribute they are a single condition). */
function keyCondition(form: Form, source: Source, names: Record<string, string>, values: Record<string, AttributeValue>): { text: string; problem?: string } {
  const hashes = source.keys.filter((k) => k.role === "HASH");
  const ranges = source.keys.filter((k) => k.role === "RANGE");
  if (hashes.length === 0) return { text: "", problem: "This table has no partition key to query by." };
  const terms: string[] = [];
  for (const [i, h] of hashes.entries()) {
    const v = (i === 0 ? form.pk : form.more[h.name]?.v ?? "").trim();
    if (!v) return { text: "", problem: `Give the partition key${hashes.length > 1 ? " attribute" : ""}, ${h.name}.` };
    const n = i === 0 ? "" : String(i + 1);
    names[`#pk${n}`] = h.name;
    values[`:pk${n}`] = keyValue(h.type, v);
    terms.push(`#pk${n} = :pk${n}`);
  }
  const conds = ranges.map((r, i): KeyCond => (i === 0 ? { op: form.sortOp, v: form.sk, v2: form.sk2 } : form.more[r.name] ?? BLANK_COND));
  const given = conds.findIndex((c) => !c.v.trim());
  const upTo = given === -1 ? conds.length : given;
  const later = conds.findIndex((c, i) => i > upTo && c.v.trim());
  if (later !== -1) return { text: "", problem: `Fill the sort key attributes in order: ${ranges[upTo]!.name} comes before ${ranges[later]!.name}.` };
  for (let i = 0; i < upTo; i++) {
    const [r, c] = [ranges[i]!, conds[i]!];
    if (i < upTo - 1 && c.op !== "=") return { text: "", problem: `Only the last sort key condition may be other than =; ${r.name} uses ${c.op === "between" ? "BETWEEN" : c.op}.` };
    const n = i === 0 ? "" : String(i + 1);
    const [hn, v1, v2] = [`#sk${n}`, i === 0 ? ":sk" : `:s${n}`, i === 0 ? ":sk2" : `:s${n}b`];
    names[hn] = r.name;
    values[v1] = keyValue(r.type, c.v);
    if (c.op === "between") {
      if (!c.v2.trim()) return { text: "", problem: "Between needs two values." };
      values[v2] = keyValue(r.type, c.v2);
      terms.push(`${hn} BETWEEN ${v1} AND ${v2}`);
    } else if (c.op === "begins_with") {
      if (r.type === "N") return { text: "", problem: "begins_with works on a string or binary sort key." };
      terms.push(`begins_with(${hn}, ${v1})`);
    } else terms.push(`${hn} ${c.op} ${v1}`);
  }
  return { text: terms.join(" AND ") };
}

/** What follows the count of items a page read: how to use the ones returned, or that none matched. */
export function afterRead(returned: number): string {
  return returned === 0 ? "No items match." : "Choose an item to see its JSON, edit or delete it.";
}
