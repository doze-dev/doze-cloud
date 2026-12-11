// SES's own page (`/resources/ses`): the ways to the identities, templates, configuration sets and suppression list; what is kept,
// the sandbox and the relay in one strip; the mail the app sent as a reader (reader.tsx) and the account with the relay
// (account.tsx), each under its own tab.
import { Link, useNavigate, useSearch } from "@tanstack/react-router";
import { FileTextIcon, MailIcon, SettingsIcon, ShieldOffIcon } from "lucide-react";
import { PageHeader } from "@doze/ui/components/app/page-header";
import { StatStrip } from "@doze/ui/components/app/stat";
import { Tabs, TabsList, TabsTrigger } from "@doze/ui/components/ui/tabs";
import { useServiceCrumbs } from "../../../kit";
import { AccountTab } from "./account";
import { useSettings } from "./api";
import { SentMail } from "./reader";

const KINDS = [
  { id: "identities", label: "Identities", icon: MailIcon, words: "who may send" },
  { id: "templates", label: "Templates", icon: FileTextIcon, words: "messages with placeholders" },
  { id: "configuration-sets", label: "Configuration sets", icon: SettingsIcon, words: "where events go" },
  { id: "suppressed", label: "Suppression list", icon: ShieldOffIcon, words: "addresses not sent to" },
] as const;

export function Overview() {
  const search = useSearch({ strict: false }) as { tab?: string };
  const navigate = useNavigate();
  const tab = search.tab === "account" ? "account" : "sent";
  const go = (t: string) => void navigate({ to: "/resources/$service", params: { service: "ses" }, search: (t === "sent" ? {} : { tab: t }) as never });
  const s = useSettings().data;
  return (
    <>
      <PageHeader title="SES" crumbs={useServiceCrumbs("ses")} sub="Email your app sends, kept here to read: nothing is delivered unless you set up the relay." />
      <nav className="mb-6 grid gap-3 sm:grid-cols-2 lg:grid-cols-4" aria-label="SES resources">
        {KINDS.map((k) => (
          <Link key={k.id} to="/resources/$service/$second" params={{ service: "ses", second: k.id }} search={{}} className="grid gap-1 rounded-xl border bg-card p-4 outline-none hover:bg-accent focus-visible:ring-[3px] focus-visible:ring-ring/50" data-testid={`ses-${k.id}`}>
            <span className="flex items-center gap-2 text-[14.5px] font-medium text-bright"><k.icon aria-hidden className="size-4 text-muted-foreground" />{k.label}</span>
            <span className="text-[13px] text-muted-foreground">{k.words}</span>
          </Link>
        ))}
      </nav>
      {s && (
        <StatStrip
          dense
          className="mb-8"
          stats={[
            { label: "Kept", value: String(s.kept), unit: `of ${s.maxMessages.toLocaleString("en-GB")}`, ch: 6 },
            { label: "Sandbox", value: s.sandbox ? "On" : "Off", unit: s.sandbox ? "verified recipients, 200 a day" : "any recipient", ch: 3 },
            { label: "Relay", value: s.relay ? "On" : "Off", unit: s.relay ? `${s.relay.host}:${s.relay.port}` : "nothing leaves this machine", ch: 3 },
          ]}
        />
      )}
      <Tabs value={tab} onValueChange={go} className="mb-6 gap-0">
        <TabsList variant="line" className="h-11 w-full justify-start gap-2 rounded-none border-b p-0" aria-label="SES">
          <TabsTrigger value="sent" className="h-11 flex-none px-3 text-[14px] after:bottom-[-1px]" data-testid="tab-sent">Sent mail</TabsTrigger>
          <TabsTrigger value="account" className="h-11 flex-none px-3 text-[14px] after:bottom-[-1px]" data-testid="tab-account">Account</TabsTrigger>
        </TabsList>
      </Tabs>
      {tab === "sent" ? <SentMail /> : <AccountTab />}
    </>
  );
}
