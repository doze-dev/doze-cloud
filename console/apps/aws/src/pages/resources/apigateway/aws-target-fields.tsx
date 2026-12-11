// What an AWS service integration calls (apigateway__rest-method-create, AWS service; the integration request's Edit): the service, then
// an action (`action/SendMessage`, called with POST) or a path override (`path/<bucket>/<key>`, called with its own verb). A path
// override's `{name}`s are filled from the integration request's path parameters; the method form maps each here.
import { Input } from "@doze/ui/components/ui/input";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@doze/ui/components/ui/select";
import { Field, Segmented } from "../../../kit";
import { AWS_METHODS, type AwsBy, PATH_ONLY, SERVICES, pathSource } from "./method-model";
import { placeholders, serviceWords } from "./words";

export type AwsTargetValue = { service: string; awsBy: AwsBy; action: string; path: string; awsMethod: string; pathMaps: Record<string, string> };

const EXAMPLE: Record<string, string> = { s3: "market-uploads/{key}", sqs: "111122223333/orders" };

/** The fields; `resourcePath` is the method's resource (its path parameters are the defaults of the mappings); `maps` draws a row per
 * `{name}` of the path override (the method form), where the Edit dialog maps them in its own parameter rows. */
export function AwsTargetFields({ value: v, onChange, verb, resourcePath, maps, error }: { value: AwsTargetValue; onChange: (patch: Partial<AwsTargetValue>) => void; verb: string; resourcePath: string; maps: boolean; error?: string }) {
  const names = placeholders(v.path);
  const pathOnly = PATH_ONLY.includes(v.service);
  const pathError = error && /path override|\{/.test(error) ? error : undefined;
  return (
    <>
      <div className="grid items-start gap-4 sm:grid-cols-2">
        <Field label="AWS service">
          {(id) => (
            <Select value={v.service} onValueChange={(service) => onChange({ service, ...(PATH_ONLY.includes(service) ? { awsBy: "path" as const } : {}) })}>
              <SelectTrigger id={id} className="w-full bg-card font-mono" data-testid="method-service"><SelectValue /></SelectTrigger>
              <SelectContent>{SERVICES.map((s) => <SelectItem key={s} value={s} className="font-mono">{s}</SelectItem>)}</SelectContent>
            </Select>
          )}
        </Field>
        <div className="grid content-start gap-2">
          <span className="text-[14px] leading-none font-medium text-bright">Action type</span>
          {pathOnly ? <p className="text-[13.5px] leading-5 text-muted-foreground" data-testid="aws-by-path-only">Path override: {serviceWords(v.service)} has no actions here. The verb and the path pick its operation, as at its own endpoint.</p> : <Segmented<AwsBy> value={v.awsBy} onChange={(awsBy) => onChange({ awsBy })} label="Action type" testId="aws-by" options={[{ value: "action", label: "Use action name" }, { value: "path", label: "Use path override" }]} className="w-fit" />}
        </div>
      </div>
      {v.awsBy === "action" && !pathOnly ? (
        <Field label="Action" error={error?.startsWith("Enter the action") ? error : undefined} help="An action of the service, such as SendMessage, called with POST. The mapped request body is its input; a mapping template builds it.">
          {(id) => <Input id={id} value={v.action} onChange={(e) => onChange({ action: e.target.value })} className="font-mono" autoComplete="off" spellCheck={false} data-testid="method-action" />}
        </Field>
      ) : (
        <>
          <div className="grid items-start gap-4 sm:grid-cols-[10rem_minmax(0,1fr)]">
            <Field label="HTTP method">
              {(id) => (
                <Select value={v.awsMethod || verb} onValueChange={(awsMethod) => onChange({ awsMethod })}>
                  <SelectTrigger id={id} className="w-full bg-card font-mono" data-testid="aws-method"><SelectValue /></SelectTrigger>
                  <SelectContent>{AWS_METHODS.map((m) => <SelectItem key={m} value={m} className="font-mono">{m}</SelectItem>)}</SelectContent>
                </Select>
              )}
            </Field>
            <Field label="Path override" error={pathError} help={<>The path of the service&apos;s endpoint, after <span className="font-mono">path/</span>. {v.service === "s3" ? <>For S3, <span className="font-mono">{"<bucket>/{key}"}</span>: a GET reads the object, a PUT writes it, a DELETE removes it, a HEAD reads its metadata. </> : null}A <span className="font-mono">{"{name}"}</span> is filled from the integration request&apos;s path parameter of that name.</>}>
              {(id) => <Input id={id} value={v.path} onChange={(e) => onChange({ path: e.target.value })} placeholder={EXAMPLE[v.service] ?? "{name}"} className="font-mono" autoComplete="off" spellCheck={false} data-testid="aws-path" />}
            </Field>
          </div>
          {maps && names.length > 0 && (
            <div className="grid gap-2" data-testid="aws-path-maps">
              <span className="text-[14px] leading-none font-medium text-bright">URL path parameters</span>
              <p className="text-[13px] leading-5 text-muted-foreground">Each <span className="font-mono">{"{name}"}</span> of the path override, as <span className="font-mono">integration.request.path.name</span>, mapped from the method request: <span className="font-mono">method.request.path.name</span>, a querystring or header, or a constant in single quotes.</p>
              <div className="grid items-center gap-x-3 gap-y-2 sm:grid-cols-[minmax(0,14rem)_minmax(0,1fr)]">
                {names.map((n) => (
                  <div key={n} className="contents" data-testid="aws-path-map">
                    <span className="font-mono text-[13px] break-words text-bright">integration.request.path.{n}</span>
                    <Input value={pathSource(v, n, resourcePath)} onChange={(e) => onChange({ pathMaps: { ...v.pathMaps, [n]: e.target.value } })} placeholder={`method.request.path.${n}`} aria-label={`{${n}} is mapped from`} className="font-mono" autoComplete="off" spellCheck={false} data-testid={`aws-path-from-${n}`} />
                  </div>
                ))}
              </div>
            </div>
          )}
        </>
      )}
    </>
  );
}
