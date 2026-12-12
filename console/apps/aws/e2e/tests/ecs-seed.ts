// ECS made as a client makes it, with the real AWS CLI: a cluster, a task definition of two containers (one sending its output to
// CloudWatch Logs), and a service of it. With no container engine the service's tasks cannot start, which its events say; with
// one (`--containers-socket`), they run. `bun e2e/tests/ecs-seed.ts http://127.0.0.1:46500 market` seeds a running one by hand.
import { aws } from "../server";

export type Seeded = { cluster: string; family: string; service: string; group: string };

/** Makes cluster `cluster`, task definition `<cluster>-web` and service `web` running `count` of it. */
export function seedEcs(endpoint: string, cluster: string, count = 1): Seeded {
  const cli = (args: string[]) => {
    const r = aws(endpoint, [...args, "--output", "json"]);
    if (r.code !== 0) throw new Error(`aws ${args.join(" ")}\n${r.out}`);
    return r.out.trim() === "" ? {} : JSON.parse(r.out);
  };
  const family = `${cluster}-web`;
  const group = `/ecs/${cluster}`;
  cli(["ecs", "create-cluster", "--cluster-name", cluster]);
  cli(["logs", "create-log-group", "--log-group-name", group]);
  const containers = [
    {
      name: "web",
      image: "alpine:3",
      essential: true,
      memory: 64,
      portMappings: [{ containerPort: 8080 }],
      command: ["sh", "-c", 'echo "web listening on 8080"; while true; do printf "HTTP/1.0 200 OK\\r\\n\\r\\nhello" | nc -l -p 8080; echo "served a request"; done'],
      logConfiguration: { logDriver: "awslogs", options: { "awslogs-group": group, "awslogs-region": "us-east-1", "awslogs-stream-prefix": "ecs" } },
      stopTimeout: 2,
    },
    { name: "sidecar", image: "alpine:3", essential: false, memory: 32, command: ["sleep", "3600"], stopTimeout: 2 },
  ];
  cli(["ecs", "register-task-definition", "--family", family, "--network-mode", "awsvpc", "--requires-compatibilities", "FARGATE", "--cpu", "256", "--memory", "512", "--container-definitions", JSON.stringify(containers)]);
  cli(["ecs", "create-service", "--cluster", cluster, "--service-name", "web", "--task-definition", family, "--desired-count", String(count), "--launch-type", "FARGATE", "--network-configuration", "awsvpcConfiguration={subnets=[subnet-local],assignPublicIp=DISABLED}"]);
  return { cluster, family, service: "web", group };
}

/** Deletes what {@link seedEcs} made, the cluster last: its network on the engine goes with it, once the service's tasks have
 * stopped (a scratch server's data is thrown away, so a cluster left behind would leave its network). */
export async function unseedEcs(endpoint: string, s: Seeded): Promise<void> {
  aws(endpoint, ["ecs", "delete-service", "--cluster", s.cluster, "--service", s.service, "--force"]);
  for (let i = 0; i < 60; i++) {
    if (aws(endpoint, ["ecs", "delete-cluster", "--cluster", s.cluster]).code === 0) return;
    await Bun.sleep(1000);
  }
}

if (import.meta.main) {
  const [endpoint, cluster] = process.argv.slice(2);
  console.log(seedEcs(endpoint, cluster ?? "market"));
}
