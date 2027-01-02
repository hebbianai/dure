import { createHash, createPrivateKey, sign } from "node:crypto";
import { connect } from "node:http2";
import { en } from "../src/locales/en.ts";
import { ko } from "../src/locales/ko.ts";

const TOPIC = "dev.hebbian.ide.mobile";
/**
 * `PUSH_APPROVAL_CATEGORY` and `PUSH_REPLY_CATEGORY` in dure-hub-protocol: the
 * phone registers their actions. An approval's has Deny only, since the alert
 * may not show the request. Not `dure.approval`, under which older phones
 * registered other actions.
 */
const APPROVAL_CATEGORY = "dure.request";
// Older phones cannot answer a Chat permission, even with Deny.
const CHAT_APPROVAL_CATEGORY = "dure.chat.request";
const REPLY_CATEGORY = "dure.reply";
const BODY = {
  approval: "notifications.push.approvalBody",
  done: "notifications.push.doneBody",
  input: "notifications.push.inputBody",
  message: "notifications.push.messageBody",
  failure: "notifications.push.failureBody",
};
export const ALERT_KINDS = Object.freeze(Object.keys(BODY));
/** Silent background wake asking the phone to check which alerts still stand (#5689). */
export const RECONCILE_KIND = "reconcile";
/** A message that names no agent came from a command (`dure notify` outside one). */
const COMMAND_MESSAGE_BODY = "notifications.push.commandMessageBody";
/** 400 reasons that mean the token can never be delivered in that environment. */
const TOKEN_REFUSALS = ["BadDeviceToken", "DeviceTokenNotForTopic"];
const ENDPOINTS = {
  sandbox: "https://api.sandbox.push.apple.com",
  production: "https://api.push.apple.com",
};

export function createApnsSender({ key, keyId, teamId, openConnection = connect, now = Date.now }) {
  const privateKey = createPrivateKey(key);
  if (privateKey.asymmetricKeyType !== "ec" || privateKey.asymmetricKeyDetails?.namedCurve !== "prime256v1") {
    throw new Error("APNs requires a P-256 signing key");
  }
  if (!/^[A-Z0-9]{10}$/.test(keyId) || !/^[A-Z0-9]{10}$/.test(teamId)) {
    throw new Error("Invalid APNs key or team identifier");
  }
  const connections = new Map();
  let jwt;
  let issuedAt = 0;
  const token = () => {
    const seconds = Math.floor(now() / 1000);
    if (!jwt || seconds - issuedAt >= 2400 || seconds < issuedAt) {
      const encode = (value) => Buffer.from(JSON.stringify(value)).toString("base64url");
      const content = `${encode({ alg: "ES256", kid: keyId })}.${encode({ iss: teamId, iat: seconds })}`;
      const signature = sign("sha256", Buffer.from(content), { key: privateKey, dsaEncoding: "ieee-p1363" });
      jwt = `${content}.${signature.toString("base64url")}`;
      issuedAt = seconds;
    }
    return jwt;
  };
  const connection = (environment) => {
    let session = connections.get(environment);
    if (!session || session.closed || session.destroyed) {
      session = openConnection(ENDPOINTS[environment]);
      // Request streams report the actual failure; never log headers/tokens.
      session.on("error", () => {});
      session.on("goaway", () => {
        if (connections.get(environment) === session) connections.delete(environment);
        session.close();
      });
      connections.set(environment, session);
    }
    return session;
  };

  // One notification to one device. `accepted`, `unregistered` (APNs will never
  // deliver to this token: 410 Unregistered, or 400 BadDeviceToken or
  // DeviceTokenNotForTopic) or `unavailable`.
  const deliver = ({ environment, token: device, pushType = "alert", priority = "10", expiresIn, collapseId, body }) => new Promise((resolve) => {
    let request;
    let settled = false;
    const finish = (result) => {
      if (settled) return;
      settled = true;
      clearTimeout(deadline);
      resolve(result);
    };
    // A total deadline also bounds a provider that keeps a stream active
    // without finishing its response. An inactivity timeout cannot do that.
    const deadline = setTimeout(() => {
      finish({ status: "unavailable" });
      request?.close();
    }, 7000);
    try {
      request = connection(environment).request({
        ":method": "POST",
        ":path": `/3/device/${device}`,
        authorization: `bearer ${token()}`,
        "apns-topic": TOPIC,
        "apns-push-type": pushType,
        "apns-priority": priority,
        "apns-expiration": String(Math.floor(now() / 1000) + expiresIn),
        "apns-collapse-id": collapseId,
        "content-type": "application/json",
      });
    } catch {
      finish({ status: "unavailable" });
      return;
    }
    let status;
    let bytes = 0;
    let response = "";
    request.setEncoding("utf8");
    request.on("response", (headers) => { status = headers[":status"]; });
    request.on("data", (chunk) => {
      bytes += Buffer.byteLength(chunk);
      if (bytes > 4096) {
        finish({ status: "unavailable" });
        request.close();
      } else response += chunk;
    });
    request.on("error", () => finish({ status: "unavailable" }));
    request.on("end", () => {
      if (status === 200) finish({ status: "accepted" });
      else {
        let reason;
        try { reason = JSON.parse(response).reason; } catch { /* Provider failure stays explicit. */ }
        const gone = (status === 410 && reason === "Unregistered") || (status === 400 && TOKEN_REFUSALS.includes(reason));
        finish({ status: gone ? "unregistered" : "unavailable" });
      }
    });
    request.on("close", () => finish({ status: "unavailable" }));
    request.end(body);
  });

  return {
    send(message, sender) {
      const { subscription, event } = message;
      const catalog = subscription.language === "ko" ? ko : en;
      // Beside the generic text, only identifiers (`PushAlertContext` in
      // dure-hub-protocol): the agent a tap opens, what happened, the
      // computer that raised it — as the phone's paired entry names it,
      // unpadded — and, for an approval or a finished turn the phone can
      // answer, that approval or process; for a message, the id the computer
      // keeps its text under. Never what was asked or said: the phone's
      // notification service reads that from the computer itself
      // (`mutable-content`) and keeps this text when it cannot. A message
      // has no category, so it offers no actions. Its notice needs no agent:
      // a command's message names none, and the id alone tells a phone that
      // reads it what to ask the computer. A phone that does not keeps this
      // text. Any other alert without an agent leaves the phone nothing to
      // read, and goes as the text only.
      const approval = event.approval && event.sessionId ? event.approval : undefined;
      const chatApproval = event.sessionId && event.kind === "approval" ? event.chatApproval : undefined;
      const reply = event.reply && event.sessionId ? event.reply : undefined;
      const notice = event.kind === "message" ? event.notice : undefined;
      const category = approval ? APPROVAL_CATEGORY : chatApproval ? CHAT_APPROVAL_CATEGORY : reply ? REPLY_CATEGORY : undefined;
      const readable = Boolean(event.sessionId || notice);
      const body = JSON.stringify({
        aps: {
          alert: {
            title: "Dure",
            body: catalog[event.kind === "message" && !event.sessionId ? COMMAND_MESSAGE_BODY : BODY[event.kind]],
          },
          sound: "default",
          ...(category ? { category } : {}),
          ...(readable ? { "mutable-content": 1 } : {}),
        },
        ...(readable ? { dure: {
          ...(event.sessionId ? { session: event.sessionId } : {}),
          kind: event.kind,
          hub: sender.replace(/=+$/, ""),
          ...(approval ? { approval } : {}),
          ...(chatApproval ? { chatApproval } : {}),
          ...(reply ? { reply } : {}),
          ...(notice ? { notice } : {}),
        } } : {}),
      });
      return deliver({
        environment: subscription.environment,
        token: subscription.token,
        expiresIn: 300,
        collapseId: createHash("sha256").update(`${sender}\0${event.eventId}`).digest("hex"),
        body,
      });
    },
    /**
     * The proof-of-receipt alert (`PushChallenge` in dure-hub-protocol): the
     * nonce the phone signs back and the id of the key that must sign it,
     * under fixed setup text. The phone hides it while Dure is in front; a
     * phone in the background shows the text once. No sound and no actions.
     */
    challenge(subscription, { nonce, key }, collapseId) {
      const catalog = subscription.language === "ko" ? ko : en;
      return deliver({
        environment: subscription.environment,
        token: subscription.token,
        expiresIn: 600,
        collapseId,
        body: JSON.stringify({
          aps: { alert: { title: "Dure", body: catalog["notifications.push.setupBody"] } },
          dure: { challenge: nonce, key },
        }),
      });
    },
    /**
     * Silent background wake asking the phone to check which alerts from
     * `sender` still stand (#5689). Separate from `send()` so it can never
     * carry alert text, sound, category or mutable-content.
     */
    reconcile(subscription, sender) {
      const hub = sender.replace(/=+$/, "");
      return deliver({
        environment: subscription.environment,
        token: subscription.token,
        pushType: "background",
        priority: "5",
        expiresIn: 3600,
        collapseId: createHash("sha256").update(`${hub}\0reconcile`).digest("hex"),
        body: JSON.stringify({
          aps: { "content-available": 1 },
          dure: { hub, kind: RECONCILE_KIND },
        }),
      });
    },
    close() {
      for (const session of connections.values()) session.destroy();
      connections.clear();
    },
  };
}
