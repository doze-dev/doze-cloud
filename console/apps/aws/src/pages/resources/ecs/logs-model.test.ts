import { describe, expect, test } from "bun:test";
import { type ContainerDef, containerLogs, stillWriting, taskId } from "./logs-model";

const task = {
  taskArn: "arn:aws:ecs:us-east-1:111122223333:task/market/0f3a9c",
  lastStatus: "RUNNING",
  containers: [{ name: "web", lastStatus: "RUNNING" }, { name: "sidecar", lastStatus: "RUNNING" }, { name: "init", lastStatus: "STOPPED", exitCode: 0 }, { name: "bare" }],
};
const defs: ContainerDef[] = [
  { name: "web", logConfiguration: { logDriver: "awslogs", options: { "awslogs-group": "/ecs/market", "awslogs-stream-prefix": "ecs" } } },
  { name: "sidecar", logConfiguration: { logDriver: "json-file" } },
  { name: "init", logConfiguration: { logDriver: "awslogs", options: { "awslogs-group": "/ecs/market" } } },
];

describe("a task's logs", () => {
  test("the task id is the last part of its ARN", () => {
    expect(taskId(task.taskArn)).toBe("0f3a9c");
  });

  test("an awslogs container writes to prefix/container/task in its group", () => {
    const [web] = containerLogs(task, defs);
    expect(web).toEqual({ name: "web", status: "RUNNING", group: "/ecs/market", stream: "ecs/web/0f3a9c", why: null });
  });

  test("another driver, no prefix and no configuration each say why there is nothing to read", () => {
    const [, sidecar, init, bare] = containerLogs(task, defs);
    expect(sidecar.why).toContain("json-file");
    expect(init.stream).toBeNull();
    expect(init.group).toBe("/ecs/market");
    expect(init.why).toContain("no stream prefix");
    expect(bare.why).toContain("No log configuration");
    expect(bare.status).toBeNull();
  });

  test("a task writes until it has stopped", () => {
    expect(stillWriting(task)).toBe(true);
    expect(stillWriting({ lastStatus: "STOPPED" })).toBe(false);
    expect(stillWriting(undefined)).toBe(false);
  });
});
