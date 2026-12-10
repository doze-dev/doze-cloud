// The SMS sandbox page's model: the numbers ListSMSSandboxPhoneNumbers lists, each joined with the one-time password SNS's doze-only
// view keeps for it (no SMS is sent locally, so the console is where the password is read), and the sentences the page says. Pure.
import type { ResourceRow } from "../../../api/types/ResourceRow";
import type { SandboxNumber } from "../../../api/types/SandboxNumber";
import { b, type Part } from "./sentences";

export type SandboxRow = {
  number: string;
  verified: boolean;
  /** The password, when SNS's view has the number (it is read apart from the list: a number added between the two reads has none yet). */
  code: string | null;
  language: string | null;
};

/** The languages CreateSMSSandboxPhoneNumber takes for the password's message, with the names AWS's console gives them. */
export const LANGUAGES: readonly (readonly [string, string])[] = [
  ["en-US", "English (US)"],
  ["en-GB", "English (UK)"],
  ["es-419", "Spanish (Latin America)"],
  ["es-ES", "Spanish (Spain)"],
  ["de-DE", "German"],
  ["fr-CA", "French (Canada)"],
  ["fr-FR", "French (France)"],
  ["it-IT", "Italian"],
  ["ja-JP", "Japanese"],
  ["pt-BR", "Portuguese (Brazil)"],
  ["kr-KR", "Korean"],
  ["zh-CN", "Chinese (Simplified)"],
  ["zh-TW", "Chinese (Traditional)"],
];

export const languageName = (code: string | null): string => LANGUAGES.find(([c]) => c === code)?.[1] ?? code ?? "";

/** The list's rows (the Status column first), each with its password from `codes`. */
export function sandboxRows(rows: readonly ResourceRow[], codes: readonly SandboxNumber[] | undefined): SandboxRow[] {
  return rows.map((r) => {
    const seen = codes?.find((c) => c.phone_number === r.name);
    return { number: r.name, verified: r.cells[0] === "Verified", code: seen?.code || null, language: seen?.language || null };
  });
}

/** What SNS takes as a phone number: E.164, a plus sign and 7 to 15 digits (`crates/aws-sns/src/sms.rs`). */
export const isPhoneNumber = (text: string): boolean => /^\+\d{7,15}$/.test(text);

/** What is wrong with a number typed so far, or null; nothing is said of an empty box. Spaces and dashes are left to `tidy`. */
export function phoneProblem(text: string): string | null {
  const t = tidy(text);
  if (t === "") return null;
  if (!t.startsWith("+")) return "Start with a plus sign and the country code: +14255550100.";
  if (!isPhoneNumber(t)) return "A phone number in E.164 form has 7 to 15 digits after the plus sign.";
  return null;
}

/** The number as SNS takes it: spaces, dashes, dots and brackets dropped. */
export const tidy = (text: string): string => text.trim().replace(/[\s\-().]/g, "");

/** A password typed: digits only, as AWS texts it. */
export const isCode = (text: string): boolean => /^\d{6}$/.test(text.trim());

const count = (n: number, one: string, many: string) => `${n.toLocaleString("en-US")} ${n === 1 ? one : many}`;

/** The list's sentence: `2 numbers in the SMS sandbox in us-east-1, 1 verified and 1 pending. A pending number is verified with …`. */
export function sandboxSentence(rows: readonly SandboxRow[], region: string): Part[] {
  if (rows.length === 0) return [`No destination phone numbers in the SMS sandbox in ${region}: ListSMSSandboxPhoneNumbers returned an empty list.`];
  const verified = rows.filter((r) => r.verified).length;
  const pending = rows.length - verified;
  const out: Part[] = [b(count(rows.length, "number", "numbers")), ` in the SMS sandbox in ${region}`];
  if (pending === 0) return [...out, rows.length === 1 ? ", verified." : ", all verified."];
  if (verified === 0) out.push(rows.length === 1 ? ", pending." : ", all pending.");
  else out.push(", ", b(`${verified} verified`), " and ", b(`${pending} pending`), ".");
  out.push(` A pending number is verified with the one-time password shown beside it, which AWS would have texted to the phone.`);
  return out;
}

/** What the account panel says of the sandbox: in it (as every new AWS account is), or out of it. */
export const sandboxWords = (inSandbox: boolean | undefined): string =>
  inSandbox === undefined ? "Reading…" : inSandbox ? "In the SMS sandbox" : "Out of the SMS sandbox";
