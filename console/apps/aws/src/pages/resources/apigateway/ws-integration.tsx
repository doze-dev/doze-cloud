// One integration of a WebSocket API, on its Integrations page (apigateway__http-route-integration): what a message goes to (the type, the
// method, the URI or the service), how it is mapped first (the template selection expression, the request templates, passthrough, the
// request parameters), the integration responses that map the answer, and the routes that send that answer back. Edit and Create response
// open dialogs over the page.
import { PencilIcon, PlusIcon, Trash2Icon } from "lucide-react";
import { useState } from "react";
import { CodeBlock } from "@doze/ui/components/app/code-block";
import { Button } from "@doze/ui/components/ui/button";
import { PlainConfirm, RuleHelp } from "../../../kit";
import { HTTP, useIntegrationResponses, useWrite } from "./api";
import { Card, Dim, Mono, Rows } from "./parts";
import type { HttpIntegration, Route } from "./types";
import { WsIntegrationEdit, WsResponseCreate } from "./ws-integration-dialogs";
import { PASS_WORDS } from "./ws-integration-fields";
import { DEFAULT_TIMEOUT, type WsPassthrough, responsesInOrder } from "./ws-model";
import { awsTarget, lambdaName, serviceWords } from "./words";

const TYPE: Record<string, string> = { AWS_PROXY: "Lambda function (AWS_PROXY)", HTTP_PROXY: "HTTP proxy (HTTP_PROXY)", HTTP: "HTTP, mapped (HTTP)", AWS: "AWS service (AWS)", MOCK: "Mock (MOCK)" };

/** The rows that say what the integration calls. */
function targetRows(i: HttpIntegration): { label: string; value: React.ReactNode; note?: React.ReactNode }[] {
  const fn = lambdaName(i.integrationUri);
  if (i.integrationType === "AWS_PROXY" || fn) return [{ label: "Lambda function", value: fn ? <Mono>{fn}</Mono> : <Mono>{i.integrationUri}</Mono> }];
  const t = i.integrationType === "AWS" ? awsTarget(i.integrationUri) : null;
  if (t) {
    return [
      { label: "AWS service", value: <>{serviceWords(t.service)} <span className="font-mono text-[13px] text-muted-foreground">({t.service}, {t.region})</span></> },
      { label: "HTTP method", value: <Mono>{i.integrationMethod ?? "POST"}</Mono> },
      t.by === "path" ? { label: "Path override", value: <Mono>/{t.target}</Mono> } : { label: "Action", value: <Mono>{t.target}</Mono> },
      ...(i.credentialsArn ? [{ label: "Execution role", value: <Mono>{i.credentialsArn}</Mono> }] : []),
    ];
  }
  return [
    { label: "HTTP method", value: <Mono>{i.integrationMethod ?? "POST"}</Mono> },
    { label: "Endpoint URL", value: i.integrationUri ? <Mono>{i.integrationUri}</Mono> : <Dim /> },
  ];
}

export function WsIntegrationDetails({ api, integration: i, routes }: { api: string; integration: HttpIntegration; routes: readonly Route[] }) {
  const [editing, setEditing] = useState(false);
  const [creating, setCreating] = useState(false);
  const [deleting, setDeleting] = useState<string | null>(null);
  const mapped = i.integrationType === "HTTP" || i.integrationType === "AWS";
  const responses = useIntegrationResponses(api, i.integrationId, mapped);
  const del = useWrite(HTTP, "DeleteIntegrationResponse");
  const all = responsesInOrder(responses.data?.items ?? []);
  const templates = Object.entries(i.requestTemplates ?? {});
  const params = Object.entries(i.requestParameters ?? {});
  const users = routes.filter((r) => r.target === `integrations/${i.integrationId}`);
  const timeout = i.timeoutInMillis ?? DEFAULT_TIMEOUT;
  const pass = PASS_WORDS[(i.passthroughBehavior ?? "WHEN_NO_MATCH") as WsPassthrough] ?? i.passthroughBehavior;
  return (
    <div className="grid gap-6" data-testid="ws-integration">
      <Card title={`Integration ${i.integrationId}`} action={<Button variant="outline" size="sm" className="bg-card" onClick={() => setEditing(true)} data-testid="ws-integration-edit"><PencilIcon /> Edit</Button>} testId="ws-integration-settings">
        <Rows rows={[
          { label: "Integration type", value: TYPE[i.integrationType] ?? i.integrationType },
          ...targetRows(i),
          { label: "Timeout", value: timeout === DEFAULT_TIMEOUT ? "Default (29 seconds)" : `${timeout.toLocaleString("en-US")} ms` },
          { label: "Routes", value: users.length === 0 ? <Dim>No route sends messages to it.</Dim> : <span data-testid="ws-integration-routes">{users.map((r, n) => <span key={r.routeId}>{n > 0 ? ", " : ""}<span className="font-mono">{r.routeKey}</span>{r.routeResponseSelectionExpression ? " (answers the client)" : " (one-way)"}</span>)}</span>, note: users.some((r) => !r.routeResponseSelectionExpression) ? "A one-way route runs the integration and sends nothing back: give the route a route response selection expression to send the answer." : undefined },
        ]} testId="ws-integration-rows" />
        <RuleHelp className="mt-6">{mapped ? <>The message is mapped by the request template the selection expression picks, sent {i.integrationType === "AWS" ? `to ${serviceWords(awsTarget(i.integrationUri)?.service ?? "the service")} over doze-cloud's own bus` : "to the endpoint"}, and the answer is mapped by the integration response whose key fits its status.</> : i.integrationType === "HTTP_PROXY" ? <>The message is the body of the request, and the endpoint&apos;s answer is sent back as it is.</> : <>The function is sent each message as an event, and its answer is sent back.</>}</RuleHelp>
      </Card>
      {mapped && (
        <Card title="Request templates" sub={templates.length === 0 ? "No template is defined." : "A template (Velocity) turns the message into what the backend receives."} testId="ws-request-templates">
          <Rows rows={[{ label: "Template selection expression", value: i.templateSelectionExpression ? <Mono>{i.templateSelectionExpression}</Mono> : <Dim>Not set: the $default template is used.</Dim> }, { label: "When no template is picked", value: pass }]} testId="ws-template-rows" />
          {templates.length > 0 && <div className="mt-5 grid gap-4">{templates.map(([k, text]) => <div key={k} className="grid gap-1.5"><span className="font-mono text-[13px] font-medium text-bright" data-testid="ws-template-key">{k}</span><CodeBlock text={text} testId="ws-template-body" /></div>)}</div>}
          <RuleHelp className="mt-5">doze-cloud runs Velocity templates, with every directive but #parse, #include and #evaluate.</RuleHelp>
        </Card>
      )}
      {i.integrationType !== "AWS_PROXY" && (
        <Card title="Request parameters" sub={params.length === 0 ? "None are mapped." : "Each header or querystring the backend receives, and what it is mapped from."} testId="ws-request-params">
          {params.length > 0 && <Rows rows={params.map(([k, v]) => ({ label: k.replace("integration.request.", ""), value: <Mono>{v}</Mono> }))} testId="ws-param-rows" />}
        </Card>
      )}
      {mapped && (
        <Card title="Integration responses" sub="Each maps the backend's answer, picked by its status, before the route sends it back." action={<Button variant="outline" className="bg-card" onClick={() => setCreating(true)} data-testid="ws-response-create"><PlusIcon /> Create response</Button>} testId="ws-responses">
          {all.length === 0 ? <p className="text-[14px] text-muted-foreground" data-testid="ws-no-responses">No integration response is set: the answer is sent back as it came.</p> : (
            <div className="grid gap-8">
              {all.map((r) => (
                <section key={r.integrationResponseId} aria-label={`Response ${r.integrationResponseKey}`} data-testid="ws-response">
                  <div className="mb-1 flex items-center justify-between gap-3"><h3 className="font-mono text-[15px] font-medium text-bright">{r.integrationResponseKey}</h3><Button variant="ghost" size="icon" aria-label={`Delete the ${r.integrationResponseKey} integration response`} onClick={() => setDeleting(r.integrationResponseId)} data-testid={`ws-response-delete-${r.integrationResponseId}`}><Trash2Icon /></Button></div>
                  <Rows rows={[
                    { label: "Fits", value: r.integrationResponseKey === "$default" ? "Every answer no other key fits" : /^\/.+\/$/.test(r.integrationResponseKey) ? <>A status the pattern <Mono>{r.integrationResponseKey.slice(1, -1)}</Mono> matches</> : <>Status <Mono>{r.integrationResponseKey}</Mono></> },
                    { label: "Template selection expression", value: r.templateSelectionExpression ? <Mono>{r.templateSelectionExpression}</Mono> : <Dim>Not set: the $default template is used.</Dim> },
                  ]} testId="ws-response-rows" />
                  {Object.entries(r.responseTemplates ?? {}).map(([k, text]) => <div key={k} className="mt-4 grid gap-1.5"><span className="font-mono text-[13px] text-bright">{k}</span><CodeBlock text={text} testId="ws-response-template" /></div>)}
                  {Object.keys(r.responseTemplates ?? {}).length === 0 && <p className="mt-3 text-[13.5px] text-muted-foreground">No template: the answer is sent back as it came.</p>}
                </section>
              ))}
            </div>
          )}
        </Card>
      )}
      {editing && <WsIntegrationEdit api={api} integration={i} onClose={() => setEditing(false)} />}
      {creating && <WsResponseCreate api={api} integration={i.integrationId} have={all.map((r) => r.integrationResponseKey)} onClose={() => setCreating(false)} />}
      <PlainConfirm open={deleting !== null} onOpenChange={(o) => { if (!o) { setDeleting(null); del.reset(); } }} title="Delete integration response?" description={<>Delete the <b className="font-mono font-semibold text-bright">{all.find((r) => r.integrationResponseId === deleting)?.integrationResponseKey}</b> response of integration {i.integrationId}? An answer it fitted then takes another response, or is sent back as it came.</>} call="DeleteIntegrationResponse" pending={del.isPending} error={del.error} onConfirm={() => deleting && del.mutate({ ApiId: api, IntegrationId: i.integrationId, IntegrationResponseId: deleting } as never, { onSuccess: () => setDeleting(null) })} testId="ws-response-delete" />
    </div>
  );
}
