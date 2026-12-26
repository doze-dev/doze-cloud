// SES's Account tab: whether the account sends, whether it is held to the sandbox, its quota, and what it suppresses (GetAccount),
// with the two switches the account has (PutAccountSendingAttributes, PutAccountSuppressionAttributes); what is kept here; and the
// relay, read only (it is set where doze-cloud's settings are: doze-cloud-aws.toml, or the aws block's ses block in doze.hcl when doze
// runs it), with Send test email.
import { CircleIcon, InfoIcon, SendIcon } from "lucide-react";
import { useState } from "react";
import { ErrorBlock } from "@doze/ui/components/app/alert";
import { StatusDot } from "@doze/ui/components/app/status-dot";
import { Button } from "@doze/ui/components/ui/button";
import { Skeleton } from "@doze/ui/components/ui/skeleton";
import { Switch } from "@doze/ui/components/ui/switch";
import { HINT } from "../index-page";
import { Summary } from "../iam/parts";
import { type LastRelay, type RelaySettings, type Settings, useAccount, useAccountSending, useAccountSuppression, useSettings } from "./api";
import { sizeWords } from "./model";
import { SendTestDialog } from "./send-test";

const REASONS = ["BOUNCE", "COMPLAINT"] as const;

export function AccountTab() {
  const account = useAccount();
  const settings = useSettings();
  const sending = useAccountSending();
  const suppression = useAccountSuppression();
  const a = account.data;
  const s = settings.data;
  if (account.isError && !a) return <ErrorBlock what="The account could not be read" error={account.error} hint={HINT} onRetry={() => void account.refetch()} retrying={account.isFetching} />;
  if (!a) return <Skeleton className="h-64 rounded-[var(--radius-card)]" />;
  const reasons = new Set(a.SuppressionAttributes?.SuppressedReasons ?? []);
  const q = a.SendQuota ?? {};
  const toggle = (r: string, on: boolean) => {
    const next = REASONS.filter((x) => (x === r ? on : reasons.has(x)));
    suppression.mutate({ SuppressedReasons: next }, { onSuccess: () => void account.refetch() });
  };
  return (
    <div className="grid items-start gap-6 xl:grid-cols-2 xl:items-stretch" data-testid="account">
      <div className="grid gap-6 xl:grid-rows-[auto_1fr]">
        <Summary
          className="mb-0"
          title="Sending"
          facts={[
            {
              label: "Sending",
              value: (
                <span className="flex items-center gap-3">
                  <Switch checked={a.SendingEnabled !== false} disabled={sending.isPending} onCheckedChange={(on) => sending.mutate({ SendingEnabled: on }, { onSuccess: () => void account.refetch() })} aria-label="Sending" data-testid="sending-switch" />
                  {a.SendingEnabled === false ? "Paused: every send is refused" : "On"}
                </span>
              ),
            },
            { label: "Sandbox", value: a.ProductionAccessEnabled ? "Off: any recipient is accepted" : "On: recipients must be verified, 200 messages a day", testId: "fact-sandbox" },
            { label: "Sent in 24 hours", value: `${(q.SentLast24Hours ?? 0).toLocaleString("en-GB")} of ${(q.Max24HourSend ?? 0).toLocaleString("en-GB")}` },
            { label: "Sending rate", value: `${q.MaxSendRate ?? 0} a second (not enforced locally)` },
            {
              label: "Suppressed for",
              value: (
                <span className="flex flex-wrap gap-5">
                  {REASONS.map((r) => (
                    <label key={r} className="flex items-center gap-2">
                      <Switch checked={reasons.has(r)} disabled={suppression.isPending} onCheckedChange={(on) => toggle(r, on)} aria-label={`Suppress after a ${r.toLowerCase()}`} data-testid={`suppress-${r}`} />
                      {r === "BOUNCE" ? "Bounces" : "Complaints"}
                    </label>
                  ))}
                </span>
              ),
            },
          ]}
        />
        {s && (
          <Summary
            className="mb-0 h-full"
            title="Here, not on AWS"
            facts={[{ label: "Kept mail", value: `${s.kept.toLocaleString("en-GB")} ${s.kept === 1 ? "message" : "messages"}, ${sizeWords(s.keptBytes)}. The newest ${s.maxMessages.toLocaleString("en-GB")} or ${sizeWords(s.maxBytes)} are kept.`, testId: "fact-kept" }]}
          />
        )}
      </div>
      {s ? <RelayCard s={s} /> : <Skeleton className="h-96 rounded-[var(--radius-card)]" />}
    </div>
  );
}

const TLS: Record<string, string> = { starttls: "STARTTLS, required", tls: "TLS from the first byte", none: "None (a local catcher)" };

/** Where the relay is set, in the words of the mode doze-cloud runs in. */
function whereSet(s: Settings): React.ReactNode {
  return s.setIn ? (
    <>Read only. Set in the aws block&apos;s <span className="font-mono">ses {"{ relay { … } }"}</span> in <span className="font-mono" title={s.setIn}>doze.hcl</span>, read when doze starts doze-cloud.</>
  ) : (
    <>Read only. Set in <span className="font-mono whitespace-nowrap">doze-cloud-aws.toml</span>, read when <span className="whitespace-nowrap">doze-cloud</span> starts.</>
  );
}

function RelayCard({ s }: { s: Settings }) {
  const [open, setOpen] = useState(false);
  const r = s.relay;
  const send = (
    <Button variant="outline" className="shrink-0 bg-card" onClick={() => setOpen(true)} data-testid="send-test">
      <SendIcon /> Send test email
    </Button>
  );
  return (
    <section className="grid content-start gap-5 rounded-[var(--radius-card)] border bg-card p-6 lg:p-7" aria-label="Relay" data-testid="relay-card">
      <div className="grid gap-1.5">
        <div className="flex items-center justify-between gap-4">
          <h2 className="text-[17px] leading-6 font-semibold tracking-[-0.01em] text-bright">Relay</h2>
          {r ? <StatusDot tone="ok" data-testid="relay-state">On</StatusDot> : <span className="inline-flex items-center gap-1.5 text-[13px] font-semibold text-muted-foreground" data-testid="relay-state"><CircleIcon aria-hidden className="size-2.5" />Off</span>}
        </div>
        <p className="text-[13.5px] leading-[21px] text-muted-foreground">
          {r ? "Each message is kept here, and a copy goes through this SMTP server to the recipients the allowlist names, and no one else." : "Nothing leaves this machine: every message is kept here only."}
        </p>
      </div>
      {r ? <RelayFacts r={r} last={s.lastRelay} /> : <HowToSet s={s} />}
      {r ? (
        <div className="flex items-center justify-between gap-4 border-t pt-5">
          <p className="min-w-0 flex-1 text-[13px] leading-5 text-muted-foreground" data-testid="relay-where">{whereSet(s)}</p>
          {send}
        </div>
      ) : (
        <div>{send}</div>
      )}
      <SendTestDialog open={open} onOpenChange={setOpen} settings={s} />
    </section>
  );
}

function RelayFacts({ r, last }: { r: RelaySettings; last: LastRelay | null }) {
  const row = (label: string, value: React.ReactNode, testId: string) => (
    <div className="contents">
      <dt className="border-b py-3 pr-4 text-[13.5px] text-muted-foreground">{label}</dt>
      <dd className="min-w-0 border-b py-3 text-[13.5px] break-words text-bright" data-testid={testId}>{value}</dd>
    </div>
  );
  return (
    <dl className="grid grid-cols-[minmax(7rem,12rem)_minmax(0,1fr)] [&>div:last-child>*]:border-b-0">
      {row("Server", <span className="font-mono text-[13px]">{r.host}:{r.port}</span>, "relay-server")}
      {row("TLS", TLS[r.security] ?? r.security, "relay-tls")}
      {row("Signs in as", r.username ? <span className="font-mono text-[13px]">{r.username}</span> : <span className="text-muted-foreground">No login</span>, "relay-user")}
      {row("Password", r.password ? <>Set <span className="text-muted-foreground">(never shown)</span></> : <span className="text-muted-foreground">Not set</span>, "relay-password")}
      {row(
        "Allowlist",
        <span className="grid gap-1.5">
          <span className="flex flex-wrap gap-1.5">
            {r.allow.length ? r.allow.map((p) => <span key={p} className="rounded-full border bg-well px-2.5 py-0.5 font-mono text-[12px]">{p}</span>) : <span className="text-muted-foreground">No one: no copy is sent</span>}
          </span>
          <span className="text-[12.5px] text-muted-foreground">Simulator addresses are never relayed.</span>
        </span>,
        "relay-allow",
      )}
      {row("Last outcome", <LastOutcome last={last} />, "relay-last")}
    </dl>
  );
}

const STATES: Record<string, { word: string; tone: "ok" | "bad" | "idle" | "info" }> = {
  sent: { word: "Sent", tone: "ok" },
  failed: { word: "Failed", tone: "bad" },
  skipped: { word: "Skipped", tone: "idle" },
  sending: { word: "Sending", tone: "info" },
};

function LastOutcome({ last }: { last: LastRelay | null }) {
  if (!last) return <span className="text-muted-foreground">Nothing relayed yet among the kept mail.</span>;
  const st = STATES[last.state] ?? { word: last.state, tone: "idle" as const };
  const at = new Date(last.timestamp).toLocaleTimeString("en-GB", { hour12: false });
  const what =
    last.state === "sent"
      ? <>A copy went to <span className="font-mono">{last.to.join(", ")}</span>.</>
      : last.state === "failed"
        ? <>The relay refused the copy: {last.error ?? "no reason given"}.</>
        : last.state === "skipped"
          ? <><span className="font-mono">{last.skipped.join(", ")}</span> {last.skipped.length === 1 ? "is" : "are"} not on the allowlist.</>
          : <>On its way to <span className="font-mono">{last.to.join(", ")}</span>.</>;
  return (
    <span className="grid gap-1">
      <span className="flex items-center gap-1.5">
        {last.state === "skipped" ? (
          <span className="inline-flex items-center gap-1.5 text-[13px] font-semibold text-muted-foreground"><CircleIcon aria-hidden className="size-2.5" />{st.word}</span>
        ) : (
          <StatusDot tone={st.tone}>{st.word}</StatusDot>
        )}
        <span className="text-muted-foreground">at {at}</span>
      </span>
      <span className="text-[12.5px] leading-5 text-muted-foreground">{what} From “{last.subject || "(no subject)"}”, the newest kept message the relay acted on.</span>
    </span>
  );
}

function HowToSet({ s }: { s: Settings }) {
  return (
    <div className="flex items-start gap-3 rounded-xl border bg-well px-4 py-3.5 text-[13.5px] leading-[22px] text-foreground" data-testid="relay-how">
      <InfoIcon aria-hidden className="mt-0.5 size-[18px] shrink-0 text-muted-foreground" />
      {s.setIn ? (
        <p>
          To send real copies to an inbox you name, add a <span className="font-mono">relay</span> block to the aws block&apos;s <span className="font-mono">ses</span> block in{" "}
          <span className="font-mono" title={s.setIn}>doze.hcl</span>: <span className="font-mono">host</span>, <span className="font-mono">port</span>, <span className="font-mono">tls</span>,{" "}
          <span className="font-mono">username</span>, <span className="font-mono">allow</span>, and <span className="font-mono">password_file</span>, a file whose first line is the password (it is never written in doze.hcl). doze reads them when it starts doze-cloud.
        </p>
      ) : (
        <p>
          To send real copies to an inbox you name, set <span className="font-mono">ses-relay-host</span>, <span className="font-mono">ses-relay-port</span>, <span className="font-mono">ses-relay-tls</span>,{" "}
          <span className="font-mono">ses-relay-username</span> and <span className="font-mono">ses-relay-allow</span> in <span className="font-mono">doze-cloud-aws.toml</span>, and the password in{" "}
          <span className="font-mono">DOZE_CLOUD_AWS_SES_RELAY_PASSWORD</span>. doze-cloud reads them when it starts.
        </p>
      )}
    </div>
  );
}
