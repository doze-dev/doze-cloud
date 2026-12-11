// Create integration of a WebSocket API (apigateway__http-route-integration, Create, on a WebSocket API): a Lambda function, an HTTP
// endpoint (proxied as it is, or mapped by templates) or a service doze-cloud runs, the request mapping, and the route to attach it to.
import { useMemo, useState } from "react";
import { Alert } from "@doze/ui/components/app/alert";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@doze/ui/components/ui/select";
import { ApiFailure } from "@doze/ui/lib/api";
import { Field, FormPage, FormSection, RadioCards } from "../../../kit";
import { HTTP, runCalls, useRefreshReads, useRoutes, useWrite } from "./api";
import { sdkShown } from "./calls";
import { useWhere } from "./parts";
import type { HttpIntegration } from "./types";
import { WsRequestFields, WsTargetFields } from "./ws-integration-fields";
import { type WsForm, type WsKind, emptyWs, mapsMessage, wsCreateInput, wsProblem } from "./ws-model";

const NONE = "__none__";

export function WsIntegrationCreate({ api, apiName, route, crumbs, onClose }: { api: string; apiName: string; route: string | undefined; crumbs: { label: string; to: string }[]; onClose: (created?: string, attached?: string) => void }) {
  const where = useWhere();
  const refresh = useRefreshReads();
  const routes = useRoutes(api).data?.items ?? [];
  const [f, setF] = useState<WsForm>(emptyWs);
  const [attach, setAttach] = useState(route ?? NONE);
  const [tried, setTried] = useState(false);
  const [late, setLate] = useState<string | null>(null);
  const make = useWrite<HttpIntegration>(HTTP, "CreateIntegration");
  const problem = wsProblem(f);
  const input = useMemo(() => wsCreateInput(api, f, where), [api, f, where]);
  const failure = make.error instanceof ApiFailure ? { code: make.error.code, message: make.error.message } : null;
  const target = routes.find((r) => r.routeId === attach);
  const set = (patch: Partial<WsForm>) => { setF((x) => ({ ...x, ...patch })); make.reset(); setLate(null); };
  const error = tried ? (problem ?? undefined) : undefined;
  const submit = () => {
    setTried(true);
    if (problem) return;
    make.mutate(input as never, {
      onSuccess: async (made) => {
        if (target) {
          try { await runCalls(HTTP, [{ operation: "UpdateRoute", input: { ApiId: api, RouteId: target.routeId, target: `integrations/${made.integrationId}` } }]); } catch (e) { refresh(); setLate(e instanceof Error ? e.message : String(e)); return; }
        }
        refresh();
        onClose(made.integrationId, target?.routeKey);
      },
    });
  };
  return (
    <FormPage
      shown={sdkShown}
      title="Create integration"
      sub="An integration is what a route's messages go to: a Lambda function, an HTTP endpoint or a service doze-cloud runs."
      titleExtra={<span className="font-mono text-[13px] text-muted-foreground">{apiName}</span>}
      crumbs={[...crumbs, { label: "Integrations", to: `/resources/apigateway/apis/${api}?tab=integrations` }, { label: "Create integration", to: `/resources/apigateway/apis/${api}?do=create-integration` }]}
      request={{ service: "apigatewayv2", operation: "CreateIntegration", input }}
      requests={[{ service: "apigatewayv2", operation: "CreateIntegration", input }, ...(target ? [{ service: "apigatewayv2", operation: "UpdateRoute", input: { ApiId: api, RouteId: target.routeId, target: "integrations/<integration ID>" } }] : [])]}
      showInput
      refusal={failure}
      callNote={mapsMessage(f) ? <>The answer is mapped by the integration&apos;s responses, which are made after it, on the Integrations page.{target ? " The route is attached in a second call." : ""}</> : target ? <>The route is attached in a second call, with the new integration&apos;s ID.</> : undefined}
      banner={failure || late ? <Alert tone="bad" title={late ? "The integration was made, but the route was not attached." : "The integration wasn't created."} testId="create-refused">{failure ? <>CreateIntegration answered <span className="font-mono font-semibold text-bright">{failure.code}</span>: “{failure.message}”</> : late}</Alert> : undefined}
      submitLabel="Create integration"
      pending={make.isPending}
      disabled={tried && problem !== null}
      disabledWhy={problem ?? undefined}
      onCancel={() => onClose()}
      onSubmit={submit}
      testId="integration-create"
    >
      <FormSection title="Integration details" testId="section-details">
        <RadioCards<WsKind> name="kind" label="Integration type" className="lg:grid-cols-3" value={f.kind} onChange={(kind) => set({ kind })} options={[
          { value: "lambda", title: "Lambda function", body: "Run a function for each message." },
          { value: "http", title: "HTTP", body: "Send each message to an HTTP endpoint." },
          { value: "aws", title: "AWS service", body: "Call a service doze-cloud runs: an action, or a path such as an S3 object." },
        ]} />
        <WsTargetFields f={f} set={set} region={where.region} error={error} />
        <Field label="Attach this integration to a route" optional>
          {(id) => (
            <Select value={attach} onValueChange={setAttach}>
              <SelectTrigger id={id} className="w-full bg-card font-mono" data-testid="integration-route"><SelectValue /></SelectTrigger>
              <SelectContent><SelectItem value={NONE} className="font-sans">Do not attach it yet</SelectItem>{routes.map((r) => <SelectItem key={r.routeId} value={r.routeId} className="font-mono">{r.routeKey}</SelectItem>)}</SelectContent>
            </Select>
          )}
        </Field>
      </FormSection>
      {f.kind !== "lambda" && (
        <FormSection title={mapsMessage(f) ? "Request mapping" : "Request parameters and timeout"} testId="section-request">
          <WsRequestFields f={f} set={set} error={error} />
        </FormSection>
      )}
    </FormPage>
  );
}
