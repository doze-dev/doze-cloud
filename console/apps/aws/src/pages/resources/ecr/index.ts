// ECR's pages: a repository's page opens with the commands that push to it.
import { lazy } from "react";
import { registerLead } from "../deep/registry";

registerLead("ecr", "repositories", lazy(() => import("./push").then((m) => ({ default: m.PushCommands }))));
