// One sent message (`/resources/ses/sent/<id>`, the address doze-cloud logs for each send): who it went to, what became of it
// (its events, and the relay's copy), the message itself (HTML in a sandboxed frame, text, headers, raw) and its attachments,
// and the bounce or complaint a real mailbox could have answered with.
import { InboxIcon } from "lucide-react";
import { ErrorBlock } from "@doze/ui/components/app/alert";
import { EmptyState } from "@doze/ui/components/app/empty-state";
import { PageHeader } from "@doze/ui/components/app/page-header";
import { StatusDot } from "@doze/ui/components/app/status-dot";
import { Skeleton } from "@doze/ui/components/ui/skeleton";
import { useServiceCrumbs } from "../../../kit";
import type { OwnProps } from "../deep/registry";
import { HINT } from "../index-page";
import { Card, Summary } from "../iam/parts";
import { useMessage } from "./api";
import { type Message, outcomeOf, senderOf, sizeWords } from "./model";
import { when } from "./parts";
import { Attachments, Events, LinksNote, MessageViews } from "./views";

export function MessagePage({ name }: OwnProps) {
  const id = name ?? "";
  const message = useMessage(id);
  const crumbs = [...useServiceCrumbs("ses"), { label: "Sent mail", to: "/resources/ses" }];
  const m = message.data;
  return (
    <>
      <PageHeader title={m ? m.subject || "(no subject)" : "Message"} crumbs={crumbs} titleExtra={m && <StatusDot tone={outcomeOf(m.outcome).tone}>{outcomeOf(m.outcome).word}</StatusDot>} sub={<span className="font-mono text-[13px]">{id}</span>} />
      {message.isError && !m ? (
        <EmptyStateOr error={message.error} retry={() => void message.refetch()} fetching={message.isFetching} />
      ) : !m ? (
        <Skeleton className="h-96 rounded-[var(--radius-card)]" />
      ) : (
        <Body m={m} />
      )}
    </>
  );
}

function EmptyStateOr({ error, retry, fetching }: { error: unknown; retry: () => void; fetching: boolean }) {
  const gone = (error as { status?: number })?.status === 404;
  if (gone) {
    return (
      <EmptyState icon={InboxIcon} title="Not kept">
        This message is not kept any more: it was deleted, or newer mail pushed it out (the newest 1,000 messages or 50 MB are kept).
      </EmptyState>
    );
  }
  return <ErrorBlock what="The message could not be read" error={error as Error} hint={HINT} onRetry={retry} retrying={fetching} />;
}

function Body({ m }: { m: Message }) {
  const list = (xs: string[]) => (xs.length ? <span className="font-mono text-[13px]">{xs.join(", ")}</span> : <span className="text-muted-foreground">–</span>);
  const tags = Object.entries(m.tags);
  return (
    <div className="grid gap-2">
      <Summary
        columns={2}
        facts={[
          { label: "From", value: list([senderOf(m)]) },
          { label: "To", value: list(m.to) },
          { label: "Cc", value: list(m.cc) },
          { label: "Bcc", value: list(m.bcc) },
          { label: "Reply to", value: list(m.replyTo) },
          { label: "Sent", value: `${when(m.timestamp)} (${m.region})` },
          { label: "Call", value: <span className="font-mono text-[13px]">{m.api}</span> },
          { label: "Template", value: m.template ? <span className="font-mono text-[13px]">{m.template}</span> : <span className="text-muted-foreground">–</span> },
          { label: "Configuration set", value: m.configurationSet ? <span className="font-mono text-[13px]">{m.configurationSet}</span> : <span className="text-muted-foreground">–</span> },
          { label: "Tags", value: tags.length ? <span className="font-mono text-[13px]">{tags.map(([k, v]) => `${k}=${v}`).join(", ")}</span> : <span className="text-muted-foreground">–</span> },
          { label: "Size", value: sizeWords(m.size) },
        ]}
      />
      <Card title="The message" testId="message-card">
        <MessageViews m={m} />
        <LinksNote m={m} />
        <Attachments m={m} />
      </Card>
      <Events m={m} />
    </div>
  );
}
