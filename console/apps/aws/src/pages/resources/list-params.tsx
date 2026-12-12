// A list's selectors, as its descriptor names them (an ECS cluster, a task's status): each a choice of what the server listed,
// kept in the address as `?p.<key>=<value>` so a link opens the same list. A kind with none draws nothing.
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@doze/ui/components/ui/select";
import type { ParamSpec } from "../../api/types/ParamSpec";

/** The choices of `spec`, with what it holds now among them (a default the server did not list, as the `default` cluster before it is made). */
export function choicesOf(spec: ParamSpec): { value: string; label: string }[] {
  const listed = spec.options.map((o) => ({ value: o.value, label: o.label }));
  if (spec.value !== null && !listed.some((o) => o.value === spec.value)) listed.unshift({ value: spec.value, label: spec.value });
  return listed;
}

/** The selects of a list's parameters that choose from a list; `pick` sets one. */
export function ListParams({ specs, pick }: { specs: readonly ParamSpec[]; pick: (key: string, value: string) => void }) {
  const selects = specs.filter((s) => s.input === "select" && choicesOf(s).length > 0);
  if (selects.length === 0) return null;
  return (
    <div className="mb-5 flex flex-wrap items-center gap-x-5 gap-y-3" data-testid="list-params">
      {selects.map((s) => (
        <label key={s.key} className="inline-flex items-center gap-2.5 text-[13px] text-muted-foreground">
          {s.label}
          <Select value={s.value ?? undefined} onValueChange={(v) => pick(s.key, v)}>
            <SelectTrigger className="min-w-40 bg-card text-foreground" aria-label={s.label} data-testid={`param-${s.key}`}>
              <SelectValue placeholder={`Choose ${s.label.toLowerCase()}`} />
            </SelectTrigger>
            <SelectContent>
              {choicesOf(s).map((o) => (
                <SelectItem key={o.value} value={o.value}>
                  {o.label}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </label>
      ))}
    </div>
  );
}
