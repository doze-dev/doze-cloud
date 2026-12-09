// Search vectors: the vector a person pastes, the SearchVectors call it makes, and the words of its results. Pure: no calls here.
import { type AttributeValue, type Item, keyValue } from "./json";
import type { Metric, VectorInfo } from "./model";

export type SearchForm = { vector: string; k: string; hash: Record<string, string> };
export const blankSearch = (): SearchForm => ({ vector: "", k: "5", hash: {} });

/** The most results a search asks for from this form; the API itself takes any TopK of at least 1. */
export const MOST_K = 100;

/** The numbers of a pasted vector: a JSON array (`[0.1, 0.2]`) or numbers separated by commas or spaces. */
export function parseVector(text: string): number[] | string {
  const t = text.trim();
  if (!t) return "Paste a vector.";
  let parts: unknown[];
  if (t.startsWith("[")) {
    try {
      const v: unknown = JSON.parse(t);
      if (!Array.isArray(v)) return "The vector is a JSON array of numbers.";
      parts = v;
    } catch {
      return "The vector is not JSON; give an array like [0.1, 0.2] or numbers separated by commas.";
    }
  } else parts = t.split(/[\s,]+/).filter(Boolean);
  const nums = parts.map((p) => (typeof p === "number" ? p : typeof p === "string" && p.trim() !== "" ? Number(p) : Number.NaN));
  const bad = nums.findIndex((n) => !Number.isFinite(n));
  return bad === -1 ? nums : `Element ${bad + 1} is not a number.`;
}

/** The SearchVectors input, or what is wrong with the form. */
export function searchInput(table: string, v: VectorInfo, f: SearchForm): Record<string, unknown> | string {
  const nums = parseVector(f.vector);
  if (typeof nums === "string") return nums;
  if (nums.length !== v.dimensions) return `${v.name} has ${v.dimensions} dimensions; the vector has ${nums.length}.`;
  if (v.metric === "COSINE" && nums.every((n) => n === 0)) return "A cosine search needs a vector that is not all zeros.";
  const k = Number(f.k);
  if (!Number.isInteger(k) || k < 1 || k > MOST_K) return `K is a whole number from 1 to ${MOST_K}.`;
  const input: Record<string, unknown> = { TableName: table, IndexName: v.name, SearchVector: nums.map((n) => ({ N: String(n) })), TopK: k };
  const hashes = v.search.filter((s) => s.role === "HASH");
  if (hashes.length > 0) {
    const names: Record<string, string> = {};
    const values: Record<string, AttributeValue> = {};
    const terms: string[] = [];
    for (const [i, h] of hashes.entries()) {
      const val = (f.hash[h.name] ?? "").trim();
      if (!val) return `Give ${h.name}: the index is partitioned by it.`;
      names[`#h${i}`] = h.name;
      values[`:h${i}`] = keyValue(h.type, val);
      terms.push(`#h${i} = :h${i}`);
    }
    Object.assign(input, { SearchConditionExpression: terms.join(" AND "), ExpressionAttributeNames: names, ExpressionAttributeValues: values });
  }
  return input;
}

export type SearchResult = { Item?: Item; Score?: number };

/** What a score means for the index's distance function. */
export const scoreWords = (m: Metric): string =>
  m === "COSINE" ? "Cosine distance: 0 is the same direction, 2 the opposite; lower is nearer." : m === "EUCLIDEAN" ? "Euclidean distance; lower is nearer." : "Dot product; higher is nearer.";

export const metricWords: Record<Metric, string> = { COSINE: "Cosine", EUCLIDEAN: "Euclidean", DOT_PRODUCT: "Dot product" };

/** A score as a column shows it: up to six decimals, no trailing zeros. */
export const scoreText = (s: number | undefined): string => (s === undefined ? "–" : String(Number(s.toFixed(6))));
