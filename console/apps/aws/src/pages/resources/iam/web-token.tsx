// Get a token (over the dashboard): STS GetWebIdentityToken for the identity the console calls as (the account root), with the audience,
// algorithm and lifetime chosen, and the token read back into its header and claims: what a service outside AWS will see.
import { useState } from "react";
import { JsonBlock } from "@doze/ui/components/app/code-block";
import { CodeValue } from "@doze/ui/components/app/code-value";
import { Input } from "@doze/ui/components/ui/input";
import { useAbout } from "../../../api/queries";
import { Field, SectionEdit, Segmented, callKindOp } from "../../../kit";
import { audiencesOf, decodeJwt, tokenProblem } from "./account-model";
import { USERS } from "./api";
import { utc } from "./delegation-model";

type Got = { WebIdentityToken: string; Expiration: number };

export function WebTokenDialog({ open, onOpenChange }: { open: boolean; onOpenChange: (open: boolean) => void }) {
  const account = useAbout().data?.account ?? "";
  const [audience, setAudience] = useState("my-service");
  const [alg, setAlg] = useState<"ES384" | "RS256">("ES384");
  const [seconds, setSeconds] = useState("300");
  const [pending, setPending] = useState(false);
  const [failed, setFailed] = useState<unknown>(null);
  const [got, setGot] = useState<Got | null>(null);
  const audiences = audiencesOf(audience);
  const duration = Number(seconds);
  const problem = tokenProblem(audiences, duration);
  const input = { Audience: audiences, SigningAlgorithm: alg, DurationSeconds: duration };
  const read = got ? decodeJwt(got.WebIdentityToken) : null;
  const close = (o: boolean) => {
    if (!o) {
      setFailed(null);
      setGot(null);
    }
    onOpenChange(o);
  };
  const run = async () => {
    setPending(true);
    setFailed(null);
    try {
      setGot(await callKindOp<Got>(USERS, "GetWebIdentityToken", input));
    } catch (e) {
      setFailed(e);
      setGot(null);
    } finally {
      setPending(false);
    }
  };
  return (
    <SectionEdit
      open={open}
      onOpenChange={close}
      title="Get a web identity token"
      description={<>STS signs a token for the identity the console calls as, <span className="font-mono">arn:aws:iam::{account}:root</span>. An app gets one for its own identity with the same call; the token says who it is in <span className="font-mono">sub</span>.</>}
      request={{ service: "sts", operation: "GetWebIdentityToken", input }}
      onSave={() => void run()}
      saveLabel={got ? "Get another" : "Get token"}
      pending={pending}
      error={failed}
      disabled={problem !== null}
      disabledWhy={problem}
      wide
      testId="web-token"
    >
      <Field label="Audience" help="Who the token is for: its aud claim, which the receiving service checks. Several are separated by commas." testId="field-audience">
        {(id) => <Input id={id} value={audience} onChange={(e) => setAudience(e.target.value)} autoComplete="off" spellCheck={false} className="bg-card font-mono" data-testid="token-audience" />}
      </Field>
      <div className="grid gap-4 sm:grid-cols-2">
        <Field label="Signing algorithm" help="ES384 (ECDSA on P-384) or RS256 (RSA with SHA-256): the issuer publishes a key for each." testId="field-alg">
          <Segmented value={alg} onChange={setAlg} label="Signing algorithm" options={[{ value: "ES384", label: "ES384" }, { value: "RS256", label: "RS256" }]} testId="token-alg" />
        </Field>
        <Field label="Lifetime in seconds" help="60 to 3600; 300 when not given." testId="field-seconds">
          {(id) => <Input id={id} value={seconds} onChange={(e) => setSeconds(e.target.value.replace(/\D/g, ""))} inputMode="numeric" className="bg-card font-mono" data-testid="token-seconds" />}
        </Field>
      </div>
      {got && (
        <div className="grid gap-3 border-t pt-4" data-testid="token-result">
          <div className="grid gap-1.5">
            <span className="text-[13.5px] font-medium text-bright">Token <span className="font-normal text-muted-foreground">expires {utc(got.Expiration)}</span></span>
            <CodeValue value={got.WebIdentityToken} label="Token" />
          </div>
          {read ? (
            <div className="grid min-w-0 gap-3 lg:grid-cols-[minmax(0,2fr)_minmax(0,3fr)]">
              <div className="grid min-w-0 content-start gap-1.5"><span className="text-[13px] text-muted-foreground">Header</span><JsonBlock value={read.header} testId="token-header" /></div>
              <div className="grid min-w-0 content-start gap-1.5"><span className="text-[13px] text-muted-foreground">Claims</span><JsonBlock value={read.claims} testId="token-claims" /></div>
            </div>
          ) : (
            <p className="text-[13px] text-muted-foreground">The token could not be read back as a JSON Web Token.</p>
          )}
        </div>
      )}
    </SectionEdit>
  );
}
