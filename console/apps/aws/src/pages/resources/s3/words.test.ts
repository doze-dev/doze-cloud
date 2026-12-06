import { describe, expect, test } from "bun:test";
import { baseName, copySource, longDate, nameProblems, nameRefusal, parentPrefix, regionWords, shortDate, size, suggestName, uploadKey, versioningOf, whenMs, wiredChip, callKey, storageWords, firstEnableWords, fifoDestinationHint, copyNotifies, notifiedWords } from "./words";

describe("S3 words", () => {
  test("a Region and a time are written as the AWS console writes them", () => {
    expect(regionWords("us-east-1")).toBe("US East (N. Virginia) us-east-1");
    expect(regionWords("zz-nowhere-9")).toBe("zz-nowhere-9");
    expect(longDate(Date.UTC(2026, 10, 8, 17, 22, 10) / 1000)).toBe("November 8, 2026, 17:22:10 (UTC+00:00)");
    expect(shortDate("2026-11-07T16:21:05Z")).toBe("Nov 7, 2026, 16:21:05 (UTC+00:00)");
    expect(longDate(undefined)).toBe("-");
    expect(whenMs("1794075730000")).toBe(1794075730000);
  });

  test("a size is to the kilobyte, one decimal", () => {
    expect(size(0)).toBe("0 B");
    expect(size(212 * 1024)).toBe("212.0 KB");
    expect(size(38.6 * 1024 * 1024)).toBe("38.6 MB");
    expect(size(undefined)).toBe("-");
  });

  test("versioning is off for a bucket that never had it", () => {
    expect(versioningOf(undefined)).toBe("Disabled");
    expect(versioningOf("Suspended")).toBe("Suspended");
  });

  test("a name is checked against the naming rules and a better one is offered", () => {
    expect(nameProblems("market-exports")).toEqual([]);
    expect(nameProblems("Market_Exports")).toEqual(["has an uppercase letter and an underscore"]);
    expect(nameProblems("ab")).toContain("is shorter than 3 characters");
    expect(nameProblems("a..b")).toContain("has two periods in a row");
    expect(nameProblems("-abc")).toContain("does not begin with a letter or a number");
    expect(suggestName("Market_Exports")).toBe("market-exports");
    expect(nameRefusal("Market_Exports")).toEqual({ why: "Market_Exports has an uppercase letter and an underscore, which the naming rules do not allow.", suggestion: "Change the name, for example to market-exports." });
    expect(nameRefusal("market-exports")).toBeNull();
  });

  test("a copy's source is encoded as S3 reads it", () => {
    expect(copySource("b", "a b/c.txt")).toBe("b/a%20b/c.txt");
    expect(copySource("b", "k", "v 1")).toBe("b/k?versionId=v%201");
  });

  test("an upload's key is the folder it is put in plus the path inside the folder chosen", () => {
    expect(uploadKey("banners/", { name: "hero.jpg" })).toBe("banners/hero.jpg");
    expect(uploadKey("", { name: "hero.jpg", webkitRelativePath: "autumn/hero.jpg" })).toBe("autumn/hero.jpg");
    expect(baseName("a/b/c.txt")).toBe("c.txt");
    expect(baseName("a/b/")).toBe("b");
    expect(parentPrefix("a/b/")).toBe("a/");
    expect(parentPrefix("a/")).toBe("");
  });
});

test("a Wired to chip names the destination with its kind in brackets", () => {
  expect(wiredChip("Notifies Lambda function", "resize-product-image")).toBe("resize-product-image (Lambda)");
  expect(wiredChip("Notifies SQS queue", "image-events")).toBe("image-events (SQS)");
  expect(wiredChip("Notifies SNS topic", "t")).toBe("t (SNS)");
  expect(wiredChip("Something else", "x")).toBe("x");
});

test("the key a recorded call acted on is the rest of its resource after the bucket", () => {
  expect(callKey("b", "b/sku-1.jpg")).toBe("sku-1.jpg");
  expect(callKey("b", "b/a/b.jpg")).toBe("a/b.jpg");
  expect(callKey("b", "b")).toBeNull();
  expect(callKey("b", "bb/x")).toBeNull();
  expect(callKey("b", null)).toBeNull();
});

test("a storage class is named as the AWS console names it", () => {
  expect([undefined, "STANDARD_IA", "ONEZONE_IA", "INTELLIGENT_TIERING", "GLACIER_IR", "GLACIER", "DEEP_ARCHIVE"].map(storageWords)).toEqual(["Standard", "Standard-IA", "One Zone-IA", "Intelligent-Tiering", "Glacier Instant Retrieval", "Glacier Flexible Retrieval", "Glacier Deep Archive"]);
  expect(storageWords("SOMETHING_NEW")).toBe("Something new");
});

test("the first enabling of versioning is explained, and said not to apply to a bucket that had it already", () => {
  expect(firstEnableWords("b", undefined)).toContain("up to 15 minutes to reach every part of S3; until then a GET for a new object may return 404 NoSuchKey, so wait before writing or deleting. In doze-cloud it applies at once");
  expect(firstEnableWords("product-images", "Enabled")).toContain("product-images has had versioning enabled already, so this does not apply.");
});

test("the SQS destination hint names the FIFO queues that are left out of the list", () => {
  expect(fifoDestinationHint([])).toBe("FIFO queues are not supported as a destination: naming one by its ARN is refused with InvalidArgument.");
  expect(fifoDestinationHint(["orders-events.fifo"])).toBe("FIFO queues are not supported as a destination: orders-events.fifo is a FIFO queue, so it is not in the list, and naming it by its ARN is refused with InvalidArgument.");
  expect(fifoDestinationHint(["a.fifo", "b.fifo"])).toContain("a.fifo and b.fifo are FIFO queues, so they are not in the list");
});

test("a copy names the notifications it sets off, by event and key filter", () => {
  const rule = (name: string, events: string[], prefix = "", suffix = "") => ({ name, events, prefix, suffix });
  expect(copyNotifies("product-images", "a/b.jpg", [rule("resize", ["s3:ObjectCreated:*"], "", ".jpg"), rule("inventory", ["s3:ObjectRemoved:*"])])).toBe("A copy is written as a new object, so product-images notifies resize again.");
  expect(copyNotifies("b", "x.png", [rule("resize", ["s3:ObjectCreated:*"], "", ".jpg")])).toBe("A copy is written as a new object, so a rule that fires on creation would notify; b has none for x.png.");
  expect(copyNotifies("b", "k", [rule("one", ["s3:ObjectCreated:Copy"]), rule("two", ["s3:ObjectCreated:*"]), rule("one", ["s3:ObjectCreated:*"])])).toContain("notifies one and two again");
});

test("the destinations a creation notifies agree with the verb", () => {
  expect(notifiedWords(["resize-product-image"])).toBe("resize-product-image is notified when an object is created in the bucket");
  expect(notifiedWords(["resize-product-image", "inventory"])).toBe("resize-product-image and inventory are notified when an object is created in the bucket");
});
