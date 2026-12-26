# Email: reading what your app sent

Mail sent through SES is kept, not delivered. You read it in the console, or fetch it in a test and follow the link
inside. Both SES APIs work, `ses` and `sesv2`. A real copy goes to a real inbox only if you set up [the
relay](#a-real-copy-in-a-real-inbox).

## Send something

As on AWS, the sender must be a verified identity. Here an identity is verified the moment you make it.

```sh
aws sesv2 create-email-identity --email-identity example.com     # any address at example.com may send
aws sesv2 send-email --from-email-address orders@example.com \
  --destination ToAddresses=ann@example.net \
  --content 'Simple={Subject={Data=Hello},Body={Text={Data="Open https://app.example/verify?t=abc"}}}'
```

doze-cloud writes a line for each message, with a link to it in the console:

```
INFO aws_ses::events: ses: SendEmail from orders@example.com to ann@example.net "Hello" (Delivery) 010001a2… http://127.0.0.1:4567/resources/ses/sent/010001a2…
```

In the console, SES is a mail reader: the recipients, each one's messages, and the message with its text, HTML, headers
and attachments. Pictures from the network stay blocked until you ask for them.

## Read it from a test

```console
$ curl -s 'http://localhost:4566/_doze/ses/messages?to=ann@example.net&limit=1' |
    jq '.messages[0] | {id, subject, outcome}'
{
  "id": "010001a2b300260d-1dfa6424-e4d6-4302-9498-787c3c4544db-000000",
  "subject": "Hello",
  "outcome": "Delivery"
}
$ curl -s "http://localhost:4566/_doze/ses/messages/$ID" | jq -r .message.text
Open https://app.example/verify?t=abc
```

A sign-up test, in Python:

```python
import json, re, urllib.request

MAIL = "http://localhost:4566/_doze/ses/messages"

def newest_mail_to(address):
    with urllib.request.urlopen(f"{MAIL}?to={address}&limit=1") as r:
        messages = json.load(r)["messages"]
    assert messages, f"nothing was sent to {address}"
    with urllib.request.urlopen(f"{MAIL}/{messages[0]['id']}") as r:
        return json.load(r)

def test_sign_up_sends_a_link(app):
    app.sign_up("ann@example.net")
    mail = newest_mail_to("ann@example.net")
    link = re.search(r"https://\S+/verify\?t=\w+", mail["message"]["text"]).group(0)
    assert app.get(link).status_code == 200
```

The addresses, all under `/_doze/ses`:

| Request | |
|---|---|
| `GET /messages` | the kept messages, newest first. Filters: `to`, `from` (both take `*`), `subject` (contains), `since` (a time), `region`, `limit`, and `q`, which searches subject, sender and recipients |
| `GET /messages/<id>` | one message: headers, text, HTML, attachments, and what became of it |
| `GET /messages/<id>/raw` | the message exactly as sent |
| `GET /messages/<id>/attachments/<n>` | one attachment |
| `GET /recipients` | every address that was written to, with how many messages. Takes the same filters |
| `DELETE /messages` | removes all, or those the filters name |
| `POST /messages/<id>/bounce` | makes one recipient bounce: `{"recipient": "ann@example.net", "bounceType": "Permanent"}`, or `Transient` |
| `POST /messages/<id>/complaint` | makes one recipient complain: `{"recipient": "ann@example.net"}` |
| `GET /settings` | the sandbox, the limits and the relay, without its password |

A `POST` with a body needs the header `content-type: application/json`. With `--auth verify`, all of them need your secret key in
`X-Doze-Key`.

## Bounces and complaints

A message to an ordinary address counts as delivered. To test your handling of the rest, bounce a message as above, or
write to one of SES's simulator addresses:

| Recipient | What happens |
|---|---|
| `success@simulator.amazonses.com` | delivered |
| `bounce@simulator.amazonses.com` | bounces for good |
| `complaint@simulator.amazonses.com` | delivered, then a complaint |
| `ooto@simulator.amazonses.com` | delivered; the out-of-office reply is not sent |
| `suppressionlist@simulator.amazonses.com` | bounces, as an address on SES's own suppression list |
| an address on your account's suppression list | bounces |

A label is allowed, as in `bounce+order-42@simulator.amazonses.com`. A message with the EICAR test virus is rejected.

The events go to your configuration set's destinations (SNS, EventBridge, CloudWatch) and to the identity's topics, in
SES's own JSON. A real bounce or complaint also puts the address on the suppression list, if your account is set to do
that.

## The sandbox

A new AWS account may send only to verified addresses, 200 messages a day. Here you are out of that sandbox. To work
inside it, start with `--ses-sandbox`.

## How much is kept

The newest 1,000 messages or 50 MB, whichever comes first (`--ses-max-messages`, `--ses-max-mb`). They survive a
restart.

## A real copy in a real inbox

Name an SMTP server and who may get mail. Each message is still kept here, and a copy goes to those recipients and to
nobody else:

```toml
# doze-cloud-aws.toml
ses-relay-host = "smtp.gmail.com"
ses-relay-port = 587
ses-relay-tls = "starttls"          # or "tls" (port 465), or "none"
ses-relay-username = "me@gmail.com"
ses-relay-allow = ["me+*@gmail.com", "*@my-team.example"]
```

The password comes from the variable `DOZE_CLOUD_AWS_SES_RELAY_PASSWORD`, or from the first line of the file
`ses-relay-password-file` names. It is never logged or shown. With an empty allow list nothing is sent. The message's
page says what the relay did, and the Account tab can send a test message.

In a doze project these settings go in the `aws` block of `doze.hcl` instead; see
[Email](https://doze-dev.com/docs/aws/email/) on doze's site.

## What is missing

Receiving mail, custom verification emails, dedicated IPs, the deliverability dashboard, and import and export jobs.
Opens and clicks are never reported, because nobody opens the mail. The sending rate is not limited.
[COMPATIBILITY.md](COMPATIBILITY.md) has every operation, under "SES".
