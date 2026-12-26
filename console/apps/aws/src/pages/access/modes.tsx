import { cn } from "@doze/ui/lib/utils";
import { CodeBlock } from "../card";

const MODES = [
  { mode: "off", title: "Off", words: "No request is checked against a policy. Nothing is logged." },
  { mode: "soft", title: "Soft", words: "Every request is checked and IAM logs what it would refuse, then lets it through. Live marks those calls would be denied." },
  { mode: "enforce", title: "Enforce", words: "A request the caller's policies do not allow is refused with AccessDenied, in AWS's words, as AWS would." },
] as const;

/** The IAM mode: the three, the one this doze-cloud runs, and how to change it where it is set (`setIn`: the doze.hcl of a doze-cloud
 * that doze runs). It is read at start. */
export function Modes({ mode, setIn }: { mode: string; setIn: string | null }) {
  const other = mode === "enforce" ? "soft" : "enforce";
  return (
    <section className="mb-10 rounded-[var(--radius-card)] border bg-card p-6 lg:p-7" aria-labelledby="iam-mode-title" data-testid="iam-mode" data-mode={mode}>
      <h2 id="iam-mode-title" className="text-[17px] leading-6 font-semibold tracking-[-0.01em] text-bright">
        IAM mode
      </h2>
      <p className="mt-1.5 text-[13.5px] text-muted-foreground">Keys IAM issued (AKIA…) and role sessions are checked; any other key is the account root, allowed everything. That includes this console: it calls with the key <span className="font-mono">console</span>, so what you do here is allowed in every mode (and shows in Live as the console's).</p>
      <div className="mt-5 grid gap-4 md:grid-cols-3" role="list">
        {MODES.map((m) => (
          <div key={m.mode} role="listitem" className={cn("rounded-xl border px-5 py-4", m.mode === mode ? "border-primary bg-accent/40 ring-2 ring-primary/15" : "bg-card")} data-testid={`mode-${m.mode}`} aria-current={m.mode === mode ? "true" : undefined}>
            <div className="flex items-center justify-between">
              <span className="font-semibold text-bright">{m.title}</span>
              {m.mode === mode && <span className="rounded-md bg-primary px-1.5 text-[11px] font-semibold text-primary-foreground">This run</span>}
            </div>
            <p className="mt-1.5 text-[13px] leading-5 text-foreground">{m.words}</p>
          </div>
        ))}
      </div>
      <div className="mt-6 grid gap-2">
        {setIn ? (
          <>
            <p className="text-[13.5px] text-foreground">The mode is read at start. To change it, set <span className="font-mono">iam</span> in the aws block of <span className="font-mono" title={setIn}>doze.hcl</span>, then start the stack again:</p>
            <CodeBlock code={`module aws "local" {\n  iam = "${other}"\n}`} what="Block copied" testId="iam-change" />
          </>
        ) : (
          <>
            <p className="text-[13.5px] text-foreground">The mode is read at start. To change it, start doze-cloud again with the flag, its variable, or the line in doze-cloud-aws.toml:</p>
            <CodeBlock code={`doze-cloud aws --iam ${other}\n# or\nDOZE_CLOUD_AWS_IAM=${other} doze-cloud aws\n# or, in doze-cloud-aws.toml\niam = "${other}"`} what="Command copied" testId="iam-change" />
          </>
        )}
      </div>
    </section>
  );
}
