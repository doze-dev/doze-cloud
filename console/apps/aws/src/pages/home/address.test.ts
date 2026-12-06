import { describe, expect, it } from "bun:test";
import { addressLabel, dozeName, overviewSub } from "./address";

describe("addressLabel", () => {
  it("says IP and port for an address of numbers, an IPv6 one or localhost", () => {
    expect(addressLabel("http://127.0.0.1:4566")).toBe("IP and port");
    expect(addressLabel("http://[::1]:4566")).toBe("IP and port");
    expect(addressLabel("http://localhost:4566")).toBe("IP and port");
    expect(addressLabel(undefined)).toBe("IP and port");
  });
  it("says .doze name for a name, as the doze app gives under names", () => {
    expect(addressLabel("http://aws.market.doze:4566")).toBe(".doze name");
  });
});

describe("dozeName", () => {
  it("is the name the instance answers on under the doze app, without the port", () => {
    expect(dozeName("http://aws.market.doze:4566")).toBe("aws.market.doze");
    expect(dozeName("http://aws.shop.doze:4566/")).toBe("aws.shop.doze");
  });
  it("is null for an instance on its own", () => {
    expect(dozeName("http://127.0.0.1:4566")).toBeNull();
    expect(dozeName("http://localhost:4566")).toBeNull();
    expect(dozeName("http://[::1]:4566")).toBeNull();
    expect(dozeName(undefined)).toBeNull();
    // A name a person advertised is not the doze app's.
    expect(dozeName("http://aws.internal.example:4566")).toBeNull();
  });
});

describe("overviewSub", () => {
  it("says running on its own only of an instance that is", () => {
    expect(overviewSub("http://127.0.0.1:4566")).toContain("Running on its own it has one address");
    expect(overviewSub("http://aws.market.doze:4566")).not.toContain("on its own");
  });
  it("names the real .doze name under the doze app", () => {
    expect(overviewSub("http://aws.shop.doze:4566")).toContain("The doze app hosts it, so it answers on aws.shop.doze,");
  });
});
