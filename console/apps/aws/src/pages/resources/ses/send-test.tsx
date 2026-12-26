// Send test email, over the Account tab: a real SESv2 SendEmail from a verified identity, kept in Sent mail and relayed as any send
// from the app is (it shows in Live among the console's calls). While typing, the To field says what the relay will do with it;
// once sent, the dialog reads the message until the relay is done with it and says what became of the copy: relayed, kept and
// not relayed (not on the allowlist, or a simulator address), kept here only (the relay is off), or refused by the relay.
import { useQueryClient } from "@tanstack/react-query";
import { useNavigate } from "@tanstack/react-router";
import { ArrowRightIcon, CheckIcon, CircleAlertIcon, InfoIcon, Loader2Icon, SendIcon, TriangleAlertIcon } from "lucide-react";
import { useState } from "react";
import { ErrorBlock } from "@doze/ui/components/app/alert";
import { Button } from "@doze/ui/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@doze/ui/components/ui/dialog";
import { Input } from "@doze/ui/components/ui/input";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@doze/ui/components/ui/select";
import { Textarea } from "@doze/ui/components/ui/textarea";
import { cn } from "@doze/ui/lib/utils";
import { useResourceList } from "../../../api/resources";
import { type Settings, useMessage, useSendTest } from "./api";
import { type Relay, relayFate, simulated } from "./model";

/** The addresses a test may be sent from: each verified address, and `hello@` each verified domain. */
export function senders(names: readonly string[]): string[] {
  return names.map((n) => (n.includes("@") ? n : `hello@${n}`));
}

type Form = { from: string; to: string; subject: string; text: string };
const FRESH = { to: "", subject: "Test from doze-cloud", text: "If you can read this, the relay works." };

export function SendTestDialog({ open, onOpenChange, settings }: { open: boolean; onOpenChange: (o: boolean) => void; settings: Settings }) {
  const [sent, setSent] = useState<{ id: string; form: Form } | null>(null);
  const change = (o: boolean) => {
    onOpenChange(o);
    if (!o) setSent(null);
  };
  return (
    <Dialog open={open} onOpenChange={change}>
      <DialogContent className="sm:max-w-[620px]" data-testid="send-test-dialog">
        <DialogHeader>
          <DialogTitle className="text-[21px] font-semibold">Send test email</DialogTitle>
          {!sent && (
            <DialogDescription className="text-[14px] leading-[22px] text-foreground">
              A real <span className="font-mono">SendEmail</span> call: it is kept in Sent mail, relayed as any send from your app is, and shows in Live among the console&apos;s calls.
            </DialogDescription>
          )}
        </DialogHeader>
        {sent ? <Result id={sent.id} form={sent.form} settings={settings} again={() => setSent(null)} done={() => change(false)} /> : <Compose settings={settings} sent={(id, form) => setSent({ id, form })} cancel={() => change(false)} />}
      </DialogContent>
    </Dialog>
  );
}

function Compose({ settings, sent, cancel }: { settings: Settings; sent: (id: string, form: Form) => void; cancel: () => void }) {
  const identities = useResourceList("ses", "identities");
  const from = senders(identities.data?.pages.flatMap((p) => p.rows.map((r) => r.name)) ?? []);
  const [f, setF] = useState<Omit<Form, "from"> & { from?: string }>(FRESH);
  const chosen = f.from ?? from[0] ?? "";
  const send = useSendTest();
  const qc = useQueryClient();
  const go = () => {
    const form = { ...f, from: chosen };
    send.mutate(
      { FromEmailAddress: form.from, Destination: { ToAddresses: [form.to.trim()] }, Content: { Simple: { Subject: { Data: form.subject }, Body: { Text: { Data: form.text } } } } },
      {
        onSuccess: (out) => {
          // What is kept, the account's count and the relay's last outcome change with it.
          void qc.invalidateQueries({ queryKey: ["ses"] });
          sent(out.MessageId, form);
        },
      },
    );
  };
  const label = "grid gap-2 text-[14px] font-medium text-bright";
  return (
    <form className="grid gap-5" onSubmit={(e) => (e.preventDefault(), go())} data-testid="send-test-form">
      <label className={label}>
        From
        {from.length > 0 ? (
          <Select value={chosen} onValueChange={(v) => setF({ ...f, from: v })}>
            <SelectTrigger className="w-full bg-card font-mono text-[13.5px]" data-testid="test-from"><SelectValue /></SelectTrigger>
            <SelectContent>{from.map((a) => <SelectItem key={a} value={a} className="font-mono text-[13px]">{a}</SelectItem>)}</SelectContent>
          </Select>
        ) : (
          <span className="text-[13.5px] font-normal text-muted-foreground" data-testid="test-no-identity">No identity yet: make one under Identities first (an address or a domain).</span>
        )}
        <span className="text-[13px] font-normal text-muted-foreground">A verified identity. Addresses and domains from Identities.</span>
      </label>
      <label className={label}>
        To
        <Input type="email" required className="bg-card font-mono text-[13.5px]" placeholder="me+test@gmail.com" value={f.to} onChange={(e) => setF({ ...f, to: e.target.value })} data-testid="test-to" />
        <ToHint relay={settings.relay} to={f.to} />
      </label>
      <label className={label}>
        Subject
        <Input className="bg-card" value={f.subject} onChange={(e) => setF({ ...f, subject: e.target.value })} data-testid="test-subject" />
      </label>
      <label className={label}>
        Text
        <Textarea className="min-h-20 bg-card" value={f.text} onChange={(e) => setF({ ...f, text: e.target.value })} data-testid="test-text" />
      </label>
      {send.isError && <ErrorBlock what="SES refused the send" error={send.error} />}
      <DialogFooter className="border-t pt-5">
        <Button type="button" variant="outline" className="bg-card" onClick={cancel}>Cancel</Button>
        <Button type="submit" disabled={!chosen || !f.to.trim() || send.isPending} data-testid="test-send">
          {send.isPending ? <Loader2Icon className="animate-spin" /> : <SendIcon />} Send test email
        </Button>
      </DialogFooter>
    </form>
  );
}

/** What the relay will do with a copy to the address typed, as it is typed. */
function ToHint({ relay, to }: { relay: Settings["relay"]; to: string }) {
  const fate = relayFate(relay, to);
  const line = (tone: string, icon: React.ReactNode, words: React.ReactNode) => (
    <span className={cn("flex items-center gap-1.5 text-[13px] font-normal", tone)} data-testid="test-to-hint">{icon}<span>{words}</span></span>
  );
  if (fate.will) return line("text-good", <CheckIcon aria-hidden className="size-4" />, <>Matches <span className="font-mono">{fate.pattern}</span>: a copy goes through the relay.</>);
  if (fate.why === "empty") return null;
  if (fate.why === "off") return line("text-muted-foreground", <InfoIcon aria-hidden className="size-4" />, "The relay is off: the message is kept here only.");
  if (fate.why === "simulator") return line("text-muted-foreground", <InfoIcon aria-hidden className="size-4" />, "A mailbox simulator address: it is never relayed.");
  return line("text-warn", <TriangleAlertIcon aria-hidden className="size-4" />, "Not on the allowlist: kept here, and no copy is relayed.");
}

const step = (words: string, dim = false) => (
  <span className={cn("rounded-md border bg-card px-2 py-0.5 font-mono text-[12px]", dim && "border-dashed text-muted-foreground")}>{words}</span>
);

function Chain({ steps }: { steps: { words: string; dim?: boolean }[] }) {
  return (
    <span className="flex flex-wrap items-center gap-1.5" data-testid="test-chain">
      {steps.map((s, i) => (
        <span key={s.words} className="flex items-center gap-1.5">
          {i > 0 && <ArrowRightIcon aria-hidden className="size-3.5 text-muted-foreground" />}
          {step(s.words, s.dim)}
        </span>
      ))}
    </span>
  );
}

function Result({ id, form, settings, again, done }: { id: string; form: Form; settings: Settings; again: () => void; done: () => void }) {
  const [polling, setPolling] = useState(true);
  const message = useMessage(id, { poll: polling });
  const relay = message.data?.relay;
  const settled = message.data !== undefined && relay?.state !== "sending";
  if (settled && polling) setPolling(false);
  const navigate = useNavigate();
  const where = settings.setIn ? "the relay's allow in doze.hcl" : "ses-relay-allow";
  return (
    <div className="grid gap-5" data-testid="send-test-result">
      {message.isError && !message.data ? <ErrorBlock what="The sent message could not be read" error={message.error} /> : <Outcome relay={message.data ? (relay ?? null) : undefined} to={form.to} settings={settings} where={where} />}
      <dl className="grid grid-cols-[minmax(6rem,12rem)_minmax(0,1fr)] text-[13.5px] [&>div:last-child>*]:border-b-0">
        {[["From", form.from], ["To", form.to], ["Subject", form.subject]].map(([k, v]) => (
          <div key={k} className="contents">
            <dt className="border-b py-3 text-muted-foreground">{k}</dt>
            <dd className={cn("border-b py-3 break-words text-bright", k !== "Subject" && "font-mono text-[13px]")}>{v}</dd>
          </div>
        ))}
      </dl>
      <DialogFooter className="border-t pt-5">
        <Button variant="outline" className="bg-card" onClick={() => void navigate({ to: "/resources/$service", params: { service: "ses" }, search: { m: id } as never })} data-testid="test-open">Open in Sent mail</Button>
        <Button variant="outline" className="bg-card" onClick={again} data-testid="test-again">Send another</Button>
        <Button onClick={done} data-testid="test-done">Done</Button>
      </DialogFooter>
    </div>
  );
}

const BOX = { good: "border-good/30 bg-tint-good", warn: "border-warn/30 bg-tint-warn", bad: "border-bad/30 bg-bad/10", note: "border-border bg-well" };

function Outcome({ relay, to, settings, where }: { relay: Relay | null | undefined; to: string; settings: Settings; where: string }) {
  const box = (tone: keyof typeof BOX, icon: React.ReactNode, lead: string, words: React.ReactNode, chain: { words: string; dim?: boolean }[], time?: string) => (
    <div role="status" className={cn("flex items-start gap-3.5 rounded-xl border px-4 py-4 text-[13.5px] leading-[21px]", BOX[tone])} data-testid="test-outcome" data-state={relay?.state ?? (relay === null ? "kept" : "reading")}>
      <span className="flex size-8 shrink-0 items-center justify-center rounded-lg border bg-card">{icon}</span>
      <span className="grid min-w-0 gap-2.5">
        <span><strong className="font-semibold text-bright">{lead}</strong> {words}</span>
        <Chain steps={chain} />
        {time && <span className="text-[12.5px] text-muted-foreground tabular-nums">{time}</span>}
      </span>
    </div>
  );
  const at = (iso: string) => new Date(iso).toLocaleTimeString("en-GB", { hour12: false });
  const base = [{ words: "SendEmail" }, { words: "kept" }];
  const server = settings.relay ? `${settings.relay.host}:${settings.relay.port}` : "";
  if (relay === undefined) return box("note", <Loader2Icon aria-hidden className="size-4 animate-spin text-muted-foreground" />, "Sent.", "Reading what became of it…", base);
  if (relay === null) return box("note", <InfoIcon aria-hidden className="size-4 text-muted-foreground" />, "Kept here only.", "The relay is off, so nothing left this machine. The message is in Sent mail.", base);
  if (relay.state === "sending") return box("note", <Loader2Icon aria-hidden className="size-4 animate-spin text-muted-foreground" />, "Sending through the relay.", <>A copy is on its way through <span className="font-mono">{server}</span>.</>, [...base, { words: "relay: sending" }]);
  if (relay.state === "sent") return box("good", <CheckIcon aria-hidden className="size-4 text-good" />, "Sent through the relay.", <>Kept here, and a copy went through <span className="font-mono">{server}</span> to <span className="font-mono">{relay.to.join(", ")}</span>.</>, [...base, { words: "relay: sending" }, { words: "relay: sent" }], at(relay.timestamp));
  if (relay.state === "failed") return box("bad", <CircleAlertIcon aria-hidden className="size-4 text-bad" />, "Kept, not relayed.", <>The relay refused the copy: {relay.error ?? "no reason given"}.</>, [...base, { words: "relay: sending" }, { words: "relay: failed" }], at(relay.timestamp));
  const sim = simulated(to);
  return box(
    "warn",
    <TriangleAlertIcon aria-hidden className="size-4 text-warn" />,
    "Kept, not relayed.",
    sim ? <><span className="font-mono">{to}</span> is a mailbox simulator address: it is never relayed.</> : <><span className="font-mono">{to}</span> is not on the allowlist, so no copy left this machine. Add a pattern to <span className="font-mono">{where}</span> to send to it.</>,
    [...base, { words: "relay: skipped", dim: true }],
  );
}
