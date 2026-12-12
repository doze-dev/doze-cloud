// Where a task's containers write their logs: ECS's awslogs driver puts container `c` of task `id` in stream
// `<awslogs-stream-prefix>/c/id` of group `awslogs-group`. A container with another driver, or none, writes nowhere the
// console can read.

export type ContainerDef = { name?: string; logConfiguration?: { logDriver?: string; options?: Record<string, string> } };
export type TaskContainer = { name?: string; lastStatus?: string; exitCode?: number | null };
export type Task = { taskArn?: string; taskDefinitionArn?: string; lastStatus?: string; containers?: TaskContainer[] };

/** One container's logs: the group and stream they are in, or why there are none. */
export type ContainerLogs = { name: string; status: string | null; group: string | null; stream: string | null; why: string | null };

/** The task's id: the last part of its ARN (`arn:aws:ecs:<region>:<account>:task/<cluster>/<id>`). */
export const taskId = (arn: string): string => arn.slice(arn.lastIndexOf("/") + 1);

/** Each container of `task`, in its order, with where its logs are. */
export function containerLogs(task: Task, defs: readonly ContainerDef[]): ContainerLogs[] {
  const id = taskId(task.taskArn ?? "");
  return (task.containers ?? []).map((c) => {
    const name = c.name ?? "";
    const status = c.lastStatus ?? null;
    const log = defs.find((d) => d.name === name)?.logConfiguration;
    if (!log) return { name, status, group: null, stream: null, why: "No log configuration: its output goes nowhere the console can read." };
    if (log.logDriver !== "awslogs") return { name, status, group: null, stream: null, why: `Its log driver is ${log.logDriver ?? "not set"}; the console reads awslogs.` };
    const group = log.options?.["awslogs-group"] ?? "";
    const prefix = log.options?.["awslogs-stream-prefix"] ?? "";
    if (group === "") return { name, status, group: null, stream: null, why: "Its awslogs options name no group." };
    // Without a prefix ECS names the stream by the container's id on the engine, which a task does not report.
    if (prefix === "") return { name, status, group, stream: null, why: "Its awslogs options give no stream prefix, so the stream has the engine's id for a name." };
    return { name, status, group, stream: `${prefix}/${name}/${id}`, why: null };
  });
}

/** Whether a task can still write (its logs are read again while it runs). */
export const stillWriting = (task: Task | undefined): boolean => task !== undefined && task.lastStatus !== "STOPPED" && task.lastStatus !== "DEPROVISIONING";
