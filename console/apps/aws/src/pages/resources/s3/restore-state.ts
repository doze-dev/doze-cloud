// An archived object's restore, as HeadObject's `Restore` (the `x-amz-restore` header) says it.

/** Where an archived object stands: not asked for, being restored, or a readable copy until `expiry`. */
export type RestoreState = { kind: "none" } | { kind: "ongoing" } | { kind: "ready"; expiry: string | null };

/** The classes S3 will not read without a restore. */
export const isArchived = (storage: string | undefined): boolean => storage === "GLACIER" || storage === "DEEP_ARCHIVE";

/** `ongoing-request="false", expiry-date="Fri, 21 Dec 2012 00:00:00 GMT"` read. */
export function restoreState(header: string | undefined): RestoreState {
  if (!header) return { kind: "none" };
  if (/ongoing-request="true"/.test(header)) return { kind: "ongoing" };
  const expiry = /expiry-date="([^"]+)"/.exec(header)?.[1] ?? null;
  return { kind: "ready", expiry };
}

/** The days a restore may be asked for (S3: at least one). */
export function daysProblem(text: string): string | null {
  const n = Number(text);
  if (!/^\d+$/.test(text.trim()) || !Number.isInteger(n) || n < 1) return "Enter a whole number of days, 1 or more.";
  if (n > 2147483647) return "That is more days than S3 takes.";
  return null;
}
