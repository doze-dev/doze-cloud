// The dashboard's outbound web identity federation: whether this account's identities can get JSON Web Tokens that a service outside
// AWS verifies, the issuer those tokens name and its public addresses, the switch (each way a dialog over the dashboard), and a token
// to try (web-token.tsx).
import { KeySquareIcon, PowerIcon, PowerOffIcon } from "lucide-react";
import { useState } from "react";
import { CodeValue } from "@doze/ui/components/app/code-value";
import { StatusDot } from "@doze/ui/components/app/status-dot";
import { Button } from "@doze/ui/components/ui/button";
import { Skeleton } from "@doze/ui/components/ui/skeleton";
import { SectionEdit, callKindOp } from "../../../kit";
import { issuerLinks } from "./account-model";
import { USERS, useRead, useRefresh } from "./api";
import { Card, Note } from "./parts";
import { WebTokenDialog } from "./web-token";

type Info = { IssuerIdentifier?: string; JwtVendingEnabled?: boolean };

export function OutboundFederation() {
  const info = useRead<Info>(USERS, "GetOutboundWebIdentityFederationInfo", {});
  const [switching, setSwitching] = useState<"on" | "off" | null>(null);
  const [minting, setMinting] = useState(false);
  const issuer = info.data?.IssuerIdentifier;
  const on = info.data?.JwtVendingEnabled === true;
  const links = issuer ? issuerLinks(issuer) : null;
  const lede = "Lets identities in this account get a signed JSON Web Token (STS GetWebIdentityToken) that a service outside AWS verifies against this account's issuer, in place of a long-term secret.";
  return (
    <>
      <Card
        title="Outbound web identity federation"
        lede={lede}
        actions={
          info.data ? (
            <>
              {on && <Button type="button" variant="outline" size="sm" className="bg-card" onClick={() => setMinting(true)} data-testid="outbound-token"><KeySquareIcon /> Get a token</Button>}
              <Button type="button" variant={on ? "outline" : "default"} size="sm" className={on ? "bg-card" : undefined} onClick={() => setSwitching(on ? "off" : "on")} data-testid={on ? "outbound-disable" : "outbound-enable"}>
                {on ? <><PowerOffIcon /> Disable</> : <><PowerIcon /> Enable</>}
              </Button>
            </>
          ) : undefined
        }
        testId="outbound-card"
      >
        {info.isError ? (
          <p className="text-[13.5px] text-bad" data-testid="outbound-error">GetOutboundWebIdentityFederationInfo was refused: {info.error.message}</p>
        ) : !info.data ? (
          <Skeleton className="h-24" />
        ) : (
          <div className="grid gap-3">
            <div className="grid items-center gap-x-4 gap-y-1 sm:grid-cols-[12rem_minmax(0,1fr)]"><span className="text-[13.5px] text-muted-foreground">State</span><span><StatusDot tone={on ? "ok" : "idle"} data-testid="outbound-state">{on ? "Enabled" : "Disabled"}</StatusDot></span></div>
            {!links ? (
              <Note testId="outbound-never">It has never been enabled, so the account has no issuer. <span className="dim">Enabling it makes one, with an ES384 and an RS256 signing key, served by doze-cloud at its own endpoint.</span></Note>
            ) : (
              <div className="grid gap-3" data-testid="outbound-links">
                <LinkRow label="Issuer URL" value={issuer!} testId="outbound-issuer" />
                <LinkRow label="OpenID configuration" value={links.discovery} testId="outbound-discovery" />
                <LinkRow label="Public keys (JWKS)" value={links.jwks} testId="outbound-jwks" />
                {!on && <Note testId="outbound-off-note">Disabled: no token is given out. <span className="dim">The issuer and its keys stay published, so a token given before still verifies until it expires.</span></Note>}
              </div>
            )}
          </div>
        )}
      </Card>
      <SwitchDialog to={switching} onOpenChange={(o) => !o && setSwitching(null)} />
      <WebTokenDialog open={minting} onOpenChange={setMinting} />
    </>
  );
}

/** A label beside a long address, on one line, with its Copy. */
function LinkRow({ label, value, testId }: { label: string; value: string; testId: string }) {
  return (
    <div className="grid items-center gap-x-4 gap-y-1 sm:grid-cols-[12rem_minmax(0,1fr)]">
      <span className="text-[13.5px] text-muted-foreground">{label}</span>
      <div data-testid={testId}><CodeValue value={value} label={label} /></div>
    </div>
  );
}

/** Enable or Disable, confirmed in a dialog that shows the call. */
function SwitchDialog({ to, onOpenChange }: { to: "on" | "off" | null; onOpenChange: (open: boolean) => void }) {
  const refresh = useRefresh();
  const [pending, setPending] = useState(false);
  const [failed, setFailed] = useState<unknown>(null);
  const operation = to === "off" ? "DisableOutboundWebIdentityFederation" : "EnableOutboundWebIdentityFederation";
  const close = (o: boolean) => {
    if (!o) setFailed(null);
    onOpenChange(o);
  };
  const run = async () => {
    setPending(true);
    setFailed(null);
    try {
      await callKindOp(USERS, operation, {});
      refresh();
      close(false);
    } catch (e) {
      setFailed(e);
    } finally {
      setPending(false);
    }
  };
  return (
    <SectionEdit
      open={to !== null}
      onOpenChange={close}
      title={to === "off" ? "Disable outbound web identity federation" : "Enable outbound web identity federation"}
      description={to === "off"
        ? "STS stops giving out tokens (GetWebIdentityToken is refused). The issuer and its public keys stay published, so a token already given verifies until it expires; enabling again keeps the same issuer and keys. AWS makes new keys when it is enabled again."
        : "The account gets an issuer URL, and STS GetWebIdentityToken signs tokens for any identity in it. A service verifies them with the issuer's OpenID configuration and public keys, which anyone on this machine can fetch without signing."}
      request={to ? { service: "iam", operation, input: {} } : null}
      onSave={() => void run()}
      saveLabel={to === "off" ? "Disable" : "Enable"}
      destructive={to === "off"}
      pending={pending}
      error={failed}
      testId="outbound-switch"
    >
      <p className="text-[13.5px] leading-[21px] text-foreground">{to === "off" ? "Apps that ask for a token are refused with OutboundWebIdentityFederationDisabled until it is enabled again." : "To accept these tokens in doze-cloud itself, register the issuer as an OpenID Connect provider and trust it in a role: AssumeRoleWithWebIdentity then takes the token."}</p>
    </SectionEdit>
  );
}
