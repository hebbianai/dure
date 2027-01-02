// Executed by the Rust contract tests with a disposable Hub's signed requests:
// `[registration, notification]` for v1, or `{ v2: { register, send,
// elsewhere, wrongAudience } }` for v2 (#660 S3).
import assert from "node:assert/strict";
import { createHash, generateKeyPairSync, X509Certificate } from "node:crypto";
import { once } from "node:events";
import { connect, createServer as createHttp2Server } from "node:http2";
import { createApnsSender } from "./apns.mjs";
import { bindingId, createBindings } from "./bindings.mjs";
import { createPushServer } from "./service.mjs";
import { ko } from "../src/locales/ko.ts";

/** The base URL the Rust test names as the service a v2 request is for. */
const AUDIENCE = "https://push.invalid/";

const chunks = [];
for await (const chunk of process.stdin) chunks.push(chunk);
const input = JSON.parse(Buffer.concat(chunks).toString("utf8"));
const v2 = Array.isArray(input) ? undefined : input.v2;
const [registration, notification] = v2 ? [v2.register, v2.send] : input;
const messageOf = (request) => JSON.parse(Buffer.from(request.message, "base64").toString("utf8"));
const certificate = new X509Certificate(Buffer.from(registration.certificate, "base64"));
const fingerprint = `SHA256:${createHash("sha256").update(certificate.raw).digest("base64")}`;
const { event } = messageOf(notification);
const { privateKey } = generateKeyPairSync("ec", { namedCurve: "prime256v1" });
const apns = createHttp2Server();
const sessions = [];
let deliveries = 0;
let wakes = 0;
const unpadded = fingerprint.replace(/=+$/, "");
apns.on("session", (session) => sessions.push(session));
apns.on("stream", (stream, headers) => {
  let body = "";
  stream.setEncoding("utf8");
  stream.on("data", (chunk) => { body += chunk; });
  stream.on("end", () => {
    const payload = JSON.parse(body);
    if (headers["apns-push-type"] === "background") {
      assert.equal(headers["apns-priority"], "5");
      assert.equal(headers["apns-collapse-id"], createHash("sha256").update(`${unpadded}\0reconcile`).digest("hex"));
      assert.deepEqual(payload, {
        aps: { "content-available": 1 },
        dure: { hub: unpadded, kind: "reconcile" },
      });
      wakes++;
      stream.respond({ ":status": 200 });
      stream.end();
      return;
    }
    assert.equal(headers["apns-push-type"], "alert");
    assert.equal(payload.aps.alert.body, ko["notifications.push.approvalBody"]);
    // The Rust Hub's identifiers reach the phone, and nothing else beside `aps`:
    // the agent, what happened, its approval and this computer as the phone's
    // paired entry names it. The phone reads who and what from that computer.
    assert.deepEqual(Object.keys(payload).sort(), ["aps", "dure"]);
    assert.equal(payload.aps.category, "dure.request");
    assert.equal(payload.aps["mutable-content"], 1);
    assert.deepEqual(payload.dure, { session: event.sessionId, kind: "approval", hub: unpadded, approval: event.approval });
    assert.equal(payload.dure.hub.length, "SHA256:".length + 43);
    deliveries++;
    stream.respond({ ":status": 200 });
    stream.end();
  });
});
apns.listen(0, "127.0.0.1");
await once(apns, "listening");
const sender = createApnsSender({ key: privateKey.export({ type: "pkcs8", format: "pem" }), keyId: "TESTKEY123", teamId: "TESTTEAM12", openConnection: () => connect(`http://127.0.0.1:${apns.address().port}`) });

// v2 needs no allowlist: the phone's key, bound to its token as a challenge
// it answered would bind it, is what lets this computer reach it.
const bindings = createBindings();
if (v2) {
  const { subscription, grant } = messageOf(registration);
  const claims = JSON.parse(Buffer.from(grant.claims, "base64url").toString("utf8"));
  assert.equal(await bindings.put(bindingId(subscription.environment, subscription.token), { key: grant.key, epoch: claims.epoch, until: claims.expiresAt, boundAt: claims.issuedAt }), "saved");
}
// A v1 Hub on the transition allowlist, padded as operators wrote it.
const gateway = createPushServer({ sender, bindings, allowedHubs: v2 ? [] : new Set([fingerprint]), audiences: [AUDIENCE] });
gateway.listen(0, "127.0.0.1");
await once(gateway, "listening");
const post = (version, route, body) => fetch(`http://127.0.0.1:${gateway.address().port}/${version}/${route}`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) });
try {
  if (v2) {
    assert.equal(messageOf(registration).audience, AUDIENCE);
    assert.equal((await post("v2", "register", registration)).status, 200);
    assert.equal(deliveries, 0);
    // A grant naming another computer, and a request signed for another service.
    assert.equal((await post("v2", "register", v2.elsewhere)).status, 403);
    assert.equal((await post("v2", "register", v2.wrongAudience)).status, 403);
    assert.equal((await post("v2", "send", notification)).status, 202);
    assert.equal(deliveries, 1);
    if (v2.reconcile) {
      assert.equal((await post("v2", "send", v2.reconcile)).status, 202);
      assert.equal((await post("v2", "send", v2.reconcile)).status, 200);
      assert.equal(wakes, 1);
    }
    process.stdout.write("Rust Hub v2 grant -> gateway -> HTTP/2 APNs alert: passed\n");
  } else {
    assert.equal((await post("v1", "register", registration)).status, 200);
    assert.equal(deliveries, 0);
    assert.equal((await post("v1", "send", registration)).status, 403);
    assert.equal((await post("v1", "send", notification)).status, 202);
    assert.equal((await post("v1", "send", notification)).status, 200);
    assert.equal(deliveries, 1);
    process.stdout.write("Rust Hub signature -> gateway -> HTTP/2 APNs alert: passed\n");
  }
} finally {
  gateway.closeAllConnections();
  await new Promise((resolve) => gateway.close(resolve));
  sender.close();
  for (const session of sessions) session.destroy();
  await new Promise((resolve) => apns.close(resolve));
}
