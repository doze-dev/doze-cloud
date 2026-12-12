import { expect, test } from "bun:test";
import { SEARCHED, engineWords } from "./engine-words";

const none = { engine: null, version: null, socket: "", configured: false, failure: null };

test("an image function says it runs in a container, and on which engine once one is in use", () => {
  expect(engineWords("img", { ...none, engine: "Colima", version: "29.5.2", socket: "/h/.colima/default/docker.sock" })).toBe(
    "img is deployed as a container image, so there is no code to show here. It runs in a container on Colima 29.5.2, at /h/.colima/default/docker.sock.",
  );
});

test("before its first invocation it names the engine configured, or the order engines are looked for in", () => {
  expect(engineWords("img", none)).toContain(`the first engine it finds (${SEARCHED}), from its first invocation.`);
  expect(engineWords("img", { ...none, configured: true, socket: "/x.sock" })).toContain("on the engine at /x.sock, from its first invocation.");
});

test("an engine that was not found is said with the reason", () => {
  expect(engineWords("img", { ...none, failure: "No container engine was found. Tried: /x (Colima): not there." })).toContain("It cannot run yet: No container engine was found.");
  expect(engineWords("img", undefined)).toBe("img is deployed as a container image, so there is no code to show here.");
});
