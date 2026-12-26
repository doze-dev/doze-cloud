// The world the SES pages are drawn in ("shop"), made with the real AWS CLI against a doze-cloud: a verified domain, a configuration
// set whose events go to an SNS topic, a template, and the mail a shop sends (a sign-up's verification link in text, an order
// confirmation in HTML with a remote image and an invoice attached, a welcome in HTML with a link, copied (Cc) and blind-copied (Bcc), a templated shipping note, and sends to the mailbox
// simulator's bounce and complaint addresses), with one address on the suppression list.
// `bun e2e/tests/ses-seed.ts http://127.0.0.1:46400` seeds a running one by hand.
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { aws } from "../server";

export const FROM = "orders@shop.example";
export const TEMPLATE = "order-shipped";
export const SET = "transactional";

/** The HTML order confirmation: a remote logo (blocked until asked for) and a PDF invoice. */
function orderMessage(): string {
  const html = '<html><body style="font-family:sans-serif"><img src="https://cdn.shop.example/logo.png" alt="Shop" width="120"><h1>Thank you, Carol</h1><p>Order <b>#1042</b> is confirmed: 2 items, &pound;38.50.</p><p><a href="https://shop.example/orders/1042">See your order</a></p></body></html>';
  const pdf = Buffer.from("%PDF-1.4 invoice 1042").toString("base64");
  return [
    `From: Shop <${FROM}>`,
    "To: carol@example.com",
    "Subject: Order #1042 confirmed",
    "MIME-Version: 1.0",
    'Content-Type: multipart/mixed; boundary="b1"',
    "",
    "--b1",
    'Content-Type: multipart/alternative; boundary="b2"',
    "",
    "--b2",
    "Content-Type: text/plain; charset=UTF-8",
    "",
    "Thank you, Carol. Order #1042 is confirmed: 2 items, GBP 38.50.",
    "--b2",
    "Content-Type: text/html; charset=UTF-8",
    "",
    html,
    "--b2--",
    "--b1",
    'Content-Type: application/pdf; name="invoice-1042.pdf"',
    'Content-Disposition: attachment; filename="invoice-1042.pdf"',
    "Content-Transfer-Encoding: base64",
    "",
    pdf,
    "--b1--",
    "",
  ].join("\r\n");
}

export function seedSes(endpoint: string): void {
  const cli = (args: string[]) => {
    const r = aws(endpoint, args);
    if (r.code !== 0) throw new Error(`aws ${args.join(" ")}\n${r.out}`);
    return r.out;
  };
  const dir = mkdtempSync(join(tmpdir(), "ses-seed-"));
  const file = (name: string, value: unknown) => {
    const path = join(dir, name);
    writeFileSync(path, typeof value === "string" ? value : JSON.stringify(value));
    return `file://${path}`;
  };
  cli(["sesv2", "create-email-identity", "--email-identity", "shop.example"]);
  cli(["ses", "verify-email-identity", "--email-address", "support@shop.example"]);
  const topic = (JSON.parse(cli(["sns", "create-topic", "--name", "ses-events"])) as { TopicArn: string }).TopicArn;
  cli(["sesv2", "create-configuration-set", "--configuration-set-name", SET, "--suppression-options", "SuppressedReasons=BOUNCE,COMPLAINT"]);
  cli(["sesv2", "create-configuration-set-event-destination", "--configuration-set-name", SET, "--event-destination-name", "to-sns", "--event-destination", file("dest.json", { Enabled: true, MatchingEventTypes: ["SEND", "DELIVERY", "BOUNCE", "COMPLAINT"], SnsDestination: { TopicArn: topic } })]);
  cli(["sesv2", "create-email-template", "--template-name", TEMPLATE, "--template-content", file("tpl.json", {
    Subject: "Your order {{order}} is on its way",
    Text: "Hello {{name}},\n\nOrder {{order}} left our warehouse.{{#each items}}\n- {{this}}{{/each}}",
    Html: "<h1>Hello {{name}}</h1><p>Order <b>{{order}}</b> left our warehouse.</p><ul>{{#each items}}<li>{{this}}</li>{{/each}}</ul>{{#if gift}}<p>Gift wrapped.</p>{{/if}}",
  })]);
  const simple = (to: string, subject: string, text: string) =>
    cli(["sesv2", "send-email", "--from-email-address", FROM, "--destination", `ToAddresses=${to}`, "--configuration-set-name", SET, "--content", file(`s-${to}.json`, { Simple: { Subject: { Data: subject }, Body: { Text: { Data: text } } } })]);
  simple("ann@example.com", "Verify your address", "Hello Ann,\n\nOpen https://shop.example/verify?t=7f3a9c to verify your address.\n\nShop");
  cli(["ses", "send-raw-email", "--cli-input-json", file("raw.json", { RawMessage: { Data: Buffer.from(orderMessage()).toString("base64") }, ConfigurationSetName: SET })]);
  cli(["sesv2", "send-email", "--from-email-address", FROM, "--destination", "ToAddresses=bob@example.com", "--content", file("t.json", { Template: { TemplateName: TEMPLATE, TemplateData: JSON.stringify({ name: "Bob", order: "#1043", items: ["Tea", "Oat biscuits"], gift: true }) } })]);
  cli(["sesv2", "send-email", "--from-email-address", FROM, "--destination", "ToAddresses=ann@example.com,CcAddresses=carol@example.com,BccAddresses=bob@example.com", "--content", file("w.json", { Simple: { Subject: { Data: "Welcome to Shop" }, Body: { Html: { Data: '<p>Hello Ann,</p><p><a href="https://shop.example/welcome?t=5d1e">Finish setting up</a></p>' }, Text: { Data: "Hello Ann, finish setting up: https://shop.example/welcome?t=5d1e" } } } })]);
  simple("bounce@simulator.amazonses.com", "Password reset", "Reset your password: https://shop.example/reset?t=19be");
  simple("complaint@simulator.amazonses.com", "Spring offers", "Ten per cent off this week.");
  cli(["sesv2", "put-suppressed-destination", "--email-address", "dave@example.com", "--reason", "COMPLAINT"]);
}

if (import.meta.main) {
  const endpoint = process.argv[2];
  if (!endpoint) throw new Error("usage: bun e2e/tests/ses-seed.ts <endpoint>");
  seedSes(endpoint);
}
