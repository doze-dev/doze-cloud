// The dialogs of a WebSocket integration, over the Integrations page: Edit (UpdateIntegration, the maps sent whole) and Create integration
// response (CreateIntegrationResponse: a key, the expression that picks a template, the templates). Each shows the call it makes.
import { useState } from "react";
import { Alert, errorWords } from "@doze/ui/components/app/alert";
import { Button } from "@doze/ui/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@doze/ui/components/ui/dialog";
import { Input } from "@doze/ui/components/ui/input";
import { CallPanel, Field, RuleHelp } from "../../../kit";
import { HTTP, useWrite } from "./api";
import { sdkShown } from "./calls";
import { useWhere } from "./parts";
import type { HttpIntegration } from "./types";
import { TemplateRows, WsRequestFields, WsTargetFields } from "./ws-integration-fields";
import { type WsForm, type WsResponseForm, emptyWsResponse, fromWs, wsProblem, wsResponseInput, wsResponseProblem, wsUpdateInput } from "./ws-model";

function Frame({ title, description, children, onClose, call, problem, pending, submit, failed, onSubmit, testId }: { title: string; description: React.ReactNode; children: React.ReactNode; onClose: () => void; call: { operation: string; input: object }; problem: string | null; pending: boolean; submit: string; failed: { code: string; message: string } | null; onSubmit: () => void; testId: string }) {
  const [tried, setTried] = useState(false);
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="max-h-[90vh] overflow-y-auto sm:max-w-[760px]" data-testid={testId}>
        <DialogHeader><DialogTitle className="text-[21px] font-semibold">{title}</DialogTitle><DialogDescription className="text-[14px] leading-[22px]">{description}</DialogDescription></DialogHeader>
        <form className="grid gap-5" noValidate onSubmit={(e) => { e.preventDefault(); setTried(true); if (!problem) onSubmit(); }}>
          {children}
          {tried && problem && <p className="text-[13px] text-bad" role="alert" data-testid={`${testId}-problem`}>{problem}</p>}
          {failed && <Alert tone="bad" title={`${call.operation} was refused${failed.code ? `: ${failed.code}` : ""}`} testId={`${testId}-error`}>{failed.message}</Alert>}
          <CallPanel request={{ service: "apigatewayv2", operation: call.operation, input: call.input }} shown={sdkShown} showInput testId={`${testId}-call`} />
          <DialogFooter>
            <Button type="button" variant="outline" className="bg-card" onClick={onClose}>Cancel</Button>
            <Button type="submit" disabled={pending} data-testid={`${testId}-submit`}>{pending ? "Saving…" : submit}</Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

export function WsIntegrationEdit({ api, integration, onClose }: { api: string; integration: HttpIntegration; onClose: () => void }) {
  const where = useWhere();
  const [f, setF] = useState<WsForm>(() => fromWs(integration));
  const save = useWrite(HTTP, "UpdateIntegration");
  const set = (p: Partial<WsForm>) => { setF((x) => ({ ...x, ...p })); save.reset(); };
  const problem = wsProblem(f);
  const input = wsUpdateInput(api, integration.integrationId, f, where);
  const failed = save.error ? errorWords(save.error) : null;
  return (
    <Frame title="Edit integration" description={<>What integration <span className="font-mono">{integration.integrationId}</span> sends each message to, and how the message is mapped first. Its type stays <span className="font-mono">{integration.integrationType}</span>{f.kind === "http" ? ", or switches between HTTP and HTTP proxy" : ""}.</>} onClose={onClose} call={{ operation: "UpdateIntegration", input }} problem={problem} pending={save.isPending} submit="Save changes" failed={failed ? { code: failed.code ?? "", message: failed.message } : null} onSubmit={() => save.mutate(input as never, { onSuccess: onClose })} testId="ws-integration-dialog">
      <WsTargetFields f={f} set={set} region={where.region} />
      {f.kind !== "lambda" && <WsRequestFields f={f} set={set} />}
      <RuleHelp>The templates and parameters are sent whole: one removed here is removed from the integration.</RuleHelp>
    </Frame>
  );
}

export function WsResponseCreate({ api, integration, have, onClose }: { api: string; integration: string; have: string[]; onClose: () => void }) {
  const [f, setF] = useState<WsResponseForm>(() => ({ ...emptyWsResponse(), key: have.includes("$default") ? "/2\\d\\d/" : "$default" }));
  const make = useWrite(HTTP, "CreateIntegrationResponse");
  const input = wsResponseInput(api, integration, f);
  const failed = make.error ? errorWords(make.error) : null;
  const set = (p: Partial<WsResponseForm>) => { setF((x) => ({ ...x, ...p })); make.reset(); };
  return (
    <Frame title="Create integration response" description="How the backend's answer is mapped before the route sends it back: picked by the answer's status, its body by a template." onClose={onClose} call={{ operation: "CreateIntegrationResponse", input }} problem={wsResponseProblem(f, have)} pending={make.isPending} submit="Create response" failed={failed ? { code: failed.code ?? "", message: failed.message } : null} onSubmit={() => make.mutate(input as never, { onSuccess: onClose })} testId="ws-response-dialog">
      <Field label="Response key" help={<><span className="font-mono">$default</span> catches every answer no other key fits; a status such as <span className="font-mono">404</span> fits that status; a pattern between slashes such as <span className="font-mono">{"/4\\d\\d/"}</span> fits the statuses it matches.</>}>{(id) => <Input id={id} value={f.key} onChange={(e) => set({ key: e.target.value })} className="font-mono" autoComplete="off" spellCheck={false} data-testid="ws-response-key" />}</Field>
      <Field label="Template selection expression" optional help={<>Picks the response template by key, such as <span className="font-mono">$request.body.kind</span> (read in the answer); <span className="font-mono">$default</span> is used when nothing else fits.</>}>{(id) => <Input id={id} value={f.selection} onChange={(e) => set({ selection: e.target.value })} placeholder="\$default" className="font-mono" autoComplete="off" spellCheck={false} data-testid="ws-response-selection" />}</Field>
      <div className="grid gap-2"><span className="text-[14px] leading-none font-medium text-bright">Response templates <span className="font-normal text-muted-foreground">optional</span></span><TemplateRows rows={f.templates} onChange={(templates) => set({ templates })} testId="ws-response-templates" /><RuleHelp>A template reads the answer as <span className="font-mono">$input.body</span> and <span className="font-mono">$input.path(&apos;$.x&apos;)</span>. With no template the answer is sent back as it came.</RuleHelp></div>
    </Frame>
  );
}
