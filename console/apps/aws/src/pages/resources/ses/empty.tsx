// Sent mail with nothing kept: what to do to see some, from a shell and from a test (docs/aws/ses.md's own lines), with this
// doze-cloud's address in them.
import { InboxIcon } from "lucide-react";
import { Callout } from "@doze/ui/components/app/callout";
import { CodeBlock } from "@doze/ui/components/app/code-block";
import { CopyButton } from "@doze/ui/components/app/copy-button";
import { EmptyState } from "@doze/ui/components/app/empty-state";
import { useAbout } from "../../../api/queries";

/** The two snippets, with `endpoint` the address SDKs reach doze-cloud at. */
export function snippets(endpoint: string): { shell: string; test: string } {
  return {
    shell: [
      "# point the AWS CLI at doze-cloud, make a sender, send one message",
      'eval "$(doze-cloud aws env)"',
      "aws sesv2 create-email-identity --email-identity market.example",
      "aws sesv2 send-email --from-email-address hello@market.example \\",
      "  --destination ToAddresses=ann@example.net \\",
      `  --content 'Simple={Subject={Data=Hello},Body={Text={Data="Open https://web.market.doze/verify?t=abc"}}}'`,
    ].join("\n"),
    test: [
      "// the newest message to ann@example.net; GET …/messages/<id> gives its text and HTML",
      `const res = await fetch("${endpoint}/_doze/ses/messages?to=ann@example.net&limit=1");`,
      "const { messages } = await res.json();",
    ].join("\n"),
  };
}

function Snippet({ title, text, testId }: { title: string; text: string; testId: string }) {
  return (
    <section className="overflow-hidden rounded-[var(--radius-card)] border bg-card" aria-label={title} data-testid={testId}>
      <div className="flex items-center justify-between gap-3 border-b px-5 py-3">
        <h3 className="text-[14.5px] font-semibold text-bright">{title}</h3>
        <CopyButton text={text} what={title} />
      </div>
      <CodeBlock text={text} wrap={false} max="max-h-none" className="rounded-none border-0" />
    </section>
  );
}

export function EmptyMail({ sandbox = false }: { sandbox?: boolean }) {
  const endpoint = useAbout().data?.endpoint ?? "http://127.0.0.1:4566";
  const s = snippets(endpoint.replace(/\/$/, ""));
  return (
    <div className="grid gap-4" data-testid="sent-empty">
      <EmptyState icon={InboxIcon} title="Nothing sent yet">
        Mail your app sends through SES shows here within 3 seconds, grouped by recipient. Send one from a shell or your app to see it.
      </EmptyState>
      <Snippet title="Send one from a shell" text={s.shell} testId="snippet-shell" />
      <Snippet title="Read it from a test" text={s.test} testId="snippet-test" />
      <Callout tone="note">
        Locally an identity is verified the moment it is made{sandbox ? ", and the account is in the sandbox (--ses-sandbox): recipients must be verified too." : ", and the account is out of the sandbox: any recipient is accepted."} Addresses at{" "}
        <span className="font-mono">simulator.amazonses.com</span> bounce or complain as they do on AWS. More in <span className="font-mono">docs/aws/ses.md</span>.
      </Callout>
    </div>
  );
}
