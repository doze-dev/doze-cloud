// SES's Account tab: whether the account sends, whether it is held to the sandbox, its quota, and what it suppresses (GetAccount),
// with the two switches the account has (PutAccountSendingAttributes, PutAccountSuppressionAttributes).
import { ErrorBlock } from "@doze/ui/components/app/alert";
import { Skeleton } from "@doze/ui/components/ui/skeleton";
import { Switch } from "@doze/ui/components/ui/switch";
import { HINT } from "../index-page";
import { Note, Summary } from "../iam/parts";
import { useAccount, useAccountSending, useAccountSuppression, useSettings } from "./api";
import { sizeWords } from "./model";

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
    <div className="grid gap-2" data-testid="account">
      <Summary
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
          title="Here, not on AWS"
          facts={[
            { label: "Kept mail", value: `${s.kept.toLocaleString("en-GB")} messages, ${sizeWords(s.keptBytes)}: the newest ${s.maxMessages.toLocaleString("en-GB")} or ${sizeWords(s.maxBytes)} are kept` },
            {
              label: "Relay",
              value: s.relay ? (
                <span className="font-mono text-[13px]" data-testid="relay">
                  {s.relay.host}:{s.relay.port} ({s.relay.security}){s.relay.username ? `, as ${s.relay.username}` : ""}, to {s.relay.allow.length ? s.relay.allow.join(", ") : "no one"}
                </span>
              ) : (
                "Off: nothing leaves this machine"
              ),
            },
          ]}
        />
      )}
      <Note>
        The sandbox, the bounds and the relay are set when doze-cloud starts (<span className="font-mono">--ses-sandbox</span>, <span className="font-mono">--ses-max-messages</span>, <span className="font-mono">--ses-relay-host</span>): see docs/aws/ses.md.
      </Note>
    </div>
  );
}
