# Push service

The push service turns a paired computer's signed request into an Apple push
alert with fixed text and identifiers only. Its source is
[`mobile/push-service`](../../mobile/push-service/). The official instance is
the Fly app `dure-push` in `nrt`, reached at `https://push.dureai.dev/` (a
CNAME to `dure-push.fly.dev`). It runs as exactly one machine with one volume.

On the computer, whatever hosts the phone hub signs and sends. A backend that
lists `alerts.v1` in `phone_hub.status` raises alerts itself for its own agents,
in terminal sessions and on chat, so those go out with the app closed, and it
passes on the app's own alerts. Either way an event id goes out once. An app whose
backend does not host the hub hosts it itself and sends only while it is open.
Every build sends to the official service, compiled in as a base URL
(`OFFICIAL` in `crates/dure-app/phone-hub/src/push/address.rs`), and joins
`v1/…` or `v2/…` onto it. A self-hosted service is named in
`$DURE_HOME/hub-push-service.json`, which the app and its backend share, so it
holds through the hub's move to the backend and through Start over:
`{"hub_push_service_version": 1, "endpoint": "https://…/"}`. It is read again
at each use, and only as a plain file this account owns that no other account
may write, at most 4 KiB, and never a link itself
(`dure_private_files::read_owned_file`). A file that is there but cannot be
used (unsafe, not HTTPS, a query, an unknown field or version) turns alerts
off and never falls back to the official service. A backend's
`phone_hub.status` names the service in use as `pushService`
(`{"kind": "official"}`, `{"kind": "custom", "origin": …}` or
`{"kind": "unusable", "file": …}`), and while it is unusable the backend sends
nothing and does not watch its agents for alerts. QA points a disposable home
at a test service with that file, or, in a debug build, records every request
to a file with `DURE_QA_PUSH_RECORD`.

Every hub's catalog advertises `push_registration: 2` (#660 S3). A phone on
0.1.9 or later then sends `UpdatePushSubscriptionV2` with a grant on every
foreground sync, and the hub registers it over `/v2/register`. The device
list keeps how each phone registers (`push_api` in `hub-devices.json`,
`push/record.rs`):

- A phone that spoke V2 is sent alerts over `/v2/send` only, with its grant,
  while the service holds that exact grant registered and the grant has not
  ended. It is never sent anything over v1, which has no epoch to take a
  forgotten computer back. Its `registered` (v1) stays false, so a backend
  from before V2 sends it nothing; an app-hosted hub from before V2 still
  sends v1 to every phone that takes alerts, which only an allowlisted
  computer gets through. A grant the phone renews at a sync, of the same key
  and no older epoch, keeps the registration while the service is asked.
- **The computer never registers a V2 phone on its own.** The re-ask below and
  the send-`403` re-ask skip it, whatever its last answer was. After a `403`
  or a lost binding its alerts pause until the phone opens Dure again, and its
  own sync then answers the service's challenge in the foreground, with no
  banner.
- A `404` on `/v2/register` falls back to `/v1/register` only for a custom
  service, whose operator lists the computer there (`V1Fallback`, which keeps
  that service's origin: the computer asks and sends nothing over v1 for
  that phone at any other service; only the phone's own sync registers it
  there). From the official service it is `service_outdated`. A `/v2/send` never falls back:
  its `404` ends the registration until the phone's next sync.
- Settings → Phone shows each phone's state from the device list
  (`DeviceToken::alert_state`, `phone_hub.devices`' `alerts`): on, and in a
  V2 grant's last three days the date to open Dure on the phone by; paused
  until Dure opens on the phone (also a phone the service has not answered
  about yet); a phone from before V2 the service refused, to update; or
  off.
  No token or grant reaches the app.
- Grants move with the hub. A takeover moves `hub-devices.json`, written
  owner-only and atomically, with each phone's grant and `push_api`. Start
  over sets the whole `phone-hub/` folder aside, so grants issued to the old
  fingerprint, which also name it, are never used again.

A phone that never spoke V2 (up to 0.1.8) registers over v1, as before. A
backend sends to it only once the service took its registration with a `200`.
Until then it keeps the phone's choice and asks again: about 15 s after no
answer or a 5xx, growing to 5 min, and an hour after a refusal such as a
`403`. With no phone taken it does not watch its agents either. A `403` to an
alert has it ask at once, once for a burst, whether the service still takes
the phone. So a computer added to the allowlist starts to alert within about
an hour, or when the phone next opens Dure.

## Who may send

Every request is signed by the computer's Hub certificate (P-256).

- **v2** (`/v2/register`, `/v2/send`): the request carries a grant that the
  phone signed with its per-install alert key, naming exactly this computer's
  fingerprint, the token, the environment and the preference. Before a key may
  send to a token, the service sends that token one challenge alert, and the
  phone signs its nonce back in its next grant. That proof creates a
  **binding** (token → key), the only thing the service writes to disk.
- **v1** (`/v1/register`, `/v1/send`): computers listed in
  `DURE_PUSH_HUB_FINGERPRINTS`, kept for the transition. Unsetting it ends v1.

Until a request is proven to come from the bound key, every refusal is a bare
`403 {"status":"refused"}`.

| Answer | Meaning |
| --- | --- |
| `200 registered` | The grant's key is bound to the token; the binding was renewed or created. |
| `202 challenge_sent` + `key` | The key is not bound: a challenge alert went to the token (at most once a minute). The answer is the same whether the token is unbound or bound to another key. |
| `202 accepted`, `200 duplicate`, `200 filtered` | The alert was handed to APNs, was already delivered within the hour, or the preference excludes its kind. |
| `403 grant_expired`, `403 grant_superseded` | The bound key's grant has ended (or is dated more than 5 minutes ahead), or the phone has since raised its epoch. |
| `410 unregistered` | APNs will never deliver to the token; on v2 the binding is dropped. |
| `422 unsupported_kind` | A bound key's computer sent an alert kind this service does not send. |
| `429 rate_limited` (with `Retry-After`), `429 busy` | A limit below, or 16 deliveries in flight. |
| `502 unavailable`, `503 unavailable`, `503 capacity` | APNs failed, the binding could not be written, or the store is full. |

`GET /health` answers `{"status":"ready","api":[1,2],"kinds":["approval","done","input","message","failure"],"features":["message.notice_without_agent","approval.chatApproval"],"messagesPerPhonePerDay":100}`,
with `api` `[2]` once the allowlist is unset. Fly's check reads only the status
code.

## Alerts

An alert is fixed text in the phone's language plus identifiers in its `dure`
object: the agent a tap opens (`session`), the `kind`, and the computer that
raised it (`hub`). Some kinds carry one more identifier, each only with an
agent, but for a `message`'s `notice`:

| Kind | Text (en) | Also carries | Category that identifier adds |
| --- | --- | --- | --- |
| `approval` | An agent is waiting for your approval. | `approval` (`attentionId`, `terminalEpoch`) | `dure.request` |
| `approval` | An agent is waiting for your approval. | `chatApproval` (`interactionSessionId`, `requestId`) | `dure.chat.request` |
| `done` | An agent finished its turn. | `reply` (`terminalEpoch`) | `dure.reply` |
| `failure` | An agent's turn failed. | none | none |
| `input` | An agent is waiting for your answer. | none | none |
| `message` | An agent sent you a message. | `notice` | none |

A `message` can be a `dure notify` or the finished answer to the person's
own message. The phone asks the computer for the text by its opaque
`notice` id. Only the phone can add `dure.reply` to a `message`, when it shows
a kept message. A directly reachable agent's finished answer also gets
Reply when previews are enabled.
For a finished answer the computer returns the terminal epoch or Chat
interaction session with the text. Neither goes through the push service.
A `notice` on another kind is
refused. A `message` without an agent is a command's `dure notify` and reads
"A command sent you a message.". With a `notice`, its `dure` object names the
`kind`, the `hub` and the `notice` and no `session`. A phone that reads such a
notice asks that computer what was said and where it came from, and the
service is told neither; a phone from before that keeps the sentence as
delivered. Without one there is nothing for a phone to look up, and no `dure`
object.
A phone set to approvals only gets
`200 filtered` for every kind but `approval`.

An approval carries at most one of the two identifiers. The service sees
only opaque IDs. It sends `dure.request` for terminal agents and
`dure.chat.request` for Chat permissions. Both offer Deny only. Older phones
that know only the terminal categories show a Chat alert without buttons.
A tap still opens the agent. Questions and Reconnect have no buttons.

The phone's notification extension reads the request from the computer.
Only when the alert shows the entire request and the permission is for one
use can the extension add Allow once, using `dure.request.whole` or
`dure.chat.request.whole`. The service never sends either whole category or
the retired `dure.approval`. A Chat permission needing a file list keeps
Deny, as does an alert with **Agent details in notifications** off or one
whose request the extension could not read. If it reads the page and the
permission is gone, it removes both actions, as it does while the
phone shows no previews, since nobody can read the request then. The app checks the pending
request again at the press and checks the text again for Allow once.

## Limits

Keyed by the client address (`Fly-Client-IP`; an IPv6 address by its /64), before anything is verified:
30 failures a minute, 30 registers a minute and 10 challenge starts an hour.
All challenges together: 1,200 an hour. After verification: 10 registers a
minute per computer; per token 3 challenges an hour and 10 a day, and 300
alerts a day of which the last 50 are kept for approvals; per binding and
computer a burst of 10 alerts refilling one a minute, plus 5 kept for
approvals. Other alerts never spend what is kept for approvals, so a burst of
them cannot hold an approval back, and a refill restores that reserve first.
A `message` spends none of those, only buckets of its own: per token 100 a day
from all the phone's computers, one more every 864 s, and per binding and
computer a burst of 10 refilling one a minute. So messages never hold back an
approval, a question or a finished turn, and those still go once the messages
are spent. A computer's own backend admits a computer's notices at 6 at once,
then one a minute, so it does not reach that burst, except for an agent's
answer to the person's own message, which it alerts whatever its pace and day
stand at: that burst and the phone's day still bound those. A notice the service
refuses for a while (`429` with `Retry-After`) is tried again by the computer
for 5 minutes; one past the phone's 100 a day waits longer than that and is
dropped.
The numbers live in [`limits.mjs`](../../mobile/push-service/limits.mjs).

## Configuration

[`fly.toml`](../../mobile/push-service/fly.toml) sets `PORT`,
`DURE_APNS_KEY_FILE`, `DURE_PUSH_STATE_DIR=/data`, `DURE_PUSH_AUDIENCE` (every
base URL a desktop may name in a signed v2 request) and
`DURE_PUSH_CLIENT_IP_HEADER=fly-client-ip`.

Secrets, by name: `DURE_APNS_KEY_BASE64` (the APNs provider key, which Fly
writes to `DURE_APNS_KEY_FILE`), `DURE_APNS_KEY_ID`, `DURE_APNS_TEAM_ID` and,
during the transition, `DURE_PUSH_HUB_FINGERPRINTS` (comma-separated,
`SHA256:` fingerprints with or without the trailing `=`). No other secret
exists: grants and proofs use phone keys.

The image starts as root only to hand `/data` and the key file to `node`, then
runs the service with `setpriv` as `node` with no supplementary groups.
`main.mjs` refuses to run as root, and refuses to start without a writable
`DURE_PUSH_STATE_DIR` or without `DURE_PUSH_AUDIENCE`. Its errors name fields,
never values.

## State and the one-machine rule

`/data` (volume `dure_push_state`) holds `bindings.log`, an append-only journal
fsynced per change, and `bindings.json`, a snapshot rewritten through a staged
file at startup and whenever the journal outgrows the live records. A record
is a one-way hash of the environment and token, the phone's public key, the
epoch, the bind time and when the latest grant ends; it is pruned 30 days
after that. The store holds at most 100,000 records and logs
`Push bindings reached 80% of capacity` on the way there.

A torn final journal line is ignored. Any other unreadable file is moved aside
as `*.corrupt-<ms>`, the service starts empty and logs
`Push binding store was unreadable; moved it aside and started empty`. Losing
the store pauses alerts until each phone next opens Dure and proves receipt
again; it opens no takeover window, because every binding needs a new proof.

Pending challenges, limits and delivery dedupe live in the machine's memory.
A second machine would split them and the bindings. `fly deploy` can add one,
so after every deploy run `fly scale count 1 -a dure-push --yes` and check
`fly status -a dure-push`.

## Deploy

Deploy from the repository root, because the Dockerfile copies paths relative
to it.

First deploy of v2 only:

1. `fly status -a dure-push`, `fly secrets list -a dure-push` and
   `fly machine list -a dure-push`.
2. The hostname: a DNS CNAME `push.dureai.dev` → `dure-push.fly.dev`, then
   `fly certs add push.dureai.dev -a dure-push`, and wait until
   `fly certs show push.dureai.dev -a dure-push` reports it issued.
3. Create exactly one volume: `fly volumes create dure_push_state -a dure-push -r nrt -s 1 --yes`,
   and check `fly volumes list -a dure-push`.

Every deploy:

1. `fly deploy -c mobile/push-service/fly.toml .`. If flyctl will not attach
   the volume to a machine created before the mount existed, run
   `fly machine destroy <id> -a dure-push --force` and deploy again; the
   service before v2 holds no state.
2. `fly scale count 1 -a dure-push --yes`, then `fly status -a dure-push`:
   one machine, with the volume attached.

### A new alert kind goes out before the desktop that sends it

A desktop and this service update on their own schedules. Until the deployed
service lists a kind in `/health` `kinds`, a v2 alert of that kind answers
`422 unsupported_kind` and a v1 alert a bare `403`. So the service change that
adds a kind is deployed first, and the desktop change that sends it merges only
once `/health` lists the kind. For `message`, the service (#721 N2) is deployed
before the desktop's phone delivery of `dure notify` (#721 N3) merges.

For a new shape of an existing kind, check `/health` under `features`.
Deploy the service with `approval.chatApproval` first so the Chat buttons
appear. No alert depends on that rollout. An older service ignores the
extra field and sends the usual approval alert without buttons. An older
local backend rejects the field before sending, so the desktop sends the
same event once more without it.

`message.notice_without_agent` says a
`message` may carry a `notice` without an agent (#1297). A service from
before it answers such an alert a bare `403`, so the desktop change that sends
one merges only once the official service lists the feature.

A computer sends a message refused that way once more without its `notice`,
so its phones still alert, with the service's own sentence in place of the
words, and writes `phone_notice_sent_plain` to its backend log. A service
from before the feature counts each refused first send as a failure of that
computer's address (30 a minute, under Limits). A computer with many phones
that sends several such messages at once can use those up, and its other
alerts then wait some seconds for the `429` to pass. Someone who runs their
own service updates it to get the words and to end those refusals.

## Smoke checks

- `curl -fsS https://push.dureai.dev/health` returns the `/health` answer
  above.
- `fly logs -a dure-push` shows `Dure push service listening on port 8080`
  and no `Push service configuration failed`.
- The service runs as `node` (uid 1000, no supplementary groups; the slim
  image has no `ps`):
  `fly ssh console -a dure-push -C "sh -c 'grep -H -E \"^(Uid|Groups)\" /proc/[0-9]*/status'"`.
  `fly ssh console -a dure-push -C "ls -ln /data /app/apns-key.p8"` shows
  `/data` and its files owned by 1000 with modes `0700`/`0600`, and the key
  file `0400`.
- An allowlisted maintainer computer still delivers over `/v1`.

## Rollback

`fly releases -a dure-push --image` lists the earlier images. Redeploy one
with `fly deploy -c mobile/push-service/fly.toml . --image <image-ref>`, then
check `fly status` and `/health`. The volume stays attached; an image from
before v2 ignores it, and needs `DURE_PUSH_HUB_FINGERPRINTS` set. Once a
computer sends a `message` whose `notice` has no agent (#1297), an image from
before that change answers that message `403`.

## Ending v1

Once a phone build that sends grants has been on the App Store for about two
weeks and a desktop release that sends v2 is out, a maintainer decides to run
`fly secrets unset DURE_PUSH_HUB_FINGERPRINTS -a dure-push`. Fly restarts the
machine, `/v1/*` answers 403 and `/health` lists `api` `[2]`. A follow-up
change then removes the v1 code from the service and the desktop.

## Ongoing

After every deploy, confirm one machine with `fly status -a dure-push`. Check
volume snapshots with `fly volumes snapshots list <volume-id>`; they shorten an
outage after a volume loss but are not needed for safety.
