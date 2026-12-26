// SES's pages' reads and writes: the sent mail through the console's `/api/v1/ses/` (SES's doze-only address,
// crates/aws-console/src/ses.rs), and the account through the identities kind's own calls (resources/ses.rs).
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { client } from "../../../api/client";
import { useKindOp, useKindOpRead } from "../../../kit";
import { type Filter, type Message, queryOf, type Recipients, type Relay, type Sent } from "./model";

export const IDENTITIES = { service: "ses", kind: "identities" } as const;
export const TEMPLATES = { service: "ses", kind: "templates" } as const;

const enc = encodeURIComponent;
const SENT = ["ses", "sent"] as const;

/** The address of a message's HTML as a document of its own, for the frame (`?images=yes` lets remote images load). */
export const framePath = (id: string, images: boolean) => `${client.basePath}/mail/${enc(id)}${images ? "?images=yes" : ""}`;

/** The kept messages the filter names, newest first; read again every few seconds while the page is open. */
export function useSent(filter: Filter) {
  return useQuery({
    queryKey: [...SENT, "list", filter],
    queryFn: ({ signal }) => client.api<{ messages: Sent[] }>(`/api/v1/ses/messages?${queryOf(filter)}`, {}, signal),
    refetchInterval: 3000,
    // A new search or recipient keeps the list it had on screen until the answer comes: nothing flashes empty.
    placeholderData: (previous) => previous,
    retry: false,
  });
}

/** The recipients of the messages the filter names (its `to` aside: the column lists every address), with their counts; read again
 * with the list. */
export function useRecipients(filter: Filter) {
  const rest: Filter = { ...filter, to: undefined };
  return useQuery({
    queryKey: [...SENT, "recipients", rest],
    queryFn: ({ signal }) => client.api<Recipients>(`/api/v1/ses/recipients?${queryOf(rest, 1000)}`, {}, signal),
    refetchInterval: 3000,
    placeholderData: (previous) => previous,
    retry: false,
  });
}

/** One message; `poll` reads it again every second (the relay's copy on its way). */
export function useMessage(id: string, { enabled = true, poll = false }: { enabled?: boolean; poll?: boolean } = {}) {
  return useQuery({
    queryKey: [...SENT, "one", id],
    queryFn: ({ signal }) => client.api<Message>(`/api/v1/ses/messages/${enc(id)}`, {}, signal),
    enabled: enabled && id !== "",
    refetchInterval: poll ? 1000 : false,
    retry: false,
  });
}

/** Removes every kept message the filter names. */
export function useForgetSent() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (filter: Filter) => client.api<{ deleted: number }>(`/api/v1/ses/messages?${queryOf(filter, 100000)}`, { method: "DELETE" }),
    onSuccess: () => void qc.invalidateQueries({ queryKey: SENT }),
  });
}

/** Makes `recipient` of message `id` bounce (`bounce`) or complain (`complaint`), as a real mailbox would. */
export function useSimulate(id: string) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ what, recipient, bounceType }: { what: "bounce" | "complaint"; recipient: string; bounceType?: string }) =>
      client.api<Sent>(`/api/v1/ses/messages/${enc(id)}/${what}`, { method: "POST", body: JSON.stringify({ recipient, bounceType }), headers: { "Content-Type": "application/json" } }),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: SENT });
      void qc.invalidateQueries({ queryKey: ["resources"] });
    },
  });
}

/** An attachment's bytes, for a download. */
export async function attachment(id: string, index: number): Promise<Blob> {
  const res = await fetch(`${client.basePath}/api/v1/ses/messages/${enc(id)}/attachments/${index}`, { headers: { "X-Console": "1" }, credentials: "same-origin" });
  if (!res.ok) throw new Error(`The attachment could not be read (${res.status}).`);
  return res.blob();
}

export type RelaySettings = { host: string; port: number; security: string; username: string | null; password: boolean; allow: string[] };
/** What the relay last did: the newest kept message it acted on. */
export type LastRelay = Relay & { id: string; subject: string };
export type Settings = {
  sandbox: boolean;
  maxMessages: number;
  maxBytes: number;
  kept: number;
  keptBytes: number;
  relay: RelaySettings | null;
  lastRelay: LastRelay | null;
  /** The doze.hcl these settings are written in, when doze runs doze-cloud as its module; null when doze-cloud runs on its own. */
  setIn: string | null;
};

export const useSettings = () =>
  useQuery({ queryKey: [...SENT, "settings"], queryFn: ({ signal }) => client.api<Settings>("/api/v1/ses/settings", {}, signal), refetchInterval: 3000, retry: false });

export type Account = {
  SendingEnabled?: boolean;
  ProductionAccessEnabled?: boolean;
  EnforcementStatus?: string;
  SendQuota?: { Max24HourSend?: number; MaxSendRate?: number; SentLast24Hours?: number };
  SuppressionAttributes?: { SuppressedReasons?: string[] };
  Details?: { MailType?: string; WebsiteURL?: string; UseCaseDescription?: string };
};

export const useAccount = () => useKindOpRead<Account>(IDENTITIES, "GetAccount", {});
export const useAccountSending = () => useKindOp<unknown, { SendingEnabled: boolean }>(IDENTITIES, "PutAccountSendingAttributes", { keep: true });
export const useAccountSuppression = () => useKindOp<unknown, { SuppressedReasons: string[] }>(IDENTITIES, "PutAccountSuppressionAttributes", { keep: true });

export type SendTest = { FromEmailAddress: string; Destination: { ToAddresses: string[] }; Content: { Simple: { Subject: { Data: string }; Body: { Text: { Data: string } } } } };
/** The Account tab's Send test email: a real SESv2 SendEmail, made by the console (it shows in Live among the console's calls). */
export const useSendTest = () => useKindOp<{ MessageId: string }, SendTest>(IDENTITIES, "SendEmail", { keep: true });
