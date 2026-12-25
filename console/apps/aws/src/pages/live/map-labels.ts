// Where the resource map writes what its wires are (a rule's name, a redrive and its limit), pure. Every line into a card ends at its
// left edge, so a wire's words stand in the room left of the card it goes to, level with it: beside the line's end, clear of every
// card, and spread down that room so none covers another.
import type { MapEdge, MapNode } from "./graph";

/** One line of a label: the word on the wire, and what is said beside it. */
export type LabelLine = { label: string; note: string | null };
/** The words of the wires from one node to another: `gap` is the column whose left side they stand at, `y` their middle. `more`: how many
 * lines there was no room for (`title` names every one). */
export type WireLabel = { id: string; gap: number; y: number; height: number; lines: LabelLine[]; more: number; title: string };

/** The height of a line, and of the note under one (px), and the least room between two labels. */
export const LINE = 19;
export const NOTE = 16;
export const APART = 5;
/** The most lines two nodes' wires are given; the rest are counted. */
export const MOST_LINES = 3;

const tall = (lines: readonly LabelLine[], more: number): number => lines.reduce((h, l) => h + LINE + (l.note ? NOTE : 0), 0) + (more > 0 ? NOTE : 0);

/** `items` (each its wanted middle and its height) spread down `height` px in the order given, none over another and each as near its wanted
 * place as the rest allow: those that touch move as one. Their middles. */
export function spread(items: readonly { y: number; height: number }[], height: number, apart = APART): number[] {
  type Run = { top: number; size: number; want: number; n: number };
  const runs: Run[] = [];
  const settle = (r: Run) => (r.top = Math.max(0, Math.min(r.want / r.n, height - r.size)));
  for (const i of items) {
    let run: Run = { top: 0, size: i.height, want: i.y - i.height / 2, n: 1 };
    settle(run);
    for (let above = runs[runs.length - 1]; above && above.top + above.size + apart > run.top; above = runs[runs.length - 1]) {
      runs.pop();
      const down = above.size + apart;
      // Each wants the top at which it would be in its own place.
      run = { top: 0, size: down + run.size, want: above.want + run.want - run.n * down, n: above.n + run.n };
      settle(run);
    }
    runs.push(run);
  }
  const out: number[] = [];
  let at = 0;
  for (const r of runs) {
    let top = r.top;
    for (let k = 0; k < r.n; k++) {
      const h = items[at++]!.height;
      out.push(top + h / 2);
      top += h + apart;
    }
  }
  return out;
}

/** The labels of a map `height` px tall. A wire within one column has no room for one (the panel of either end names it). Where a column's
 * labels are taller than the map, their notes go first, then all but the first line of each, then the last of them. */
export function wireLabels(nodes: readonly MapNode[], edges: readonly MapEdge[], height: number): WireLabel[] {
  const byId = new Map(nodes.map((n) => [n.id, n]));
  const pairs = new Map<string, { from: MapNode; to: MapNode; lines: LabelLine[] }>();
  for (const e of edges) {
    const from = byId.get(e.from);
    const to = byId.get(e.to);
    if (e.kind !== "wire" || !e.label || !from || !to || from.col === to.col) continue;
    const id = `${e.from}|${e.to}`;
    const pair = pairs.get(id) ?? { from, to, lines: [] };
    pair.lines.push({ label: e.label, note: e.note });
    pairs.set(id, pair);
  }
  const gaps = new Map<number, { id: string; from: MapNode; to: MapNode; lines: LabelLine[] }[]>();
  // Nothing is left of the first column: a wire back to it is named where it leaves.
  for (const [id, p] of pairs) {
    const gap = p.to.col > 0 ? p.to.col : p.from.col;
    gaps.set(gap, [...(gaps.get(gap) ?? []), { id, ...p }]);
  }
  const out: WireLabel[] = [];
  for (const [gap, all] of gaps) {
    // Into one card, the wire from the highest is on top, as the lines come in.
    const near = (p: { from: MapNode; to: MapNode }) => (p.to.col > 0 ? p.to.y : p.from.y);
    all.sort((a, b) => near(a) - near(b) || a.from.y - b.from.y || a.id.localeCompare(b.id));
    const as = (most: number, notes: boolean) =>
      all.map((p) => {
        const lines = p.lines.slice(0, most).map((l) => (notes ? l : { ...l, note: null }));
        const more = p.lines.length - lines.length;
        return { id: p.id, gap, y: near(p), height: tall(lines, more), lines, more, title: p.lines.map((l) => (l.note ? `${l.label} (${l.note})` : l.label)).join(", ") };
      });
    const fits = (ls: readonly WireLabel[]) => ls.reduce((h, l) => h + l.height + APART, -APART) <= height;
    let labels: WireLabel[] = as(MOST_LINES, true);
    if (!fits(labels)) labels = as(MOST_LINES, false);
    if (!fits(labels)) labels = as(1, false);
    while (!fits(labels)) labels.pop();
    const ys = spread(labels, height);
    out.push(...labels.map((l, i) => ({ ...l, y: ys[i]! })));
  }
  return out;
}
