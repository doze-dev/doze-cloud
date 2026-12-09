// An archived object (Glacier Flexible Retrieval, Deep Archive): where its restore stands, and the dialog that asks for one.
// S3 reads such an object only while a restored copy exists; here the copy is ready at once (or after DOZE_S3_RESTORE_SECONDS).
import { useState } from "react";
import { Alert, errorWords } from "@doze/ui/components/app/alert";
import { StatusDot } from "@doze/ui/components/app/status-dot";
import { Button } from "@doze/ui/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@doze/ui/components/ui/dialog";
import { Input } from "@doze/ui/components/ui/input";
import { Label } from "@doze/ui/components/ui/label";
import { LocalStatus } from "../../../kit/local-status";
import { Segmented } from "../../../kit/segmented";
import { type Target, useOp } from "../deep/api";
import { Card } from "../deep/parts";
import { Mono, Rows } from "./parts";
import { daysProblem, type RestoreState } from "./restore-state";
import { baseName } from "./words";

const TIERS = [{ value: "Standard", label: "Standard" }, { value: "Bulk", label: "Bulk" }, { value: "Expedited", label: "Expedited" }] as const;
type Tier = (typeof TIERS)[number]["value"];

function stateWords(s: RestoreState) {
  if (s.kind === "ongoing") return <StatusDot tone="warn" data-testid="restore-status">Restore in progress</StatusDot>;
  if (s.kind === "ready") return <StatusDot tone="ok" data-testid="restore-status">Restored copy available</StatusDot>;
  return <StatusDot tone="idle" data-testid="restore-status">Not restored</StatusDot>;
}

/** The Archive card of an object's overview: its class, where the restore stands, and Restore. */
export function RestoreCard({ state, onRestore }: { state: RestoreState; onRestore: () => void }) {
  const lede = state.kind === "ready" ? "A temporary copy can be read and downloaded until it expires; the archived object stays as it is." : "S3 does not read an object in this class until a temporary copy of it is restored.";
  return (
    <Card title="Archive" lede={lede} testId="object-archive" className="mt-6"
      actions={<Button variant="outline" className="bg-card" disabled={state.kind === "ongoing"} onClick={onRestore} data-testid="object-restore">{state.kind === "ready" ? "Extend restore" : "Restore"}</Button>}>
      <Rows rows={[["Restore status", stateWords(state)], ["Restoration expiry date", state.kind === "ready" && state.expiry ? <Mono key="x">{state.expiry}</Mono> : "-"]]} />
      <LocalStatus state="stored" className="mt-3" reason="There is no archive tier locally: the copy is ready at once, unless DOZE_S3_RESTORE_SECONDS delays it, and the retrieval tier changes nothing." />
    </Card>
  );
}

/** Restore asks for a copy readable for some days. A second restore of a restored object moves its expiry. */
export function RestoreDialog({ t, objectKey, versionId, open, onClose, onDone }: { t: Target; objectKey: string; versionId?: string; open: boolean; onClose: () => void; onDone: () => void }) {
  const [days, setDays] = useState("7");
  const [tier, setTier] = useState<Tier>("Standard");
  const restore = useOp(t, "RestoreObject");
  const problem = daysProblem(days);
  const said = restore.error ? errorWords(restore.error) : null;
  const submit = () => restore.mutate({ Key: objectKey, ...(versionId ? { VersionId: versionId } : {}), RestoreRequest: { Days: Number(days), GlacierJobParameters: { Tier: tier } } }, { onSuccess: onDone });
  return (
    <Dialog open={open} onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="sm:max-w-[560px]" data-testid="restore-dialog">
        <DialogHeader>
          <DialogTitle className="text-[21px] font-semibold">Initiate restore</DialogTitle>
          <DialogDescription>Restore a temporary copy of <Mono>{baseName(objectKey)}</Mono> that can be read for the days you choose.</DialogDescription>
        </DialogHeader>
        <div className="grid gap-1.5">
          <Label htmlFor="restore-days">Number of days that the restored copy is available</Label>
          <Input id="restore-days" value={days} onChange={(e) => setDays(e.target.value)} inputMode="numeric" className="w-28 font-mono" aria-invalid={Boolean(problem)} data-testid="restore-days" />
          {problem && <p className="text-[13px] text-bad" data-testid="restore-days-problem">{problem}</p>}
        </div>
        <div className="grid gap-1.5">
          <span className="text-[14px] font-medium">Retrieval tier</span>
          <Segmented value={tier} onChange={setTier} options={TIERS} label="Retrieval tier" testId="restore-tier" className="w-fit" />
          <p className="text-[13px] text-muted-foreground">AWS takes minutes (Expedited) to hours (Bulk). Locally every tier is the same.</p>
        </div>
        {said && <Alert tone="bad" title={`The restore was not started: ${said.code?.split(" · ")[0]}`}>{said.message}</Alert>}
        <DialogFooter>
          <Button variant="outline" className="bg-card" onClick={onClose}>Cancel</Button>
          <Button disabled={Boolean(problem) || restore.isPending} onClick={submit} data-testid="restore-submit">{restore.isPending ? "Restoring…" : "Initiate restore"}</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
