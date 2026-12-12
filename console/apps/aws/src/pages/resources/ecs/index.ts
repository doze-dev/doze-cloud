// ECS's pages: a task's Logs tab reads each container's events where its task definition sends them.
import { lazy } from "react";
import { register } from "../deep/registry";

register("ecs", { logs: { page: lazy(() => import("./logs-tab").then((m) => ({ default: m.LogsTab }))) } });
