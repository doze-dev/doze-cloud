import { readFileSync } from "node:fs";
import { join } from "node:path";
import { test as base, expect, type Page } from "@playwright/test";
import type { About } from "../../src/api/types/About";
import type { CallsPage } from "../../src/api/types/CallsPage";
import type { ServicesResponse } from "../../src/api/types/ServicesResponse";
import { aws } from "../server";

/** The real doze-cloud every test shares (e2e/global-setup.ts started it). */
export const ENDPOINT = process.env.DOZE_CLOUD_AWS_E2E_ENDPOINT ?? "";
export const CONSOLE = process.env.DOZE_CLOUD_AWS_E2E_CONSOLE ?? "";

const THEME = readFileSync(join(import.meta.dirname, "../../../../packages/ui/themes/aws.css"), "utf8");

/** A colour role of the doze-cloud theme file, as the browser reports a colour (`rgb(r, g, b)`): read from the file, so the
 * tests hold whatever the theme's values are. `mode`: the `:root` block, or `:root.dark`. */
export function themeColour(mode: "light" | "dark", role: string): string {
  const block = (mode === "light" ? /^:root \{([\s\S]*?)^\}/m : /^:root\.dark \{([\s\S]*?)^\}/m).exec(THEME)?.[1] ?? "";
  const hex = new RegExp(`^\\s*${role}:\\s*#([0-9a-fA-F]{6})\\b`, "m").exec(block)?.[1];
  if (!hex) throw new Error(`themes/aws.css sets no hex ${role} for ${mode}`);
  return `rgb(${[0, 2, 4].map((i) => Number.parseInt(hex.slice(i, i + 2), 16)).join(", ")})`;
}

/** The page ground each mode must paint: the theme's --background. */
export const GROUND = { light: themeColour("light", "--background"), dark: themeColour("dark", "--background") } as const;

/** The 4xx and 5xx answers a test expects the browser to receive: the service's own deliberate refusal (a create form that shows
 * it). Named in the test that causes it, as a pattern of `<status> <METHOD> <url>`; any other error answer fails the test. */
export type Refusals = {
  allow: (pattern: RegExp) => void;
  /** The patterns allowed so far, and every error answer the page has been handed (`<status> <METHOD> <url>`). */
  readonly list: RegExp[];
  readonly bodies: Map<string, string>;
  readonly seen: string[];
  /** The error answers so far that the test did not allow, each with the body of the request that was refused. */
  unexpected: () => string[];
};

type Fixtures = {
  refusals: Refusals;
  /** Console errors a test expects (it cuts a request, or stops the server): a pattern of the message. (One pattern, not a
   * list: Playwright reads an array given as an option as its `[value, options]` pair.) */
  allowErrors: RegExp | null;
  errors: string[];
  netlog: void;
  /** One call with the real AWS CLI against the shared doze-cloud, signed with this browser's own access key. */
  cli: (args: string[], options?: { region?: string }) => { code: number; out: string };
  /** The access key this browser's calls are signed with (so a row is known to be this test's). */
  accessKey: string;
};

/** Every test fails on a console error or an uncaught exception in the page (the owner's bar: no console errors), except
 * the ones it says it expects. */
export const test = base.extend<Fixtures>({
  allowErrors: [null, { option: true }],
  // (Playwright wants the first argument destructured, even when it takes nothing.)
  // eslint-disable-next-line no-empty-pattern
  refusals: async ({}, provide) => {
    const allowed: RegExp[] = [];
    const seen: string[] = [];
    const bodies = new Map<string, string>();
    const unexpected = () => seen.filter((l) => !allowed.some((a) => a.test(l))).map((l) => (bodies.has(l) ? `${l}  ${bodies.get(l)}` : l));
    await provide({ allow: (pattern) => void allowed.push(pattern), list: allowed, seen, unexpected, bodies });
  },
  errors: [
    async ({ page, allowErrors, refusals }, use) => {
      const errors: string[] = [];
      // An error answer is told from the response, the same in every browser (Chromium and WebKit also log it as a console
      // error, Firefox does not): a test names the ones it expects, with `refusals.allow`.
      page.on("response", (r) => {
        if (r.status() < 400) return;
        const line = `${r.status()} ${r.request().method()} ${r.url()}`;
        refusals.seen.push(line);
        const body = r.request().postData();
        if (body) refusals.bodies.set(line, body.slice(0, 160));
      });
      const expected = (text: string) =>
        // A font download that the next navigation cut short (Firefox: NS_BINDING_ABORTED) is the test moving faster than a
        // person, not a fault of the page.
        /downloadable font: download failed.*status=2152398850/.test(text) || ANSWER_LOGGED.test(text) || (allowErrors?.test(text) ?? false);
      page.on("console", (m) => {
        if (m.type() === "error" && !expected(m.text())) errors.push(`console: ${m.text()}`);
      });
      page.on("pageerror", (e) => {
        if (!expected(e.message)) errors.push(`pageerror: ${e.message}`);
      });
      await use(errors);
      for (const line of refusals.unexpected()) errors.push(`error answer: ${line}`);
      expect(errors, "no console errors").toEqual([]);
    },
    { auto: true },
  ],
  // What the page's network did that was not an answer of 2xx or 3xx, and every request that failed, attached to a test that
  // failed: the log that tells a refused connection (503) from a slow page.
  netlog: [
    async ({ page }, provide, testInfo) => {
      const lines: string[] = [];
      const at = () => `${((Date.now() - started) / 1000).toFixed(2)}s`;
      const started = Date.now();
      page.on("response", (r) => {
        if (r.status() >= 400 || r.request().method() !== "GET") lines.push(`${at()} ${r.status()} ${r.request().method()} ${r.url()}`);
      });
      page.on("request", (r) => { if (r.method() !== "GET") lines.push(`${at()} -> ${r.method()} ${r.url()} ${(r.postData() ?? "").slice(0, 100)}`); });
      page.on("requestfailed", (r) => lines.push(`${at()} FAILED ${r.method()} ${r.url()}: ${r.failure()?.errorText ?? ""}`));
      await provide();
      if (testInfo.status !== testInfo.expectedStatus && lines.length > 0) {
        await testInfo.attach("netlog", { body: lines.join("\n"), contentType: "text/plain" });
        console.log(`netlog of "${testInfo.title}":\n${lines.join("\n")}`);
      }
    },
    { auto: true },
  ],
  // (`provide`, not Playwright's usual `use`: the React hooks lint takes a call of `use` for the hook.)
  accessKey: async ({ browserName }, provide) => {
    await provide(`AKIAE2E${browserName.toUpperCase().padEnd(13, "0").slice(0, 13)}`);
  },
  cli: async ({ accessKey }, provide) => {
    await provide((args, options = {}) => aws(ENDPOINT, args, { accessKey, region: options.region }));
  },
});

export { expect };

/** What a browser logs of a request that got an error answer (Chromium, WebKit): the answer itself is judged from the response. */
const ANSWER_LOGGED = /Failed to load resource: the server responded with a status of \d{3}/;

/** What a request the browser could not finish logs, by browser: the tests that cut a request or stop the server expect it. */
export const CUT = /NetworkError|Load failed|net::ERR_|Could not connect|access control checks|network connection was lost/i;

const proof = { "X-Console": "1" };

/** The API, asked as the console's own client asks it (the proof header): what a page is compared with. */
export async function about(page: Page, consoleUrl = CONSOLE): Promise<About> {
  return (await (await page.request.get(`${consoleUrl}/api/v1/about`, { headers: proof })).json()) as About;
}
export async function services(page: Page): Promise<ServicesResponse> {
  return (await (await page.request.get(`${CONSOLE}/api/v1/services`, { headers: proof })).json()) as ServicesResponse;
}
export async function calls(page: Page, consoleUrl = CONSOLE): Promise<CallsPage> {
  return (await (await page.request.get(`${consoleUrl}/api/v1/calls?limit=100000`, { headers: proof })).json()) as CallsPage;
}

/** After a delete: once the page has settled, the browser has been handed no error answer. A page that reads what it just deleted
 * is refused (a 404 or a 400) and the browser logs it as an error; the page leaves the gone resource unread. */
export async function expectNoErrorAnswers(page: Page, refusals: Refusals): Promise<void> {
  await settled(page);
  expect(refusals.unexpected(), "no error answer reached the browser after the delete").toEqual([]);
}

/** Opens a page of the console and waits for its title. */
export async function open(page: Page, path: string, title: string) {
  await page.goto(path);
  await expect(page.locator("h1").first()).toHaveText(title);
}

/** Opens Live and waits until its stream is open. */
export async function openLive(page: Page, path = "/live") {
  await open(page, path, "Live");
  await expect(page.getByTestId("live-status")).toHaveText("Live");
}

/** The rows of Live's table, newest first. */
export const rows = (page: Page) => page.locator('[data-slot="data-table"] tbody tr[data-row]');

/** The page scrolls sideways by this many pixels (0 is the rule). */
export async function overflowX(page: Page): Promise<number> {
  // Never below 0: with classic scrollbars (Chromium on Linux) the client width can exceed the scroll width by the bar.
  return page.evaluate(() => Math.max(0, document.documentElement.scrollWidth - document.documentElement.clientWidth));
}

/**
 * A name no other test or browser uses. The suffix is digits only: a base-36 one spelled words (`mwslabnh`) that the
 * palette search for "lab" then matched.
 */
export const unique = (prefix: string, browserName: string) => `${prefix}-${browserName}-${Date.now()}`;

/** Presses the form's main button, and on a wizard's step that is not the last waits until the Stepper shows the next one. A second
 * press that comes before the next step is drawn lands on the step it was meant to leave (a step is a route change, not a frame), and
 * a test that goes on to the fields of the next step passes or fails by the timing. On the last step, or a form with no steps, it is
 * just the click. A press the page refuses (the step stays, with its problem) is waited on for a few seconds and then let go: what the
 * test expects of the refusal is its next line; `press` is the click alone, for a test that means to be refused. */
export async function advance(page: Page): Promise<void> {
  const steps = page.locator("li[data-step]");
  const total = await steps.count();
  const current = () => steps.evaluateAll((els) => els.findIndex((e) => e.getAttribute("data-state") === "current"));
  const was = total > 0 ? await current() : -1;
  await page.getByTestId("form-submit").click();
  if (was >= 0 && was < total - 1) await expect.poll(current, { timeout: 5_000 }).not.toBe(was).catch(() => undefined);
}

/** Chooses `option` in the combobox named `name`. A list of choices is opened only once the picker has read it, and a choice in a
 * searchable list (cmdk) is made with the keyboard, down to the option and Enter: a click has to find the row still for two frames,
 * and a row in a popover that is still being placed, or re-laid out while the pointer is over it, never is (CI: "element is not
 * stable", then "detached", for the whole timeout). A plain Select (no search field) is clicked. */
export async function pickFrom(page: Page, name: string | RegExp, option: string | RegExp, { exact = typeof option === "string", first = false, nameExact = false }: { exact?: boolean; first?: boolean; nameExact?: boolean } = {}): Promise<void> {
  const box = page.getByRole("combobox", { name, exact: nameExact });
  await expect(page.locator('[data-slot="resource-picker"][data-state="loading"]').filter({ has: box })).toHaveCount(0);
  // A list that was just closed is still drawn while it fades: it is gone before this one is opened (its rows would answer for this one's, and
  // the focus would still be on its way back to the button).
  await expect(page.locator("[cmdk-input]")).toHaveCount(0);
  await box.click();
  const found = page.getByRole("option", { name: option, exact });
  const choice = first ? found.first() : found;
  await expect(choice).toBeVisible();
  if ((await page.locator("[cmdk-root]").count()) === 0) {
    await choice.click();
    return;
  }
  await page.locator("[cmdk-input]").focus();
  // From the first row (the pointer may be over a later one, which selects it), down to the choice.
  await page.keyboard.press("Home");
  for (let i = 0; i < 400 && (await choice.getAttribute("aria-selected")) !== "true"; i++) await page.keyboard.press("ArrowDown");
  await expect(choice).toHaveAttribute("aria-selected", "true");
  await page.keyboard.press("Enter");
}

/** The form's main button pressed once, with no wait: a step the page is expected to refuse. */
export const press = (page: Page) => page.getByTestId("form-submit").click();

/** Resolves when the page has stopped moving: its height has not changed and no request has finished for `quiet` ms. A click is
 * decided by where the pointer is at mouse-down and at mouse-up, and a page that is still drawing an answer (a match hint, a
 * preview, a section that folds) moves between the two: Playwright's own check is that the element's box is the same in two
 * frames, which a page that scrolls to keep it in view satisfies. Wait for this before the click that follows an answer. */
export async function settled(page: Page, quiet = 400): Promise<void> {
  await page.evaluate(async (ms) => {
    const state = () => `${document.documentElement.scrollHeight}:${performance.getEntriesByType("resource").length}`;
    let last = state();
    let since = performance.now();
    while (performance.now() - since < ms) {
      await new Promise((r) => setTimeout(r, 50));
      const now = state();
      if (now !== last) {
        last = now;
        since = performance.now();
      }
    }
  }, quiet);
}
