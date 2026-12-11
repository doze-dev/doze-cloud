import { describe, expect, test } from "bun:test";
import { eventWords, outcomeOf, queryOf, recipients, relayWords, remoteImages, sizeWords } from "./model";
import { readRendered, sampleData, unquote } from "./rendered";

describe("the sent mail", () => {
  test("an outcome is a word and a tone; one not known is shown as it is", () => {
    expect(outcomeOf("Delivery")).toEqual({ word: "Delivered", tone: "ok" });
    expect(outcomeOf("Bounce").tone).toBe("bad");
    expect(outcomeOf("Complaint").tone).toBe("warn");
    expect(outcomeOf("Whatever")).toEqual({ word: "Whatever", tone: "idle" });
    expect(outcomeOf(null).word).toBe("Kept");
  });

  test("recipients are To, Cc then Bcc, each once", () => {
    expect(recipients({ to: ["a@x", "b@x"], cc: ["b@x", "c@x"], bcc: ["d@x"] })).toEqual(["a@x", "b@x", "c@x", "d@x"]);
  });

  test("the list's query names only the filters given", () => {
    expect(queryOf({})).toBe("limit=200");
    expect(queryOf({ to: " ann@example.com ", subject: "", from: "*@shop.example" })).toBe("to=ann%40example.com&from=*%40shop.example&limit=200");
  });

  test("remote images are counted; inline and data images are not", () => {
    expect(remoteImages(null)).toBe(0);
    expect(remoteImages('<img src="cid:logo"><img src="data:image/png;base64,AA==">')).toBe(0);
    expect(remoteImages('<img alt="x" src="https://t.example/p.gif"><td background="http://x/y.png"><div style="background:url(\'//cdn/x.png\')">')).toBe(3);
  });

  test("sizes, relay outcomes and event details read as sentences", () => {
    expect(sizeWords(512)).toBe("512\u00a0B");
    expect(sizeWords(2048)).toBe("2\u00a0KB");
    expect(sizeWords(52428800)).toBe("50\u00a0MB");
    expect(sizeWords(19046)).toBe("18.6\u00a0KB");
    expect(relayWords(null)).toBeNull();
    expect(relayWords({ state: "sent", to: ["me@x"], skipped: ["you@y"], error: null, timestamp: "" })).toBe("A copy went through the relay to me@x. 1 left out (not on the allowlist).");
    expect(relayWords({ state: "failed", to: ["me@x"], skipped: [], error: "535 bad login", timestamp: "" })).toBe("The relay refused the copy: 535 bad login.");
    expect(eventWords({ type: "Bounce", timestamp: "", recipients: [], publishedTo: [], detail: { bounceType: "Permanent", bounceSubType: "General", bouncedRecipients: [{ status: "5.1.1", diagnosticCode: "smtp; 550 5.1.1 user unknown" }] } })).toBe(
      "Permanent · General · 5.1.1 · smtp; 550 5.1.1 user unknown",
    );
    expect(eventWords({ type: "Complaint", timestamp: "", recipients: [], publishedTo: [], detail: { complaintFeedbackType: "abuse" } })).toBe("abuse");
    expect(eventWords({ type: "Delivery", timestamp: "", recipients: [], publishedTo: [], detail: {} })).toBe("");
  });
});

describe("a rendered template", () => {
  test("quoted-printable reads back as UTF-8", () => {
    expect(unquote("Caf=C3=A9 =3D soft=\r\nbreak")).toBe("Café = softbreak");
  });

  test("its subject, text and HTML are read from SES's multipart message", () => {
    const mime = [
      "Date: Thu, 10 Dec 2026 09:00:00 +0000",
      "Subject: Hi Ann",
      "MIME-Version: 1.0",
      'Content-Type: multipart/alternative; ',
      '\tboundary="----=_Part_1_2"',
      "",
      "------=_Part_1_2",
      "Content-Type: text/plain; charset=UTF-8",
      "Content-Transfer-Encoding: 7bit",
      "",
      "Hello Ann",
      "------=_Part_1_2",
      "Content-Type: text/html; charset=UTF-8",
      "Content-Transfer-Encoding: quoted-printable",
      "",
      "<p>Caf=C3=A9</p>",
      "------=_Part_1_2--",
      "",
    ].join("\r\n");
    expect(readRendered(mime)).toEqual({ subject: "Hi Ann", text: "Hello Ann", html: "<p>Café</p>" });
  });

  test("a message of one part is read too", () => {
    expect(readRendered("Subject: x\r\nContent-Type: text/plain\r\n\r\nbody\r\n")).toEqual({ subject: "x", text: "body", html: null });
  });

  test("a first try at its data has each name once, shaped as it is used", () => {
    expect(sampleData("Hi {{name}}", "{{#each items}}{{this}}{{/each}} {{#if vip}}VIP{{else}}x{{/if}} {{order.id}} {{name}}")).toEqual({ name: "name", items: ["first", "second"], vip: true, order: { id: "id" } });
  });
});
