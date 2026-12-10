// A template's Preview tab: the template as SES renders it with the data you type (TestRenderEmailTemplate, asked again as you
// type), beside its subject, text and HTML, which you can change and save (UpdateEmailTemplate). The HTML is shown in a frame
// with no script and no image from the network (the console's own policy holds in it).
import { useMemo, useState } from "react";
import { Button } from "@doze/ui/components/ui/button";
import { Input } from "@doze/ui/components/ui/input";
import { Textarea } from "@doze/ui/components/ui/textarea";
import { useDebounced } from "../../../kit/debounce";
import { useOp, useOpRead } from "../deep/api";
import type { DeepProps } from "../deep/registry";
import { Card } from "../iam/parts";
import { readRendered, sampleData } from "./rendered";

type Content = { Subject?: string; Text?: string; Html?: string };

export function TemplatePreview({ d }: DeepProps) {
  const t = { service: "ses", kind: "templates", name: d.name };
  const stored = useOpRead<{ TemplateContent: Content }>(t, "GetEmailTemplate", {});
  const content = stored.data?.TemplateContent;
  if (!content) return <p className="text-[13.5px] text-muted-foreground">Reading the template…</p>;
  return <Editor t={t} content={content} />;
}

function Editor({ t, content }: { t: { service: string; kind: string; name: string }; content: Content }) {
  const [draft, setDraft] = useState<Content>(content);
  const [data, setData] = useState(() => JSON.stringify(sampleData(content.Subject, content.Text, content.Html), null, 2));
  const save = useOp<unknown, { TemplateContent: Content }>(t, "UpdateEmailTemplate");
  const typed = useDebounced(data, 300);
  const valid = useMemo(() => {
    try {
      JSON.parse(typed.value);
      return true;
    } catch {
      return false;
    }
  }, [typed.value]);
  const rendered = useOpRead<{ RenderedTemplate: string }>(t, "TestRenderEmailTemplate", { TemplateData: typed.value }, valid);
  const changed = draft.Subject !== content.Subject || draft.Text !== content.Text || draft.Html !== content.Html;
  const r = rendered.data ? readRendered(rendered.data.RenderedTemplate) : null;
  const refusal = rendered.error as { body?: { message?: string } } | null;
  return (
    <div className="grid gap-6 xl:grid-cols-2">
      <Card title="Template" lede="Placeholders are filled from the data: {{name}}, {{#if vip}}…{{/if}}, {{#each items}}…{{/each}}." testId="template-edit">
        <label className="grid gap-1.5 text-[13px] text-muted-foreground">Subject<Input className="bg-card font-mono" value={draft.Subject ?? ""} onChange={(e) => setDraft({ ...draft, Subject: e.target.value })} data-testid="edit-subject" /></label>
        <label className="grid gap-1.5 text-[13px] text-muted-foreground">Text<Textarea className="min-h-28 bg-card font-mono text-[13px]" value={draft.Text ?? ""} onChange={(e) => setDraft({ ...draft, Text: e.target.value })} data-testid="edit-text" /></label>
        <label className="grid gap-1.5 text-[13px] text-muted-foreground">HTML<Textarea className="min-h-40 bg-card font-mono text-[13px]" value={draft.Html ?? ""} onChange={(e) => setDraft({ ...draft, Html: e.target.value })} data-testid="edit-html" /></label>
        <div className="flex items-center gap-3">
          <Button size="sm" disabled={!changed || save.isPending} onClick={() => save.mutate({ TemplateContent: draft }, { onSuccess: () => void rendered.refetch() })} data-testid="template-save">Save</Button>
          {changed && <span className="text-[13px] text-muted-foreground">The preview shows the saved template: save to see your changes.</span>}
          {save.isError && <span className="text-[13px] text-bad">{(save.error as Error).message}</span>}
        </div>
        <label className="grid gap-1.5 text-[13px] text-muted-foreground">Data (JSON)<Textarea className="min-h-28 bg-card font-mono text-[13px]" value={data} onChange={(e) => setData(e.target.value)} aria-invalid={!valid} data-testid="template-data" /></label>
        {!valid && <span className="text-[13px] text-bad">The data is not JSON yet.</span>}
      </Card>
      <Card title="Preview" lede="As SES renders it for a send with this data." testId="template-preview">
        {refusal && valid ? (
          <p className="text-[13.5px] text-bad" data-testid="render-refused">{refusal.body?.message ?? (rendered.error as Error).message}</p>
        ) : r ? (
          <>
            <p className="text-[14px]"><span className="text-muted-foreground">Subject: </span><span className="font-medium text-bright" data-testid="render-subject">{r.subject}</span></p>
            {r.html !== null && <iframe title="The rendered HTML" srcDoc={r.html} sandbox="" className="h-[420px] w-full rounded-[var(--radius-card)] border bg-white" data-testid="render-html" />}
            {r.text !== null && <pre className="rounded-[var(--radius-field)] border bg-muted p-3 font-mono text-[13px] whitespace-pre-wrap" data-testid="render-text">{r.text}</pre>}
          </>
        ) : (
          <p className="text-[13.5px] text-muted-foreground">Rendering…</p>
        )}
      </Card>
    </div>
  );
}
