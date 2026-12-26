// What a repository's page opens with: the commands that log in, tag, push and pull, for the address `repositoryUri` gives (the
// one that works where doze-cloud runs: `localhost:<port>/<account>/<region>/<name>`, or the instance's `.doze` name).
import type { ResourceDetail } from "../../../api/types/ResourceDetail";
import { CodeBlock } from "../../card";
import { Card } from "../deep/parts";

const field = (d: ResourceDetail, label: string) => d.fields.find((f) => f.label === label)?.value ?? null;

/** The commands, for the repository at `uri` in `region`. */
export function commands(uri: string, region: string): string {
  const registry = uri.split("/")[0];
  return [
    `aws ecr get-login-password --region ${region} | docker login --username AWS --password-stdin ${registry}`,
    `docker tag my-image:latest ${uri}:latest`,
    `docker push ${uri}:latest`,
    `docker pull ${uri}:latest`,
  ].join("\n");
}

export function PushCommands({ d }: { d: ResourceDetail }) {
  const uri = field(d, "URI");
  if (!uri) return null;
  // arn:aws:ecr:<region>:<account>:repository/<name>
  const region = field(d, "ARN")?.split(":")[3] || "us-east-1";
  return (
    <Card
      className="mb-6"
      title="Push commands"
      lede={
        <>
          The password is a login token from GetAuthorizationToken and lasts 12 hours. The AWS CLI needs <span className="font-mono text-foreground">AWS_ENDPOINT_URL</span> pointing here (
          <span className="font-mono text-foreground">doze-cloud aws env</span>). A container engine that runs in a virtual machine (Docker Desktop, Colima, OrbStack, Podman) needs a trust step before it
          pushes here, described in doze-cloud's ECR guide.
        </>
      }
      testId="ecr-push"
    >
      <CodeBlock code={commands(uri, region)} what="Push commands copied" testId="ecr-push-commands" />
    </Card>
  );
}
