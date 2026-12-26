// The address an app reaches this doze-cloud at. A doze-cloud on its own has one: the IP and port it listens on, and every service
// answers there. The .doze name belongs to the doze app that hosts doze-cloud as a module: the console knows it only when the address
// it was told to say is that name (`dozeName`).
export const ADDRESS = { id: "ip", label: "IP and port" } as const;

/** What the address is: `IP and port` for an address of numbers (or localhost), `.doze name` for a name (under the doze app, with names
 * on, the address doze-cloud is told to say is the name's). */
export function addressLabel(endpoint: string | undefined): string {
  const host = hostOf(endpoint ?? "").replace(/:\d+$/, "").replace(/^\[|\]$/g, "");
  if (host === "" || host === "localhost" || /^\d{1,3}(\.\d{1,3}){3}$/.test(host) || host.includes(":")) return ADDRESS.label;
  return ".doze name";
}

/** The name used when no real one is known: the example stack's. */
export const EXAMPLE_NAME = "aws.market.doze";

/** The name this instance answers on under the doze app (`aws.market.doze` for `http://aws.market.doze:4566`), or `null` when it
 * runs on its own. Under the doze app the address it is told to say is a .doze name (the test Home's address label makes); on
 * its own it is numbers or localhost, or a name a person gave it, which is not the doze app's. */
export function dozeName(endpoint: string | undefined): string | null {
  if (addressLabel(endpoint) === ADDRESS.label) return null;
  const host = hostOf(endpoint ?? "").replace(/:\d+$/, "");
  return /\.doze$/i.test(host) ? host : null;
}

/** What Overview says of itself: "running on its own" only when it is, and the name it answers on when the doze app hosts it. */
export function overviewSub(endpoint: string | undefined): string {
  const name = dozeName(endpoint);
  if (name === null) return "Point an AWS SDK or the AWS CLI at this doze-cloud. Running on its own it has one address, and that one address serves every service.";
  return `Point an AWS SDK or the AWS CLI at this doze-cloud. The doze app hosts it, so it answers on ${name}, and that one address serves every service.`;
}

/** `127.0.0.1:4566` for `http://127.0.0.1:4566`. */
export function hostOf(endpoint: string): string {
  return endpoint.replace(/^https?:\/\//, "").replace(/\/$/, "");
}
