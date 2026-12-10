// One action of a delegation request's owner, as a dialog over the request's page: what it does said plainly, the notes or reason it
// takes, the call it makes shown beside them, and IAM's refusal in place (a request that moved on, or expired, while the page was open).
import { useState } from "react";
import { Textarea } from "@doze/ui/components/ui/textarea";
import { useAbout } from "../../../api/queries";
import { Field, SectionEdit, callKindOp } from "../../../kit";
import { DELEGATIONS, useRefresh } from "./api";
import type { Action, Delegation } from "./delegation-model";

/** What each action does, in the words the dialog opens with. `me` is the identity the console calls as. */
function actionWords(a: Action, d: Delegation, me: string): React.ReactNode {
  switch (a.id) {
    case "associate":
      return <>You become the request&apos;s owner and its state becomes Assigned. The console calls as the account root, so the owner is <span className="font-mono">{me}</span>.</>;
    case "update":
      return <>The request waits for approval (Pending approval), with notes for whoever approves it. Calling it again replaces the notes.</>;
    case "accept":
      return <>The request becomes Accepted, and <span className="font-mono">{me}</span> is its approver: the credentials the provider gets act as that identity. The token is not sent yet.</>;
    case "reject":
      return <>The request becomes Rejected and can no longer be accepted. The reason is kept with the request and the provider is told through its topic.</>;
    case "send":
      return <>The request becomes Finalized and IAM publishes an exchange token to the provider&apos;s topic, <span className="font-mono">{d.RequestorId ?? "the requestor"}</span>&apos;s to trade for credentials with STS GetDelegatedAccessToken.{d.OnlySendByOwner ? <> The request says only its owner may send the token.</> : null}</>;
  }
}

export function DelegationAction({ action, d, onOpenChange }: { action: Action | null; d: Delegation; onOpenChange: (open: boolean) => void }) {
  const refresh = useRefresh();
  const account = useAbout().data?.account ?? "";
  const me = `arn:aws:iam::${account}:root`;
  const [notes, setNotes] = useState<string | null>(null);
  const [pending, setPending] = useState(false);
  const [failed, setFailed] = useState<unknown>(null);
  const text = notes ?? (action?.notes === "notes" ? (d.Notes ?? "") : "");
  const input = { DelegationRequestId: d.DelegationRequestId, ...(action && action.notes !== "none" && text.trim() ? { Notes: text.trim() } : {}) };
  const close = (open: boolean) => {
    if (!open) {
      setNotes(null);
      setFailed(null);
    }
    onOpenChange(open);
  };
  const run = async () => {
    if (!action) return;
    setPending(true);
    setFailed(null);
    try {
      await callKindOp(DELEGATIONS, action.operation, input);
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
      open={action !== null}
      onOpenChange={close}
      title={action?.title ?? ""}
      description={action ? actionWords(action, d, me) : undefined}
      request={action ? { service: "iam", operation: action.operation, input } : null}
      onSave={() => void run()}
      saveLabel={action?.label ?? "Save"}
      destructive={action?.danger === true}
      pending={pending}
      error={failed}
      testId="delegation-action"
    >
      {action?.notes === "none" ? (
        <dl className="grid grid-cols-[8rem_minmax(0,1fr)] gap-y-2 text-[13.5px]">
          <dt className="text-muted-foreground">Request</dt>
          <dd className="font-mono break-all text-bright">{d.DelegationRequestId}</dd>
          <dt className="text-muted-foreground">Description</dt>
          <dd className="text-bright">{d.Description}</dd>
        </dl>
      ) : action ? (
        <Field label={action.notes === "reason" ? "Reason" : "Notes for the approver"} optional help={action.notes === "reason" ? "Kept as the request's RejectionReason; the provider can read it with GetDelegationRequest." : "Kept as the request's Notes, for whoever accepts or rejects it."} testId="field-notes">
          {(id) => <Textarea id={id} value={text} onChange={(e) => setNotes(e.target.value)} rows={4} maxLength={500} className="bg-card" data-testid="delegation-notes" />}
        </Field>
      ) : null}
    </SectionEdit>
  );
}
