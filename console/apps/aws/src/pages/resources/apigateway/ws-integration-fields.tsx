// The fields of a WebSocket integration (Create integration and its Edit dialog): what the message goes to, and for a mapped integration
// (`HTTP`, `AWS`) the request templates with the expression that picks one, what is done when none is picked, and the request parameters.
import { PlusIcon, XIcon } from "lucide-react";
import { Button } from "@doze/ui/components/ui/button";
import { Input } from "@doze/ui/components/ui/input";
import { Label } from "@doze/ui/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@doze/ui/components/ui/select";
import { Switch } from "@doze/ui/components/ui/switch";
import { Textarea } from "@doze/ui/components/ui/textarea";
import { Field, FunctionPicker, RolePicker, RuleHelp } from "../../../kit";
import { AwsTargetFields } from "./aws-target-fields";
import { type KeyText, type WsForm, type WsParam, type WsPassthrough, WS_METHODS, WS_PASSTHROUGH, mapsMessage, rowId } from "./ws-model";

export const PASS_WORDS: Record<WsPassthrough, string> = { WHEN_NO_MATCH: "Pass the message on as it is when no template is picked", WHEN_NO_TEMPLATES: "Pass it on only when the integration has no template", NEVER: "Never: a message no template is picked for fails" };

/** Rows of a key and a template (request templates, response templates). */
export function TemplateRows({ rows, onChange, keyPlaceholder = "$default", testId }: { rows: KeyText[]; onChange: (rows: KeyText[]) => void; keyPlaceholder?: string; testId: string }) {
  const set = (id: number, p: Partial<KeyText>) => onChange(rows.map((x) => (x.id === id ? { ...x, ...p } : x)));
  return (
    <div className="grid gap-3" data-testid={testId}>
      {rows.map((t) => (
        <div key={t.id} className="grid gap-2 rounded-[var(--radius-field)] border p-3" data-testid={`${testId}-row`}>
          <div className="flex items-center gap-2"><Input value={t.key} onChange={(e) => set(t.id, { key: e.target.value })} placeholder={keyPlaceholder} aria-label="Template key" className="font-mono" autoComplete="off" spellCheck={false} data-testid={`${testId}-key`} /><Button type="button" variant="ghost" size="icon" aria-label="Remove template" onClick={() => onChange(rows.filter((x) => x.id !== t.id))}><XIcon /></Button></div>
          <Textarea value={t.text} onChange={(e) => set(t.id, { text: e.target.value })} rows={4} aria-label="Template" placeholder={'{"id": "$input.path(\'$.id\')"}'} className="font-mono text-[12.5px]" spellCheck={false} data-testid={`${testId}-text`} />
        </div>
      ))}
      <div><Button type="button" variant="outline" size="sm" className="bg-card" onClick={() => onChange([...rows, { id: rowId(), key: rows.length === 0 ? "$default" : "", text: "" }])} data-testid={`${testId}-add`}><PlusIcon /> Add template</Button></div>
    </div>
  );
}

function ParamRows({ rows, onChange }: { rows: WsParam[]; onChange: (rows: WsParam[]) => void }) {
  const set = (id: number, p: Partial<WsParam>) => onChange(rows.map((x) => (x.id === id ? { ...x, ...p } : x)));
  return (
    <div className="grid gap-3" data-testid="ws-params">
      {rows.length === 0 && <p className="text-[13.5px] text-muted-foreground">No parameter is mapped.</p>}
      {rows.map((p) => (
        <div key={p.id} className="grid items-center gap-2 sm:grid-cols-[9rem_minmax(0,1fr)_minmax(0,1.4fr)_auto]" data-testid="ws-param-row">
          <Select value={p.where} onValueChange={(w) => set(p.id, { where: w as WsParam["where"] })}><SelectTrigger className="w-full bg-card" aria-label="Where" data-testid="ws-param-where"><SelectValue /></SelectTrigger><SelectContent><SelectItem value="header">Header</SelectItem><SelectItem value="querystring">Query string</SelectItem></SelectContent></Select>
          <Input value={p.name} onChange={(e) => set(p.id, { name: e.target.value })} placeholder="X-Connection" aria-label="Name" className="font-mono" autoComplete="off" spellCheck={false} data-testid="ws-param-name" />
          <Input value={p.from} onChange={(e) => set(p.id, { from: e.target.value })} placeholder="context.connectionId" aria-label="Mapped from" className="font-mono" autoComplete="off" spellCheck={false} data-testid="ws-param-from" />
          <Button type="button" variant="ghost" size="icon" aria-label="Remove parameter" onClick={() => onChange(rows.filter((x) => x.id !== p.id))}><XIcon /></Button>
        </div>
      ))}
      <div><Button type="button" variant="outline" size="sm" className="bg-card" onClick={() => onChange([...rows, { id: rowId(), where: "header", name: "", from: "" }])} data-testid="ws-param-add"><PlusIcon /> Add parameter</Button></div>
      <RuleHelp>A value is <span className="font-mono">route.request.header.name</span>, <span className="font-mono">route.request.querystring.name</span>, <span className="font-mono">route.request.body.path</span> (of a JSON message), <span className="font-mono">context.connectionId</span> and the rest of the context, <span className="font-mono">stageVariables.name</span>, or a constant in single quotes.</RuleHelp>
    </div>
  );
}

/** The backend fields: a function, an endpoint (with the proxy switch), or a service. */
export function WsTargetFields({ f, set, region, error }: { f: WsForm; set: (p: Partial<WsForm>) => void; region: string; error?: string }) {
  if (f.kind === "lambda") return <Field label="Lambda function" error={error?.startsWith("Choose") ? error : undefined} hint={<>The function&apos;s name, in {region}. It is sent each message as an event, with the connection&apos;s ID.</>}>{(id) => <FunctionPicker id={id} by="name" value={f.fn} onChange={(fn) => set({ fn })} />}</Field>;
  if (f.kind === "aws") {
    return (
      <>
        <AwsTargetFields value={f.aws} onChange={(p) => set({ aws: { ...f.aws, ...p } })} verb={f.aws.awsMethod || "GET"} resourcePath="/" maps={false} error={error} />
        <Field label="Execution role" optional>{(id) => <RolePicker id={id} by="name" value={f.role} onChange={(role) => set({ role })} />}</Field>
      </>
    );
  }
  return (
    <>
      <div className="grid items-start gap-4 sm:grid-cols-[10rem_minmax(0,1fr)]">
        <Field label="HTTP method">
          {(id) => (
            <Select value={f.method} onValueChange={(method) => set({ method })}>
              <SelectTrigger id={id} className="w-full bg-card font-mono" data-testid="ws-method"><SelectValue /></SelectTrigger>
              <SelectContent>{WS_METHODS.map((m) => <SelectItem key={m} value={m} className="font-mono">{m}</SelectItem>)}</SelectContent>
            </Select>
          )}
        </Field>
        <Field label="Endpoint URL" error={error?.startsWith("Enter the endpoint") ? error : undefined} help={<>A <span className="font-mono">{"${stageVariables.name}"}</span> is filled from the stage.</>}>{(id) => <Input id={id} value={f.url} onChange={(e) => set({ url: e.target.value })} placeholder="https://chat.market.example.com/messages" className="font-mono" autoComplete="off" spellCheck={false} data-testid="ws-url" />}</Field>
      </div>
      <div className="flex items-start gap-3">
        <Switch id="ws-proxy" checked={f.proxy} onCheckedChange={(proxy) => set({ proxy })} className="mt-0.5" data-testid="ws-proxy" />
        <div className="grid gap-0.5"><Label htmlFor="ws-proxy">HTTP proxy integration</Label><p className="text-[13px] text-muted-foreground">On (<span className="font-mono">HTTP_PROXY</span>): the message is the request&apos;s body and the endpoint&apos;s answer is sent back as it is. Off (<span className="font-mono">HTTP</span>): the message is mapped by a request template first, and the answer by an integration response.</p></div>
      </div>
    </>
  );
}

/** The request mapping: templates and how one is picked, passthrough, parameters, timeout. */
export function WsRequestFields({ f, set, error }: { f: WsForm; set: (p: Partial<WsForm>) => void; error?: string }) {
  return (
    <>
      {mapsMessage(f) && (
        <>
          <Field label="Template selection expression" optional help={<>Picks the request template by key: <span className="font-mono">$request.body.action</span> reads the message, <span className="font-mono">\$default</span> always picks the <span className="font-mono">$default</span> template, which is also used when no other key fits.</>}>
            {(id) => <Input id={id} value={f.selection} onChange={(e) => set({ selection: e.target.value })} placeholder="\$default" className="font-mono" autoComplete="off" spellCheck={false} data-testid="ws-selection" />}
          </Field>
          <div className="grid gap-2"><span className="text-[14px] leading-none font-medium text-bright">Request templates</span><TemplateRows rows={f.templates} onChange={(templates) => set({ templates })} testId="ws-templates" /></div>
          <Field label="When no template is picked">
            {(id) => (
              <Select value={f.passthrough} onValueChange={(v) => set({ passthrough: v as WsPassthrough })}>
                <SelectTrigger id={id} className="w-full bg-card" data-testid="ws-passthrough"><SelectValue /></SelectTrigger>
                <SelectContent>{WS_PASSTHROUGH.map((p) => <SelectItem key={p} value={p}>{PASS_WORDS[p]}</SelectItem>)}</SelectContent>
              </Select>
            )}
          </Field>
        </>
      )}
      {f.kind !== "lambda" && <div className="grid gap-2"><span className="text-[14px] leading-none font-medium text-bright">Request parameters <span className="font-normal text-muted-foreground">optional</span></span><ParamRows rows={f.params} onChange={(params) => set({ params })} /></div>}
      <Field label="Timeout" optional error={error?.startsWith("A timeout") ? error : undefined} help="Milliseconds, from 50 to 29,000. Empty: 29 seconds.">{(id) => <div className="flex items-center gap-3"><Input id={id} value={f.timeout} onChange={(e) => set({ timeout: e.target.value })} inputMode="numeric" placeholder="29000" className="w-36 font-mono" data-testid="ws-timeout" /><span className="text-[13.5px] text-muted-foreground">ms</span></div>}</Field>
    </>
  );
}
