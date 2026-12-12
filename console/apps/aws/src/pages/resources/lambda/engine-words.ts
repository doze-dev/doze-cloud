// What a container-image function's Code tab says of where it runs.
import type { ContainerEngine } from "../../../api/types/ContainerEngine";

/** Where doze-cloud looks for an engine when none is configured (aws-containers' find.rs), in its order. */
export const SEARCHED = "DOCKER_HOST, then doze-containers' socket, then Docker Desktop's, OrbStack's, Colima's and Podman's";

/** What the Code tab of a container-image function says: the image runs in a container, on the engine doze-cloud uses (as far as
 * it is known: an engine is looked for at the first invocation, never by this page). */
export function engineWords(name: string, e: ContainerEngine | undefined): string {
  const lead = `${name} is deployed as a container image, so there is no code to show here.`;
  if (!e) return lead;
  if (e.engine) return `${lead} It runs in a container on ${e.engine}${e.version ? ` ${e.version}` : ""}, at ${e.socket}.`;
  if (e.failure) return `${lead} It cannot run yet: ${e.failure}`;
  const where = e.configured ? `the engine at ${e.socket}` : `the first engine it finds (${SEARCHED})`;
  return `${lead} It runs in a container on ${where}, from its first invocation.`;
}
