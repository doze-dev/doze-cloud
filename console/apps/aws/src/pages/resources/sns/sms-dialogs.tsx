// The SMS sandbox's dialogs, over its list: Add phone number (CreateSMSSandboxPhoneNumber), Verify phone number
// (VerifySMSSandboxPhoneNumber, with the one-time password the console reads in place of the text AWS would send) and Delete
// (DeleteSMSSandboxPhoneNumber).
import { useState } from "react";
import { Alert, errorWords } from "@doze/ui/components/app/alert";
import { Callout } from "@doze/ui/components/app/callout";
import { CopyButton } from "@doze/ui/components/app/copy-button";
import { Button } from "@doze/ui/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@doze/ui/components/ui/dialog";
import { Input } from "@doze/ui/components/ui/input";
import { Label } from "@doze/ui/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@doze/ui/components/ui/select";
import { useCreate } from "../../../api/resources";
import { PlainConfirm, useKindOp } from "../../../kit";
import { isCode, LANGUAGES, phoneProblem, tidy, type SandboxRow } from "./sms-model";

export const SANDBOX = { service: "sns", kind: "sms-sandbox" } as const;

const Num = ({ n }: { n: string }) => <b className="font-mono font-semibold text-bright">{n}</b>;

/** Add phone number: the number and the language of the password's message. On success the number is handed on, to be verified. */
export function AddNumber({ open, onOpenChange, onAdded }: { open: boolean; onOpenChange: (o: boolean) => void; onAdded: (number: string) => void }) {
  const [typed, setTyped] = useState("");
  const [language, setLanguage] = useState("en-US");
  const create = useCreate(SANDBOX.service, SANDBOX.kind);
  const problem = phoneProblem(typed);
  const number = tidy(typed);
  const failed = create.error ? errorWords(create.error) : null;
  const close = (o: boolean) => {
    if (!o) {
      setTyped("");
      setLanguage("en-US");
      create.reset();
    }
    onOpenChange(o);
  };
  return (
    <Dialog open={open} onOpenChange={close}>
      <DialogContent className="sm:max-w-[560px]" data-testid="sms-add-dialog">
        <form
          className="grid gap-5"
          onSubmit={(e) => {
            e.preventDefault();
            if (number === "" || problem || create.isPending) return;
            create.mutate({ PhoneNumber: number, LanguageCode: language }, { onSuccess: () => { close(false); onAdded(number); } });
          }}
        >
          <DialogHeader>
            <DialogTitle className="text-[21px] font-semibold">Add phone number</DialogTitle>
            <DialogDescription className="text-[14px] leading-[22px] text-foreground">
              While the account is in the SMS sandbox, it may text only the numbers it has verified. AWS texts the new number a one-time password; doze-cloud sends no SMS and shows the password on this page instead.
            </DialogDescription>
          </DialogHeader>
          <div className="grid gap-1.5">
            <Label htmlFor="sms-number">Phone number</Label>
            <Input id="sms-number" value={typed} onChange={(e) => setTyped(e.target.value)} placeholder="+14255550100" inputMode="tel" autoComplete="off" spellCheck={false} aria-invalid={problem !== null} className="font-mono text-[13px]" data-testid="sms-number" />
            {problem ? <p className="text-[13px] text-bad" role="alert" data-testid="sms-number-problem">{problem}</p> : <p className="text-[13px] text-muted-foreground">In E.164 form: a plus sign, the country code and the number.</p>}
          </div>
          <div className="grid gap-1.5">
            <Label htmlFor="sms-language">Verification message language</Label>
            <Select value={language} onValueChange={setLanguage}>
              <SelectTrigger id="sms-language" className="w-full bg-card" data-testid="sms-language"><SelectValue /></SelectTrigger>
              <SelectContent>
                {LANGUAGES.map(([code, name]) => <SelectItem key={code} value={code}>{name} <span className="font-mono text-[12px] text-muted-foreground">{code}</span></SelectItem>)}
              </SelectContent>
            </Select>
          </div>
          {failed && <Alert tone="bad" title={`CreateSMSSandboxPhoneNumber was refused${failed.code ? `: ${failed.code}` : ""}`} testId="sms-add-error">{failed.message}</Alert>}
          <DialogFooter>
            <Button type="button" variant="outline" className="bg-card" onClick={() => close(false)}>Cancel</Button>
            <Button type="submit" disabled={number === "" || problem !== null || create.isPending} data-testid="sms-add-submit">{create.isPending ? "Working…" : "Add phone number"}</Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

/** Verify phone number: the password is typed (or taken from the panel that shows it), and VerifySMSSandboxPhoneNumber checks it. */
export function VerifyNumber({ row, onClose, onVerified }: { row: SandboxRow | null; onClose: () => void; onVerified: (number: string) => void }) {
  const [typed, setTyped] = useState("");
  const verify = useKindOp(SANDBOX, "VerifySMSSandboxPhoneNumber");
  const failed = verify.error ? errorWords(verify.error) : null;
  const close = (o: boolean) => {
    if (!o) {
      setTyped("");
      verify.reset();
      onClose();
    }
  };
  return (
    <Dialog open={row !== null} onOpenChange={close}>
      <DialogContent className="sm:max-w-[560px]" data-testid="sms-verify-dialog">
        <form
          className="grid gap-5"
          onSubmit={(e) => {
            e.preventDefault();
            if (!row || !isCode(typed) || verify.isPending) return;
            verify.mutate({ PhoneNumber: row.number, OneTimePassword: typed.trim() }, { onSuccess: () => { setTyped(""); onVerified(row.number); } });
          }}
        >
          <DialogHeader>
            <DialogTitle className="text-[21px] font-semibold">Verify phone number</DialogTitle>
            <DialogDescription className="text-[14px] leading-[22px] text-foreground">
              {row && <>Enter the one-time password for <Num n={row.number} />. On AWS it arrives by text; here it is read from doze-cloud, since no SMS is sent.</>}
            </DialogDescription>
          </DialogHeader>
          {row && (
            <div className="flex items-center justify-between gap-4 rounded-xl border bg-well px-4 py-3" data-testid="sms-verify-code">
              <div className="min-w-0">
                <p className="text-[13px] text-muted-foreground">One-time password</p>
                {row.code ? <p className="font-mono text-[20px] font-semibold tracking-[0.12em] text-bright">{row.code}</p> : <p className="text-[13.5px] text-muted-foreground">Not read yet: refresh the list.</p>}
              </div>
              {row.code && (
                <div className="flex shrink-0 items-center gap-2">
                  <CopyButton text={row.code} what="Password copied" label="Copy" />
                  <Button type="button" variant="outline" size="sm" className="bg-card" onClick={() => setTyped(row.code ?? "")} data-testid="sms-verify-fill">Enter it</Button>
                </div>
              )}
            </div>
          )}
          <div className="grid gap-1.5">
            <Label htmlFor="sms-code">Verification code</Label>
            <Input id="sms-code" value={typed} onChange={(e) => setTyped(e.target.value.replace(/\D/g, "").slice(0, 6))} placeholder="Six digits" inputMode="numeric" autoComplete="one-time-code" spellCheck={false} className="max-w-[12rem] font-mono text-[15px] tracking-[0.12em] placeholder:font-sans placeholder:text-[14px] placeholder:tracking-normal" data-testid="sms-code" />
          </div>
          {failed && <Alert tone="bad" title={`VerifySMSSandboxPhoneNumber was refused${failed.code ? `: ${failed.code}` : ""}`} testId="sms-verify-error">{failed.message}</Alert>}
          <DialogFooter>
            <Button type="button" variant="outline" className="bg-card" onClick={() => close(false)}>Cancel</Button>
            <Button type="submit" disabled={!isCode(typed) || verify.isPending} data-testid="sms-verify-submit">{verify.isPending ? "Working…" : "Verify phone number"}</Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

/** Delete: nothing typed; the words say what goes and what adding it again means. */
export function DeleteNumber({ row, open, onOpenChange, pending, error, onConfirm }: { row: SandboxRow | null; open: boolean; onOpenChange: (o: boolean) => void; pending: boolean; error: unknown; onConfirm: () => void }) {
  return (
    <PlainConfirm open={open} onOpenChange={onOpenChange} title="Delete phone number" call="DeleteSMSSandboxPhoneNumber" pending={pending} error={error} onConfirm={onConfirm} testId="sms-delete-dialog"
      description={row && <>The {row.verified ? "verified" : "pending"} number <Num n={row.number} /> leaves the SMS sandbox.</>}>
      <Callout tone="note" testId="sms-delete-note">Adding it again gives it a new one-time password, and it waits to be verified again.</Callout>
    </PlainConfirm>
  );
}
