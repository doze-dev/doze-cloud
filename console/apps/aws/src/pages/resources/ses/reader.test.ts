import { describe, expect, test } from "bun:test";
import { snippets } from "./empty";
import { byDay, dayWords, firstLink, glob, latestWords, pieces, queryOf, relayFate, senderOf, simulated, timeWords } from "./model";
import { EVERYONE, isNew, listKey, lookedAt, looking, opening, readSeen, writeSeen } from "./seen";
import { senders } from "./send-test";

describe("the reader's words", () => {
  test("the search goes in the list's query as q", () => {
    expect(queryOf({ q: " LD-2041 " })).toBe("q=LD-2041&limit=200");
    expect(queryOf({ to: "ann@example.net", q: "" })).toBe("to=ann%40example.net&limit=200");
  });

  test("days are Today and Yesterday, then the weekday", () => {
    const now = new Date(2026, 11, 11, 10, 0, 0);
    expect(dayWords(new Date(2026, 11, 11, 9, 41).toISOString(), now)).toBe("Today, 11 Dec");
    expect(dayWords(new Date(2026, 11, 10, 17, 12).toISOString(), now)).toBe("Yesterday, 10 Dec");
    expect(dayWords(new Date(2026, 11, 8, 8, 0).toISOString(), now)).toBe("Tue 8 Dec");
    expect(dayWords(new Date(2025, 11, 8, 8, 0).toISOString(), now)).toBe("Mon 8 Dec 2025");
  });

  test("a message under a minute old is just now; a recipient's latest is a time today, else a day", () => {
    const at = Date.parse("2026-12-11T09:41:12Z");
    expect(timeWords("2026-12-11T09:41:00Z", at)).toBe("just now");
    expect(timeWords("2026-12-11T09:30:02Z", at)).toMatch(/^\d\d:\d\d:\d\d$/);
    expect(latestWords(new Date(2026, 11, 11, 9, 41).toISOString(), new Date(2026, 11, 11, 12))).toBe("09:41");
    expect(latestWords(new Date(2026, 11, 9, 9, 41).toISOString(), new Date(2026, 11, 11, 12))).toBe("9 Dec");
  });

  test("messages fall into runs of one day, in order", () => {
    const rows = [new Date(2026, 11, 11, 9), new Date(2026, 11, 11, 8), new Date(2026, 11, 10, 17)].map((d, i) => ({ id: String(i), timestamp: d.toISOString() }));
    expect(byDay(rows).map((g) => g.rows.map((r) => r.id))).toEqual([["0", "1"], ["2"]]);
  });

  test("a search's matches are the odd pieces, any case", () => {
    expect(pieces("Your order LD-20418 and ld-20411", "LD-2041")).toEqual(["Your order ", "LD-2041", "8 and ", "ld-2041", "1"]);
    expect(pieces("Hello", undefined)).toEqual(["Hello"]);
    expect(pieces("Hello", "  ")).toEqual(["Hello"]);
  });

  test("the sender is the From, else the envelope; the simulator is known by its domain", () => {
    expect(senderOf({ from: ["Market <orders@market.example>"], source: "x@market.example" })).toBe("Market <orders@market.example>");
    expect(senderOf({ from: [], source: "x@market.example" })).toBe("x@market.example");
    expect(simulated("Bounce+1@Simulator.AmazonSES.com")).toBe(true);
    expect(simulated("ann@example.net")).toBe(false);
  });

  test("the allowlist matches as the relay does, and says why a copy would not go", () => {
    expect(glob("me+*@gmail.com", "Me <me+test@Gmail.com>")).toBe(true);
    expect(glob("*@my-team.example", "sam@other.example")).toBe(false);
    expect(glob("a?n@x.io", "ann@x.io")).toBe(true);
    const relay = { allow: ["me+*@gmail.com", "*@my-team.example"] };
    expect(relayFate(relay, "me+test@gmail.com")).toEqual({ will: true, pattern: "me+*@gmail.com" });
    expect(relayFate(relay, "sam@other.example")).toEqual({ will: false, why: "not-allowed" });
    expect(relayFate(relay, "success@simulator.amazonses.com")).toEqual({ will: false, why: "simulator" });
    expect(relayFate(null, "me+test@gmail.com")).toEqual({ will: false, why: "off" });
    expect(relayFate(relay, " ")).toEqual({ will: false, why: "empty" });
  });

  test("the first link of a message is what the pane names", () => {
    expect(firstLink('<p><a href="cid:x">no</a> <a class="b" href="https://web.market.doze/verify?t=7f3a&amp;u=1"><b>Verify</b> email</a></p>')).toEqual({ href: "https://web.market.doze/verify?t=7f3a&u=1", text: "Verify email" });
    expect(firstLink("<p>none</p>")).toBeNull();
    expect(firstLink(null)).toBeNull();
  });

  test("a test is sent from an address, or hello@ a domain", () => {
    expect(senders(["market.example", "orders@shop.example"])).toEqual(["hello@market.example", "orders@shop.example"]);
  });

  test("the empty state's snippets carry this doze-cloud's address", () => {
    expect(snippets("http://127.0.0.1:14590").test).toContain('fetch("http://127.0.0.1:14590/_doze/ses/messages?to=ann@example.net&limit=1")');
    expect(snippets("http://x").shell).toContain("aws sesv2 send-email");
  });
});

describe("what this browser has seen", () => {
  const memory = () => {
    const m = new Map<string, string>();
    return { getItem: (k: string) => m.get(k) ?? null, setItem: (k: string, v: string) => void m.set(k, v) };
  };

  test("a first visit starts now: nothing before it is new", () => {
    const s = readSeen(memory(), 1000);
    expect(s).toEqual({ since: 1000, looked: {}, opened: [] });
    expect(isNew({ id: "a", timestamp: new Date(999).toISOString() }, lookedAt(s, EVERYONE), new Set())).toBe(false);
    expect(isNew({ id: "a", timestamp: new Date(1001).toISOString() }, lookedAt(s, EVERYONE), new Set())).toBe(true);
  });

  test("a list's look and the messages opened are kept, and read back", () => {
    const store = memory();
    let s = readSeen(store, 1000);
    s = looking(s, listKey("Ann@Example.net"), 5000);
    s = opening(s, "m1");
    s = opening(s, "m1");
    writeSeen(store, s);
    const back = readSeen(store, 9999);
    expect(back.looked["ann@example.net"]).toBe(5000);
    expect(back.opened).toEqual(["m1"]);
    expect(lookedAt(back, "bob@example.com")).toBe(1000);
    const m = { id: "m1", timestamp: new Date(6000).toISOString() };
    expect(isNew(m, 5000, new Set(back.opened))).toBe(false);
    expect(isNew({ ...m, id: "m2" }, 5000, new Set(back.opened))).toBe(true);
  });

  test("a note this browser cannot read starts again", () => {
    expect(readSeen({ getItem: () => "{not json" }, 7).since).toBe(7);
  });
});
