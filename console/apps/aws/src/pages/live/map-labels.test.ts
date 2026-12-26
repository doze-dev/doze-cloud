import { describe, expect, test } from "bun:test";
import type { MapEdge, MapNode } from "./graph";
import { APART, spread, type WireLabel, wireLabels } from "./map-labels";

const node = (id: string, col: number, y: number) => ({ id, name: id, col, y }) as MapNode;
const wire = (from: string, to: string, label: string, note: string | null = null): MapEdge => ({ id: `${from}|${to}|${label}`, from, to, kind: "wire", label, note, calls: 0, lastMs: 0 });

/** No label of a gap meets another, and each is inside the map. */
function apart(labels: readonly WireLabel[], height: number) {
  for (const l of labels) {
    expect(l.y - l.height / 2).toBeGreaterThanOrEqual(-0.01);
    expect(l.y + l.height / 2).toBeLessThanOrEqual(height + 0.01);
    for (const o of labels) if (o !== l && o.gap === l.gap) expect(Math.abs(o.y - l.y)).toBeGreaterThanOrEqual((o.height + l.height) / 2 + APART - 0.01);
  }
}

describe("labels down a column's side", () => {
  test("one with room is where it wants to be, those that touch share the way", () => {
    expect(spread([{ y: 50, height: 20 }, { y: 200, height: 20 }], 400)).toEqual([50, 200]);
    expect(spread([{ y: 100, height: 20 }, { y: 100, height: 20 }], 400, 0)).toEqual([90, 110]);
    // At the edge of the map they are pushed in, and push the next.
    expect(spread([{ y: 0, height: 20 }, { y: 0, height: 20 }, { y: 45, height: 20 }], 400, 0)).toEqual([10, 30, 50]);
    expect(spread([{ y: 395, height: 20 }, { y: 400, height: 20 }], 400, 0)).toEqual([370, 390]);
  });
});

describe("what the wires are", () => {
  test("a bus with many rules: each rule's name by its own target, none over another", () => {
    const to = Array.from({ length: 8 }, (_, i) => node(`t${i}`, 2, 40 + i * 78));
    const bus = node("bus", 1, 40);
    const edges = to.flatMap((t, i) => [wire("bus", t.id, `rule-${i}`, "matched"), ...(i % 2 ? [wire("bus", t.id, `also-${i}`)] : [])]);
    const labels = wireLabels([bus, ...to], edges, 640);
    expect(labels.length).toBe(8);
    for (const [i, l] of labels.entries()) {
      expect(l.gap).toBe(2);
      expect(Math.abs(l.y - to[i]!.y)).toBeLessThan(39);
    }
    apart(labels, 640);
  });
  test("many wires into one card stand apart, and one pair's surplus is counted and named on hover", () => {
    const from = Array.from({ length: 6 }, (_, i) => node(`q${i}`, 1, 40 + i * 78));
    const dlq = node("dlq", 2, 235);
    const labels = wireLabels([dlq, ...from], from.map((q) => wire(q.id, "dlq", "redrive", "after 5 receives")), 470);
    expect(labels.map((l) => l.id)).toEqual(from.map((q) => `${q.id}|dlq`));
    apart(labels, 470);
    const five = wireLabels([dlq, from[0]!], ["a", "b", "c", "d", "e"].map((l) => wire("q0", "dlq", l)), 470);
    expect(five).toHaveLength(1);
    expect(five[0]).toMatchObject({ more: 2, title: "a, b, c, d, e" });
    expect(five[0]!.lines.map((l) => l.label)).toEqual(["a", "b", "c"]);
  });
  test("with no room they give up the notes, then lines, before they would cover each other", () => {
    const from = Array.from({ length: 12 }, (_, i) => node(`q${i}`, 1, 10 + i));
    const dlq = node("dlq", 2, 40);
    const edges = from.flatMap((q) => [wire(q.id, "dlq", "redrive", "after 5 receives"), wire(q.id, "dlq", "other")]);
    for (const height of [900, 500, 200]) apart(wireLabels([dlq, ...from], edges, height), height);
    expect(wireLabels([dlq, ...from], edges, 200).length).toBeGreaterThan(0);
  });
  test("a wire within a column is not named, and one back to the first column is named where it leaves", () => {
    const a = node("a", 1, 40);
    const b = node("b", 1, 118);
    const first = node("app", 0, 40);
    const labels = wireLabels([a, b, first], [wire("a", "b", "x"), wire("b", "app", "y")], 200);
    expect(labels.map((l) => [l.lines[0]!.label, l.gap])).toEqual([["y", 1]]);
  });
});
