import { Link, useSearch } from "@tanstack/react-router";
import { createElement, useCallback, useEffect, useState } from "react";
import { ErrorBlock } from "@doze/ui/components/app/alert";
import { PageHeader } from "@doze/ui/components/app/page-header";
import { RefreshControl } from "@doze/ui/components/app/refresh-control";
import { Button } from "@doze/ui/components/ui/button";
import { Skeleton } from "@doze/ui/components/ui/skeleton";
import { cn } from "@doze/ui/lib/utils";
import { number } from "@doze/ui/lib/format";
import { useResourcesIndex } from "../../api/resources";
import type { KindCount } from "../../api/types/KindCount";
import type { ResourceService } from "../../api/types/ResourceService";
import { StateMark } from "../home/state-mark";
import { useHeld } from "../../api/queries";
import { heldWords } from "./held-section";
import { iconOf } from "./model";
import { groupId } from "./search";

import { HINT } from "../../kit";
export { HINT };

/** The group IAM and STS are in: drawn by Access, not by this index. */
const ACCESS_GROUP = "Identity and access";

/** `3 queues`, `1 topic`, `at least 1,000 keys`; a kind not counted says why in a word. */
export function countWords(k: KindCount): string {
  if (k.count === null) return k.error ? `${k.title}: not read` : k.title;
  const noun = k.count === 1 ? k.one : k.title.toLowerCase();
  // What a kind sets aside is said apart: `1 key + 2 AWS managed`.
  const others = k.others && k.others.count > 0 ? ` + ${number(k.others.count)} ${k.others.what.replace(/ \S+$/, "")}` : "";
  return `${k.more ? "at least " : ""}${number(k.count)} ${noun}${others}`;
}

/** What a service's card says it holds: the kinds there are some of (`1 queue`), and when there are none of any, its first kind with the zero
 * (`0 topics`): a card is not a list of every kind at zero. A kind that could not be counted keeps its place. */
export function cardWords(kinds: readonly KindCount[]): string {
  const some = kinds.filter((k) => k.count === null || k.count > 0);
  const shown = some.length > 0 ? some : kinds.slice(0, 1);
  return shown.map(countWords).join(" · ");
}

function ServiceCard({ s, held }: { s: ResourceService; /** `2 stored, not active`, when the service holds some. */ held: string | null }) {
  const first = s.kinds[0];
  const live = s.described && s.served && first;
  const body = (
    <div className="flex items-start gap-3.5">
      <span className="inline-flex size-9 flex-none items-center justify-center rounded-[var(--radius-field)] border bg-muted">
        {createElement(iconOf(s.name), { "aria-hidden": true, className: cn("size-[18px]", live ? "text-primary" : "text-muted-foreground") })}
      </span>
      <div className="min-w-0">
        <div className="text-[16px] font-semibold text-bright">{s.title}</div>
        <div className="mt-0.5 text-[13px] text-muted-foreground" data-testid={`count-${s.name}`} title={s.asleep ? "Resting: nothing has called it lately, so it holds no memory and was not counted (counting is a call, which starts it). It starts on its next call, and what is due still runs. Open it to see what it holds." : undefined}>
          {!s.described ? (s.kinds.length === 0 && s.note?.startsWith("STS") ? "No resources" : "Not described yet") : !s.served ? "Not served in this run (--services)" : s.asleep ? <span className="inline-flex items-center gap-1.5 text-link"><StateMark state="asleep" /> Resting</span> : cardWords(s.kinds)}
        </div>
        {held && (
          <div className="mt-0.5 text-[12.5px] text-muted-foreground/80" data-testid={`held-${s.name}`} title="Made by operations doze-cloud does not build: stored so they can be read back, and not run">
            {held}
          </div>
        )}
      </div>
    </div>
  );
  const card = "block rounded-[var(--radius-card)] border bg-card px-[22px] py-5";
  if (!live) {
    return (
      <div className={cn(card, "opacity-75")} title={s.note ?? (s.served ? undefined : "This doze-cloud does not serve it: start it with the service in --services.")} data-testid={`service-${s.name}`}>
        {body}
      </div>
    );
  }
  return (
    <Link to="/resources/$service/$second" params={{ service: s.name, second: first.id }} search={{}} className={cn(card, "transition-colors hover:border-input focus-visible:ring-[3px] focus-visible:ring-ring/50 focus-visible:outline-none")} data-testid={`service-${s.name}`}>
      {body}
    </Link>
  );
}

/** Resources: every service of the build by what it is for, each with its kinds and how many there are now. A count is a list
 * call made when the page is opened or refreshed (Live shows them as the console's); a service this run does not serve is not
 * woken to be counted. */
export function ResourcesPage() {
  // A service that is asleep is not counted (counting it is a list call, which wakes it) until the person asks.
  const [wake, setWake] = useState(false);
  const index = useResourcesIndex(true, wake);
  const held = useHeld().data?.rows;
  const sleeping = (index.data?.services ?? []).filter((s) => s.asleep && s.group !== ACCESS_GROUP).length;
  const { refetch } = index;
  const refresh = useCallback(() => void refetch(), [refetch]);
  const groups: [string, ResourceService[]][] = [];
  for (const s of index.data?.services ?? []) {
    // IAM and STS are the Access space's (resources-index keeps them under Access only); their pages stay at /resources/iam and /resources/sts.
    if (s.group === ACCESS_GROUP) continue;
    const g = groups.find(([name]) => name === s.group);
    if (g) g[1].push(s);
    else groups.push([s.group, [s]]);
  }
  // `?group=`: a breadcrumb's group links here. The page opens at that heading (once the groups are drawn) and the heading is marked.
  const picked = (useSearch({ strict: false }) as { group?: string }).group;
  const drawn = index.data !== undefined;
  useEffect(() => {
    if (picked && drawn) document.getElementById(groupId(picked))?.scrollIntoView({ block: "start", behavior: "smooth" });
  }, [picked, drawn]);
  return (
    <>
      <PageHeader
        title="Resources"
        sub={
          <>
            <span className="text-foreground">Everything you can create and poke, grouped by what it is for.</span> Pick a service to see its resources.
          </>
        }
        refresh={<RefreshControl updatedAt={index.dataUpdatedAt} fetching={index.isFetching} onRefresh={refresh} interval={false} />}
        actions={
          sleeping > 0 ? (
            <Button variant="outline" size="sm" className="bg-card" onClick={() => setWake(true)} title="Lists each resting service, which starts it and holds its memory until it has been idle again" data-testid="count-sleeping">
              Count the {sleeping} resting {sleeping === 1 ? "service" : "services"} too
            </Button>
          ) : undefined
        }
      />
      {index.isError && !index.data ? (
        <ErrorBlock what="The resources could not be counted" error={index.error} hint={HINT} onRetry={refresh} retrying={index.isFetching} testId="resources-error" />
      ) : !index.data ? (
        <div className="grid gap-6 md:grid-cols-2 xl:grid-cols-3" data-testid="resources-loading">
          {[0, 1, 2, 3, 4, 5].map((i) => (
            <Skeleton key={i} className="h-[86px] rounded-[var(--radius-card)]" />
          ))}
        </div>
      ) : (
        <div data-testid="resources-index">
          {groups.map(([group, services]) => (
            <section key={group} id={groupId(group)} className="mb-10 scroll-mt-24" aria-labelledby={`${groupId(group)}-h`} data-testid={`group-${groupId(group)}`} data-picked={group === picked || undefined}>
              <h2 id={`${groupId(group)}-h`} className={cn("-ml-3 border-l-2 border-transparent pl-3 text-[17px] leading-6 font-semibold tracking-[-0.01em] text-bright transition-colors", group === picked && "border-primary")}>
                {group}
              </h2>
              <div className="mt-4 grid gap-6 md:grid-cols-2 xl:grid-cols-3">
                {services.map((s) => (
                  <ServiceCard key={s.name} s={s} held={heldWords(held, s.name)} />
                ))}
              </div>
            </section>
          ))}
        </div>
      )}
    </>
  );
}
