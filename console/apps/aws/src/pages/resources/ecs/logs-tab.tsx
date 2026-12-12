// A task's Logs tab: each container's events from CloudWatch Logs, where the awslogs driver of its task definition sends them,
// newest last. Read again every few seconds while the task runs; a container whose logs go elsewhere says so.
import { ScrollTextIcon } from "lucide-react";
import { Link } from "@tanstack/react-router";
import { useState } from "react";
import { Badge } from "@doze/ui/components/ui/badge";
import { Button } from "@doze/ui/components/ui/button";
import { callOp, on, useOpQuery, type Target } from "../deep/api";
import { Card, Loaded, Made } from "../deep/parts";
import type { DeepProps } from "../deep/registry";
import { EventList, type LogEvent } from "../logs/events";
import { useQuery } from "@tanstack/react-query";
import { type ContainerDef, type ContainerLogs, type Task, containerLogs, stillWriting } from "./logs-model";

/** How often a running task's logs are read again. */
const EVERY_MS = 3000;
/** The most events read for one container. */
const MOST = 200;

type Events = { events?: LogEvent[] };

function ContainerCard({ c, live }: { c: ContainerLogs; live: boolean }) {
  const [wrap, setWrap] = useState(true);
  const { group, stream } = c;
  const q = useQuery({
    queryKey: ["resources", "deep", "logs", "groups", group, "ecs-events", stream],
    queryFn: ({ signal }) => callOp<Events>(on.group(group ?? ""), "FilterLogEvents", { logStreamNames: [stream], limit: MOST }, signal),
    enabled: group !== null && stream !== null,
    retry: false,
    refetchInterval: live ? EVERY_MS : false,
  });
  const title = (
    <span className="flex items-center gap-2.5">
      <span className="font-mono">{c.name}</span>
      {c.status && <Badge variant="outline">{c.status}</Badge>}
    </span>
  );
  if (!group || !stream) {
    return (
      <Card title={title} lede={c.why} testId={`ecs-logs-${c.name}`}>
        {group && (
          <Button asChild variant="outline" size="sm">
            <Link to="/resources/$service/$kind/$name" params={{ service: "logs", kind: "groups", name: group }}>
              Open {group}
            </Link>
          </Button>
        )}
      </Card>
    );
  }
  const lede = (
    <>
      In <span className="font-mono text-foreground">{group}</span>, stream <span className="font-mono text-foreground">{stream}</span>
    </>
  );
  const actions = (
    <>
      <Button variant="ghost" size="sm" onClick={() => setWrap((w) => !w)}>
        {wrap ? "One line each" : "Wrap lines"}
      </Button>
      <Button asChild variant="outline" size="sm">
        <Link to="/resources/$service/$kind/$name" params={{ service: "logs", kind: "streams", name: stream }} search={{ group }}>
          <ScrollTextIcon className="size-4" /> Open the stream
        </Link>
      </Button>
    </>
  );
  // A stream the task has not written yet is refused as not there: said as an empty list.
  const missing = q.error && /ResourceNotFound/.test(String((q.error as { code?: string }).code ?? q.error));
  return (
    <Card title={title} lede={lede} actions={actions} testId={`ecs-logs-${c.name}`}>
      {missing ? (
        <p className="text-[13.5px] text-muted-foreground">Nothing written yet.</p>
      ) : (
        <Loaded q={q} what="The events">
          {(d) => <EventList events={d.events ?? []} group={group} wrap={wrap} empty={live ? "Nothing written yet; read again every 3 seconds." : "This container wrote nothing."} testId={`ecs-events-${c.name}`} />}
        </Loaded>
      )}
    </Card>
  );
}

export function LogsTab({ d }: DeepProps) {
  const t: Target = { service: "ecs", kind: "tasks", name: d.name };
  const tasks = useOpQuery<{ tasks?: Task[] }>(t, "DescribeTasks", {}, ["logs-task"], true, (data) => (stillWriting(data?.tasks?.[0]) ? EVERY_MS : false));
  const task = tasks.data?.tasks?.[0];
  const arn = task?.taskDefinitionArn ?? "";
  const def = useOpQuery<{ taskDefinition?: { containerDefinitions?: ContainerDef[] } }>(t, "DescribeTaskDefinition", { taskDefinition: arn }, ["logs-def", arn], arn !== "");
  return (
    <div className="flex flex-col gap-6" data-testid="ecs-logs">
      <Loaded q={tasks} what="The task">
        {() => (
          <Loaded q={def} what="Its task definition">
            {(dd) => (
              <>
                {containerLogs(task ?? {}, dd.taskDefinition?.containerDefinitions ?? []).map((c) => (
                  <ContainerCard key={c.name} c={c} live={stillWriting(task)} />
                ))}
              </>
            )}
          </Loaded>
        )}
      </Loaded>
      <Made ops={["DescribeTasks", "DescribeTaskDefinition", "FilterLogEvents"]} />
    </div>
  );
}
