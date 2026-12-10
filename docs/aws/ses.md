# SES in doze-cloud: reading what your app sent

doze-cloud runs SES (both APIs: `ses`, the v1 email API, and `sesv2`) inside `doze-aws`. Nothing is delivered. Every message
your app sends is kept, with what SES would have done with it (sent, delivered, bounced, complained about), so you can see
exactly what went out, read it from your tests, and exercise your bounce and complaint handling. A real copy reaches a real
inbox only if you set up the relay below.

## Sending

Point your SDK at doze-aws as for any other service (`eval "$(doze-aws env)"`). The sender must be a verified identity, as on
AWS; locally an identity is verified the moment you make it:

```sh
aws sesv2 create-email-identity --email-identity example.com     # a domain: any address @example.com may send
aws ses verify-email-identity --email-address me@example.org      # or one address
aws sesv2 send-email --from-email-address orders@example.com \
  --destination ToAddresses=ann@example.net \
  --content 'Simple={Subject={Data=Hello},Body={Text={Data="Open https://app.example/verify?t=abc"}}}'
```

doze-aws logs one line for each message it accepts:

```
INFO ses: SendEmail from orders@example.com to ann@example.net "Hello" (Delivery) 0100019... http://127.0.0.1:4567/resources/ses/sent/0100019...
```

The account is out of the SES sandbox by default: any recipient is accepted. `--ses-sandbox` (or `DOZE_AWS_SES_SANDBOX=true`, or
`ses-sandbox = true` in `doze-aws.toml`) behaves as a new AWS account does: recipients must be verified too (or the mailbox
simulator), and at most 200 messages are accepted in 24 hours.

## What happens to a message

| Recipient | What SES does, and doze-cloud too |
|---|---|
| `success@simulator.amazonses.com` | delivered |
| `bounce@simulator.amazonses.com` | a permanent bounce (`5.1.1`) |
| `ooto@simulator.amazonses.com` | delivered (the out-of-office reply is not sent) |
| `complaint@simulator.amazonses.com` | delivered, then a complaint |
| `suppressionlist@simulator.amazonses.com` | a permanent bounce, as if it were on SES's global suppression list |
| an address on your account's suppression list | a permanent bounce (`OnAccountSuppressionList`) |
| anyone else | delivered |

A label after `+` is allowed (`bounce+order-42@simulator.amazonses.com`). The simulator's addresses never join your suppression
list. A message carrying the EICAR anti-virus test file is rejected. A templated send whose data lacks a value the template
names is accepted and fails with a `Rendering Failure` event, as on AWS.

These events go to your configuration set's event destinations (SNS topics, EventBridge buses, CloudWatch metrics) and to an
identity's notification topics, in SES's JSON.

## Reading sent mail

The sent-mail address is doze-aws's own, on the same port as the APIs, unsigned. Under `--auth verify` it needs your secret key
in the `X-Doze-Key` header.

| Request | Answer |
|---|---|
| `GET /_doze/ses/messages` | the kept messages, newest first |
| `GET /_doze/ses/messages?to=ann@example.net&from=&subject=verify&since=2026-12-10T09:00:00Z&region=&limit=10` | the same, filtered (every filter given must hold; `to` and `from` take `*` globs; `subject` is "contains", any case; `since` also takes milliseconds) |
| `GET /_doze/ses/messages/<id>` | one message: its headers, text, HTML, attachments, events, relay outcome, and the raw message |
| `GET /_doze/ses/messages/<id>/raw` | the message as sent (`message/rfc822`) |
| `GET /_doze/ses/messages/<id>/attachments/<n>` | one attachment's bytes |
| `DELETE /_doze/ses/messages` | removes them all (or those the same filters name); answers `{"deleted": n}` |
| `POST /_doze/ses/messages/<id>/bounce` `{"recipient": "ann@example.net", "bounceType": "Permanent"}` | that recipient bounces (`Transient` too) |
| `POST /_doze/ses/messages/<id>/complaint` `{"recipient": "ann@example.net"}` | that recipient complains |
| `GET /_doze/ses/settings` | the sandbox, the bounds and the relay (never its password) |

A bounce or complaint made this way is published to the message's event destinations and the identity's topics, counted in
the account's statistics, and puts the address on the suppression list when the account (or the configuration set) suppresses
for that reason, all as AWS does when a real mailbox bounces.

```sh
curl -s 'http://127.0.0.1:4566/_doze/ses/messages?to=ann@example.net&limit=1' | jq '.messages[0] | {id, subject, outcome}'
curl -s "http://127.0.0.1:4566/_doze/ses/messages/$ID" | jq -r .message.text
curl -s -X POST -H 'content-type: application/json' -d '{"recipient":"ann@example.net"}' \
  "http://127.0.0.1:4566/_doze/ses/messages/$ID/bounce" | jq '.events[-1]'
curl -s -X DELETE http://127.0.0.1:4566/_doze/ses/messages
```

### From a test

A sign-up test that follows the verification link the app mailed:

```python
import json, re, urllib.request

ENDPOINT = "http://127.0.0.1:4566"

def sent_to(address):
    with urllib.request.urlopen(f"{ENDPOINT}/_doze/ses/messages?to={address}&limit=1") as r:
        messages = json.load(r)["messages"]
    assert messages, f"nothing was sent to {address}"
    with urllib.request.urlopen(f"{ENDPOINT}/_doze/ses/messages/{messages[0]['id']}") as r:
        return json.load(r)

def test_sign_up_sends_a_verification_link(app):
    app.sign_up("ann@example.net")
    mail = sent_to("ann@example.net")
    assert mail["subject"] == "Verify your address"
    link = re.search(r"https://\S+/verify\?t=\w+", mail["message"]["text"]).group(0)
    assert app.get(link).status_code == 200

def teardown_function():
    urllib.request.urlopen(urllib.request.Request(f"{ENDPOINT}/_doze/ses/messages", method="DELETE"))
```

## How much is kept

The newest 1,000 messages or 50 MB, whichever is reached first; the oldest go. `--ses-max-messages` and `--ses-max-mb` change
both. The messages are under the data directory (`ses/ses.redb`) and survive a restart; `doze-aws data` shows them.

## A real copy in a real inbox

Off by default. Name an SMTP server and the recipients it may send to, and each accepted message is also sent through it, to
those recipients and no one else:

```toml
# doze-aws.toml
ses-relay-host = "smtp.gmail.com"
ses-relay-port = 587
ses-relay-tls = "starttls"          # starttls (required), tls (port 465), or none (a local catcher)
ses-relay-username = "me@gmail.com"
ses-relay-allow = ["me+*@gmail.com", "*@my-team.example"]
```

The password is read from `DOZE_AWS_SES_RELAY_PASSWORD` or from a file (`ses-relay-password-file`, its first line), and is
never written to a log or shown. A recipient the allowlist does not name is left out of the copy; when none is named, nothing
is sent. The mailbox simulator's addresses are never relayed. What the relay did (sent, failed and why, skipped) is shown on the
message.

## What is not built

Receiving mail (receipt rules, `SendBounce`) is planned. Custom verification emails, dedicated IPs, the deliverability dashboard,
Virtual Deliverability Manager, export and import jobs, tenants and multi-region endpoints are not built. See
[COMPATIBILITY.md](COMPATIBILITY.md) for every operation and every difference.
