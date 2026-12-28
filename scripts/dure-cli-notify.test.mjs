import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, unlinkSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import { BackendTransportError } from "../cli/lib/backend-transport-error.mjs";
import { profileForDescriptor } from "../cli/lib/local-backend-profile.mjs";
import { isUnseenCharacter, runNotifyCommand } from "../cli/lib/notify-command.mjs";

const cli = fileURLToPath(new URL("../cli/dure.mjs", import.meta.url));
const cleanups = [];
afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) await cleanup();
});

const DELIVERED = {
  ok: true,
  status: "delivered",
  agent: { id: "agent-a", name: "Codex", project: "Workspace" },
  desktop: { status: "shown" },
  phone: { status: "not_sent", reason: "unsupported" },
};

/** A loopback app that answers /agent/notify with `answer`'s receipt. */
async function fixture({ capabilities = ["agent.notify_v1"], answer = () => [200, DELIVERED] } = {}) {
  const root = mkdtempSync(join(tmpdir(), "dure-notify-cli-"));
  cleanups.push(() => rmSync(root, { recursive: true, force: true }));
  const requests = [];
  const server = createServer(async (request, response) => {
    let body = "";
    for await (const chunk of request) body += chunk;
    requests.push({ path: request.url, authorization: request.headers.authorization, body: JSON.parse(body) });
    const [status, payload] = answer(requests.at(-1).body);
    response.statusCode = status;
    response.setHeader("Content-Type", "application/json");
    response.end(JSON.stringify(payload));
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  cleanups.push(() => new Promise((resolve) => server.close(resolve)));
  mkdirSync(join(root, ".dure"));
  writeFileSync(join(root, ".dure/server.json"), JSON.stringify({
    port: server.address().port, token: "fixture-control-token", capabilities,
  }));
  const baseEnvironment = { ...process.env, HOME: root, DURE_HOME: join(root, ".dure"),
    DURE_APP_CHANNEL: "stable", HEBBIAN_APP_CHANNEL: "stable",
    HMUX_DISCOVERY_ROOT: join(root, "hmux-discovery") };
  // The test itself may run inside a Dure pane; each run names its own Session.
  delete baseEnvironment.HMUX_SESSION_ID;
  const run = (args, environment = {}) => new Promise((resolve, reject) => {
    const child = spawn(process.execPath, [cli, "notify", ...args], {
      env: { ...baseEnvironment, ...environment }, stdio: ["ignore", "pipe", "pipe"],
    });
    let stdout = "", stderr = "";
    child.stdout.on("data", (chunk) => { stdout += chunk; });
    child.stderr.on("data", (chunk) => { stderr += chunk; });
    child.on("error", reject);
    child.on("close", (code) => resolve({ code, stdout, stderr }));
  });
  return { root, requests, run };
}

describe("dure notify", () => {
  it("joins the words, names this pane's Session and prints what each surface did", async () => {
    const { run, requests } = await fixture();
    const result = await run(["  Build", "is", "green  "], { HMUX_SESSION_ID: "managed_0123abcd" });
    expect(result).toMatchObject({ code: 0, stderr: "" });
    expect(result.stdout).toBe("Delivered from Codex · Workspace: desktop shown, phone not alerted "
      + "(only this host's Dure backend alerts phones, and it did not take the message).\n");
    expect(requests).toEqual([{ path: "/agent/notify", authorization: "Bearer fixture-control-token",
      body: { message: "Build is green", sessionId: "managed_0123abcd" } }]);
  });

  it("sends no Session outside a pane and keeps line breaks and 280 code points", async () => {
    const { run, requests } = await fixture();
    const wide = "😀".repeat(280);
    expect((await run([wide])).code).toBe(0);
    expect((await run(["line one\nline two"])).code).toBe(0);
    expect((await run(["--", "-1 failing test"])).code).toBe(0);
    expect(requests.map((request) => request.body)).toEqual([
      { message: wide }, { message: "line one\nline two" }, { message: "-1 failing test" },
    ]);
  });

  it("prints the receipt with --json and exits 1 when nothing was shown", async () => {
    const disabled = { ...DELIVERED, status: "not_delivered", desktop: { status: "disabled" } };
    const limited = { ...DELIVERED, status: "rate_limited", retryAfterMs: 19_500,
      desktop: { status: "not_sent", reason: "rate_limited" }, phone: { status: "not_sent", reason: "rate_limited" } };
    const answers = [disabled, limited];
    const { run } = await fixture({ answer: () => [200, answers.shift()] });
    const off = await run(["--json", "Hi"]);
    expect(off.code).toBe(1);
    expect(JSON.parse(off.stdout)).toEqual(disabled);
    const rateLimited = await run(["Hi"]);
    expect(rateLimited.code).toBe(1);
    expect(rateLimited.stdout).toBe("Rate limited; nothing was shown. Try again in 20 s.\n");
  });

  it.each([
    [[], "notify_usage"],
    [["   "], "notify_message_invalid"],
    [["x".repeat(281)], "notify_message_invalid"],
    [["a\tb"], "notify_message_invalid"],
    [["a\u001b[31mb"], "notify_message_invalid"],
    [["rm -rf‮gpj.exe"], "notify_message_invalid"],
    [["zero​width"], "notify_message_invalid"],
    [["--unknown", "Hi"], null],
  ])("refuses %j as a usage error without contacting the app", async (args, code) => {
    const { run, requests } = await fixture();
    const result = await run([...(code ? ["--json"] : []), ...args]);
    expect(result.code).toBe(2);
    if (code) expect(JSON.parse(result.stderr).error.code).toBe(code);
    expect(requests).toEqual([]);
  });

  /** The table the app's own rules pass too (`crates/dure-hub-protocol/src/notice.rs`). */
  const noticeTable = () => JSON.parse(readFileSync(
    new URL("../crates/dure-hub-protocol/testdata/notice-text-v1.json", import.meta.url), "utf8"));

  it("judges each text of the shared table as the app does", async () => {
    const { cases } = noticeTable();
    expect(cases.length).toBeGreaterThan(0);
    const { run, requests } = await fixture();
    for (const [text, reason] of cases) {
      const result = await run(["--json", "--", text]);
      if (reason === null) {
        expect(result.code, JSON.stringify(text)).toBe(0);
      } else {
        expect(result.code, JSON.stringify(text)).toBe(2);
        expect(JSON.parse(result.stderr).error.reason, JSON.stringify(text)).toBe(reason);
      }
    }
    expect(requests.map(({ body }) => body.message))
      .toEqual(cases.filter(([, reason]) => reason === null).map(([text]) => text));
  });

  it("refuses the characters nobody sees, as the app does, and no other", async () => {
    const { refused, kept } = noticeTable();
    const ranges = refused.map((range) => range.map((code) => Number.parseInt(code, 16)));
    const differing = [];
    for (let code = 0; code <= 0x10ffff; code += 1) {
      const listed = ranges.some(([first, last]) => code >= first && code <= last);
      if (isUnseenCharacter(String.fromCodePoint(code)) !== listed) differing.push(code.toString(16));
    }
    expect(differing).toEqual([]);

    const { run, requests } = await fixture();
    const result = await run(["--json", `a${String.fromCodePoint(ranges[0][0])}b`]);
    expect(result.code).toBe(2);
    expect(JSON.parse(result.stderr).error.reason).toBe("format_character");
    expect(requests).toEqual([]);
    for (const text of kept) expect((await run([text])).code).toBe(0);
    expect(requests.map(({ body }) => body.message)).toEqual(kept);
  });

  it("treats the app's own refusal of the text as a usage error", async () => {
    const { run } = await fixture({ answer: () => [409, { ok: false,
      error: { code: "notify_message_invalid", reason: "too_long", message: "The message is longer than 280 characters." } }] });
    const result = await run(["Hi"]);
    expect(result.code).toBe(2);
    expect(result.stderr).toContain("longer than 280");
  });

  it("asks for an update instead of sending to an app without the capability", async () => {
    const { run, requests } = await fixture({ capabilities: ["quick_commands_v1"] });
    const result = await run(["Hi"]);
    expect(result.code).toBe(1);
    expect(result.stderr).toContain("Please update the running Dure app");
    expect(requests).toEqual([]);
  });

  it("gives the command reminder once in the help", async () => {
    const { run } = await fixture();
    const words = (await run(["--help"])).stdout.replace(/\s+/g, " ");
    expect(words.split("Give a command the person should run in a fenced code block of its own: "
      + "the exact text to paste, without `$`. Say why first.")).toHaveLength(2);
    expect(words).toContain("copy button");
  });

  it("says where a message for another agent goes, and prints the forms and not the whole help after a mistake", async () => {
    const { run, requests } = await fixture();
    for (const args of [["--to", "worker", "the tests pass"], ["--to=worker", "the tests pass"]]) {
      const result = await run(args);
      expect(result.code, args.join(" ")).toBe(2);
      expect(result.stderr).toBe('dure notify reaches the person and takes no --to. For another agent: '
        + 'dure send AGENT "text". Nothing was sent.\n');
    }
    for (const args of [["--frm", "x", "hi"], []]) {
      const result = await run(args);
      expect(result.code, args.join(" ")).toBe(2);
      expect(result.stderr).toContain("dure notify --withdraw SEQ [--json]\n\ndure notify --help has the rest.\n");
      expect(result.stderr).not.toContain("Send the person one short message");
    }
    expect(requests).toEqual([]);
  });

  it("provides help without an app and reports a missing app clearly", async () => {
    const { root, run, requests } = await fixture();
    unlinkSync(join(root, ".dure/server.json"));
    const help = await run(["--help"]);
    expect(help.code).toBe(0);
    expect(help.stdout).toContain("dure notify [--file PATH]... [--option LABEL... [--many] | --field LABEL[=VALUE]...] [--permission]\n"
      + "            [--otherwise TEXT (--by TIME | --in DURATION)] [--decisions-read N] [--json] [--] <message...>");
    const result = await run(["--json", "Hi"]);
    expect(result.code).toBe(1);
    expect(JSON.parse(result.stderr).error).toMatchObject({ code: "client_unavailable" });
    expect(JSON.parse(result.stderr).error.message).toContain("No running Dure app");
    expect(requests).toEqual([]);
  });

  // A server's backend takes messages now (#1297): the help says how they
  // reach the person from there, and a host with neither an app nor such a
  // backend says what to do.
  it("says how a server's messages reach the person, and what to do on a host with neither", async () => {
    const { root, run } = await fixture();
    unlinkSync(join(root, ".dure/server.json"));
    const help = await run(["--help"]);
    expect(help.stdout).toContain("On a\nserver or SSH host it reaches the person");
    expect(help.stdout).toContain("paired phones get it too when\ntheir notifications are set to All");
    expect(help.stdout).not.toContain("issues/1297");
    // A command the person pastes goes in a code block (#3014).
    expect(help.stdout).toContain("Put ```sh on its own\nline, the command, then ```: the block gets a copy button.");
    const result = await run(["Disk almost full"]);
    expect(result.code).toBe(1);
    expect(result.stderr).toContain("no Dure backend that takes messages");
    expect(result.stderr).toContain("Update Dure on this host");
  });
});

/** `dure notify` with this host's backend, as `runNotifyCommand` is given it:
 * `answer` is the backend's, `app` the running app's descriptor and receipt. */
function withBackend({ answer, app, capabilities = ["phone_hub.v1"], loadBackend } = {}) {
  const backendRequests = [];
  const appRequests = [];
  const pauses = [];
  const output = { stdout: "", stderr: "" };
  const run = (args, environment = {}) => runNotifyCommand(args, {
    loadDescriptor: () => app?.descriptor ?? null,
    loadBackend: loadBackend ?? (async () => ({ profile: { id: "local", expected: { capabilities } }, transportOptions: {} })),
    environment,
    stdout: (text) => { output.stdout += text; },
    stderr: (text) => { output.stderr += text; },
    request: async (request) => {
      appRequests.push(request);
      return typeof app.receipt === "function" ? app.receipt() : app.receipt;
    },
    requestBackend: async (_profile, request) => {
      backendRequests.push(request);
      return answer(request);
    },
    pause: async (ms) => { pauses.push(ms); },
  });
  return { run, output, backendRequests, appRequests, pauses };
}

/** An answer that refuses the first `times` requests with `code`, then is
 *  `then`'s. */
const refusedFirst = (times, code, then) => {
  let refusals = times;
  return (request) => (refusals-- > 0 ? refusedBy(code)() : then(request));
};

const refusedBy = (code) => () => {
  throw new BackendTransportError("backend_transport_remote_error", { details: { code } });
};

/** A backend that takes uploads: each step's answer, unless `steps` says
 *  another, and `notify` for the message. */
const uploads = (steps) => {
  let begun = 0;
  return (request) => {
    if (request.operation !== "team.personal_upload") return (steps.notify ?? (() => { throw new Error("no notice"); }))(request);
    const step = request.body.do;
    if (steps[step]) {
      const answer = steps[step](request);
      return { result: { schemaVersion: 1, ...answer } };
    }
    if (step === "begin") return { result: { schemaVersion: 1, upload: `upload-${++begun}` } };
    if (step === "part") return { result: { schemaVersion: 1, received: request.body.offset } };
    if (step === "cancel") return { result: { schemaVersion: 1, cancelled: true } };
    const id = request.body.upload.replace("upload", "file");
    return { result: { schemaVersion: 1, reply: { reply: "uploaded", attachment: id } } };
  };
};

const APP = {
  descriptor: { port: 1, token: "t", capabilities: ["agent.notify_v1"] },
  receipt: { ...DELIVERED },
};

describe("dure notify through this host's backend", () => {
  it("says why this host's backend did not take the message when no app can show it either", async () => {
    for (const [answer, says] of [
      [refusedBy("backend_operation_unsupported"), "this host's Dure backend does not take messages"],
      [refusedBy("recovering"), "this host's Dure backend stayed busy (recovering)"],
      [() => { throw new BackendTransportError("backend_transport_unavailable"); },
        "this host's Dure backend did not answer (backend_transport_unavailable)"],
    ]) {
      const { run, output } = withBackend({ answer });
      expect(await run(["Build", "is", "green"])).toBe(1);
      expect(output.stderr).toContain("No running Dure app was found on this computer");
      expect(output.stderr).toContain(says);
    }
    const older = withBackend({ capabilities: [] });
    expect(await older.run(["Build", "is", "green"])).toBe(1);
    expect(older.output.stderr).toContain("this host has no Dure backend that takes messages");
  });

  it("asks the backend first, as the agent this process runs as", async () => {
    const queued = { schemaVersion: 1, status: "delivered", notice: "n.1", agent: { id: "agent-1", name: "Builder" },
      desktop: { status: "shown" }, phone: { status: "queued" } };
    const { run, output, backendRequests, appRequests } =
      withBackend({ answer: () => ({ result: queued }), app: APP });
    expect(await run(["Build", "is", "green"], { DURE_AGENT_ID: "agent-1" })).toBe(0);
    expect(backendRequests).toEqual([{
      operation: "phone_hub.notify",
      body: { schemaVersion: 1, text: "Build is green", sender: { agentId: "agent-1" } },
      requiredCapabilities: ["phone_hub.v1"],
    }]);
    expect(appRequests).toEqual([]);
    expect(output.stdout).toBe("Delivered from Builder: desktop shown, phone queued.\n");

    const session = withBackend({ answer: () => ({ result: queued }) });
    await session.run(["hi"], { HMUX_SESSION_ID: "session-1", HMUX_WORKSPACE_ID: "workspace-1" });
    expect(session.backendRequests[0].body.sender).toEqual({ session: { sessionId: "session-1", workspaceId: "workspace-1" } });
    const command = withBackend({ answer: () => ({ result: queued }) });
    await command.run(["hi"]);
    expect(command.backendRequests[0].body).toEqual({ schemaVersion: 1, text: "hi" });
  });

  it("takes the app's path when the backend does not take notices, stays busy or is out of reach", async () => {
    // A refusal at admission ran nothing, so the backend is asked again first.
    for (const [answer, asked] of [
      [refusedBy("backend_operation_unsupported"), 1],
      [refusedBy("recovering"), 4],
      [refusedBy("backend_busy"), 4],
      [() => { throw new BackendTransportError("backend_transport_unavailable"); }, 1],
    ]) {
      const { run, backendRequests, appRequests } = withBackend({ answer, app: APP });
      expect(await run(["hi"])).toBe(0);
      expect(backendRequests).toHaveLength(asked);
      expect(appRequests.map((request) => request.body)).toEqual([{ message: "hi" }]);
    }
    const older = withBackend({ answer: () => { throw new Error("not asked"); }, app: APP, capabilities: [] });
    expect(await older.run(["hi"])).toBe(0);
    expect(older.backendRequests).toEqual([]);
  });

  it.each([
    "backend_transport_timeout", "backend_transport_malformed_response",
    "backend_request_deadline_exceeded", "backend_request_worker_failed",
  ])("reports an uncertain outcome without sending again after %s", async (code) => {
    const answer = code.startsWith("backend_request_") ? refusedBy(code) : () => { throw new BackendTransportError(code); };
    const late = withBackend({ answer, app: APP });
    expect(await late.run(["--json", "hi"])).toBe(1);
    expect(JSON.parse(late.output.stderr).error).toEqual({ code, message: expect.stringContaining("may have been kept") });
    expect(late.backendRequests).toHaveLength(1);
    expect(late.appRequests).toEqual([]);
  });

  it("reports what the backend refused, and asks no app", async () => {
    const invalid = withBackend({ answer: refusedBy("phone_hub_notice_invalid"), app: APP });
    expect(await invalid.run(["--json", "hi"])).toBe(2);
    expect(JSON.parse(invalid.output.stderr).error.code).toBe("phone_hub_notice_invalid");
    expect(invalid.appRequests).toEqual([]);
    // An agent's long message to a backend from before Dure kept them.
    const before = withBackend({ answer: refusedBy("phone_hub_notice_invalid"), app: APP });
    expect(await before.run(["--json", "x".repeat(281)], { DURE_AGENT_ID: "agent-1" })).toBe(2);
    expect(JSON.parse(before.output.stderr).error.message).toContain("takes at most 280 characters");
    const unavailable = withBackend({ answer: refusedBy("phone_hub_notice_unavailable"), app: APP });
    expect(await unavailable.run(["hi"])).toBe(1);
    expect(unavailable.appRequests).toEqual([]);
    const limited = withBackend({ answer: () => ({ result: { status: "rate_limited", retryAfterMs: 4_000,
      agent: null, desktop: { status: "not_sent", reason: "rate_limited" },
      phone: { status: "not_sent", reason: "rate_limited" } } }), app: APP });
    expect(await limited.run(["hi"])).toBe(1);
    expect(limited.output.stdout).toBe("Rate limited; nothing was shown. Try again in 4 s.\n");
    expect(limited.appRequests).toEqual([]);
  });

  it("lets an app from before the notice feed show what the backend told no app", async () => {
    const noApp = (phone) => () => ({ result: { status: phone.status === "queued" ? "delivered" : "not_delivered",
      notice: "n.2", agent: null, desktop: { status: "not_sent", reason: "no_app" }, phone } });
    const notSent = { status: "not_sent", reason: "no_push_service" };

    const shown = withBackend({ answer: noApp(notSent), app: APP });
    expect(await shown.run(["--json", "hi"])).toBe(0);
    expect(shown.appRequests).toHaveLength(1);
    expect(JSON.parse(shown.output.stdout)).toMatchObject({
      status: "delivered", notice: "n.2", desktop: { status: "shown" }, phone: notSent,
    });

    const phoneOnly = withBackend({ answer: noApp({ status: "queued" }) });
    expect(await phoneOnly.run(["hi"])).toBe(0);
    expect(phoneOnly.output.stdout).toBe(
      "Delivered from a command: desktop not shown (no Dure app is connected to this host), phone queued.\n");

    const nobody = withBackend({ answer: noApp(notSent) });
    expect(await nobody.run(["--json", "hi"])).toBe(1);
    const refused = JSON.parse(nobody.output.stderr);
    expect(refused.error.code).toBe("client_unavailable");
    expect(refused.error.receipt.notice).toBe("n.2");
  });

  it("prints the backend's receipt as the app's, with ok", async () => {
    const answered = { schemaVersion: 1, status: "not_delivered", notice: "n.3", agent: null,
      desktop: { status: "unconfirmed", reason: "no_answer" }, phone: { status: "not_sent", reason: "off" } };
    const silent = withBackend({ answer: () => ({ result: answered }), app: APP });
    expect(await silent.run(["--json", "hi"])).toBe(1);
    expect(JSON.parse(silent.output.stdout)).toEqual({ ok: true, ...answered });
    // Told, but no app answered in time: it is not asked again.
    expect(silent.appRequests).toEqual([]);
  });

  it("does not say a message was not sent when an app was told and has not answered", async () => {
    const told = { schemaVersion: 1, notice: "cnv-1:9", agent: null,
      desktop: { status: "unconfirmed", reason: "no_answer" }, phone: { status: "not_sent", reason: "off" } };
    const command = withBackend({ answer: () => ({ result: { ...told, status: "not_delivered" } }), app: APP });
    expect(await command.run(["hi"])).toBe(1);
    const parts = "desktop unconfirmed (the app was told and has not said whether it showed it), "
      + "phone not alerted (these notifications are off in Settings).";
    expect(command.output.stdout).toBe(`Sent from a command: ${parts} It may have been shown: don't send it again.\n`);
    const agent = withBackend({ answer: () => ({ result: { ...told, status: "kept", alerted: false,
      agent: { id: "agent-1", name: "Builder" }, kept: { organizationId: "org-1", conversation: "cnv-1", seq: 9 } } }), app: APP });
    expect(await agent.run(["hi"], { DURE_AGENT_ID: "agent-1" })).toBe(0);
    expect(agent.output.stdout)
      .toBe(`Kept for the person from Builder: ${parts} The person reads it in your conversation: don't send it again.\nThis is message 9.\n`);
    expect([...command.appRequests, ...agent.appRequests]).toEqual([]);
  });

  it("keeps the backend's phone part when the app fails or is outdated", async () => {
    const noApp = (phone) => () => ({ result: { status: phone.status === "queued" ? "delivered" : "not_delivered",
      notice: "n.4", agent: null, desktop: { status: "not_sent", reason: "no_app" }, phone } });
    const failing = { ...APP, receipt: () => { throw Object.assign(new Error("connection refused"), { code: "client_request_failed" }); } };

    const queuedAppFails = withBackend({ answer: noApp({ status: "queued" }), app: failing });
    expect(await queuedAppFails.run(["--json", "hi"])).toBe(0);
    expect(JSON.parse(queuedAppFails.output.stdout)).toMatchObject({ ok: true, notice: "n.4", phone: { status: "queued" } });

    const nothingQueued = withBackend({ answer: noApp({ status: "not_sent", reason: "no_phone" }), app: failing });
    expect(await nothingQueued.run(["--json", "hi"])).toBe(1);
    expect(JSON.parse(nothingQueued.output.stderr).error).toMatchObject({
      code: "client_request_failed", receipt: { notice: "n.4" },
    });

    const outdated = { descriptor: { port: 1, token: "t", capabilities: [] }, receipt: DELIVERED };
    const old = withBackend({ answer: noApp({ status: "not_sent", reason: "no_phone" }), app: outdated });
    expect(await old.run(["--json", "hi"])).toBe(1);
    expect(JSON.parse(old.output.stderr).error).toMatchObject({ code: "client_outdated", receipt: { notice: "n.4" } });
    expect(old.appRequests).toEqual([]);

    const limitedApp = { ...APP, receipt: { ...DELIVERED, status: "rate_limited", retryAfterMs: 9_000,
      desktop: { status: "not_sent", reason: "rate_limited" } } };
    const phoneTookIt = withBackend({ answer: noApp({ status: "queued" }), app: limitedApp });
    expect(await phoneTookIt.run(["--json", "hi"])).toBe(0);
    const merged = JSON.parse(phoneTookIt.output.stdout);
    expect(merged.status).toBe("delivered");
    expect(merged).not.toHaveProperty("retryAfterMs");
  });
});

describe("dure notify for an agent, whose message is kept (#2651)", () => {
  const builder = { id: "agent-1", name: "Builder" };
  const kept = { organizationId: "org-1", conversation: "cnv-1", seq: 9 };
  const notSent = (reason) => ({ status: "not_sent", reason });

  it("waits for a late kept receipt and prints the message number without sending again", async () => {
    const generation = "generation-1";
    const profile = profileForDescriptor({ generation, socketPath: "fixture" }, ["phone_hub.v1"]);
    const requests = [];
    const localExchange = async (_endpoint, bytes, { deadlineMs }) => {
      const { operation, apiVersion, requestId } = JSON.parse(bytes.toString("utf8"));
      requests.push([operation, deadlineMs]);
      // Saved near the backend's 20 s deadline, with the reply still in transit.
      if (deadlineMs <= 20_500) return { kind: "timeout", stdout: Buffer.alloc(0) };
      const response = { schemaVersion: 1, apiVersion, requestId, kind: "dure.backend.response",
        backend: { id: profile.expected.backendId, generation, protocol: profile.expected.protocol.maximum,
          capabilities: profile.expected.capabilities, observedAtMs: Date.now() },
        result: { status: "kept", kept, agent: builder, desktop: { status: "unconfirmed" }, phone: notSent("off") } };
      return { kind: "success", stdout: Buffer.from(JSON.stringify(response)) };
    };
    let stdout = "";
    const code = await runNotifyCommand(["x".repeat(1536)], {
      environment: { HMUX_SESSION_ID: "session-1", HMUX_WORKSPACE_ID: "workspace-1" },
      loadBackend: async () => ({ profile, transportOptions: { localExchange } }),
      loadDescriptor: () => null,
      stdout: (text) => { stdout += text; },
    });
    expect(requests).toEqual([["phone_hub.notify", 30_000]]);
    expect(code).toBe(0);
    expect(stdout).toContain("This is message 9.");
  });

  it("sends a long message whole and exits 0 when it is kept, with or without a notification", async () => {
    const long = "word ".repeat(400).trim();
    const held = { schemaVersion: 1, status: "kept", alerted: false, notice: "cnv-1:9", kept, agent: builder,
      desktop: notSent("computer_limit"), phone: notSent("computer_limit") };
    const quiet = withBackend({ answer: () => ({ result: held }), app: APP });
    expect(await quiet.run([long], { DURE_AGENT_ID: "agent-1" })).toBe(0);
    expect(quiet.backendRequests[0].body.text).toBe(long);
    expect(quiet.appRequests).toEqual([]);
    expect(quiet.output.stdout).toBe(
      "Kept for the person from Builder, with no notification: desktop not shown and phone not alerted "
      + "(this computer's notification limits held it back). The person reads it in your conversation: don't send it again.\nThis is message 9.\n");

    // A backend that names the limit says which, shared by every agent on
    // this computer, and when notifications go again (#3151).
    const said = [
      [{ limit: "day", most: 100, againInMs: 32_400_000 },
        "this computer's 100 notifications for today (UTC), shared by every agent on it, are spent; "
        + "notifications go again in 9h 0m"],
      [{ limit: "pace", most: 6, againInMs: 40_500 },
        "this computer's 6 notifications at once, shared by every agent on it, are spent; "
        + "notifications go again in 40s"],
      // A message that asks nothing left a share of the limit for questions (#3229).
      [{ limit: "day", most: 90, againInMs: 32_400_000, forQuestions: 10 },
        "this computer's 90 notifications for today (UTC), shared by every agent on it, are spent, "
        + "and 10 more are kept for questions (--option or --field); notifications go again in 9h 0m"],
      [{ limit: "pace", most: 5, againInMs: 40_500, forQuestions: 1 },
        "this computer's 5 notifications at once, shared by every agent on it, are spent, "
        + "and 1 more is kept for questions (--option or --field); notifications go again in 40s"],
    ];
    for (const [computerLimit, words] of said) {
      const named = withBackend({ answer: () => ({ result: { ...held, computerLimit } }) });
      expect(await named.run(["hi"], { DURE_AGENT_ID: "agent-1" })).toBe(0);
      expect(named.output.stdout).toBe(`Kept for the person from Builder, with no notification: ${words}.`
        + " The person reads it in your conversation: don't send it again.\nThis is message 9.\n");
    }
    const unknown = withBackend({ answer: () => ({ result: { ...held, computerLimit: { limit: "week", most: 1 } } }) });
    await unknown.run(["hi"], { DURE_AGENT_ID: "agent-1" });
    expect(unknown.output.stdout).toBe(quiet.output.stdout);

    const shown = { ...held, status: "delivered", alerted: true, desktop: { status: "shown" }, phone: { status: "queued" } };
    const loud = withBackend({ answer: () => ({ result: shown }) });
    expect(await loud.run(["--json", "Which one?"], { DURE_AGENT_ID: "agent-1" })).toBe(0);
    expect(JSON.parse(loud.output.stdout)).toEqual({ ok: true, ...shown });
    const words = withBackend({ answer: () => ({ result: shown }) });
    await words.run(["Which one?"], { DURE_AGENT_ID: "agent-1" });
    expect(words.output.stdout).toBe("Kept for the person and delivered from Builder: desktop shown, phone queued.\nThis is message 9.\n");
  });

  it("names the Work summary time, including when an app handles the desktop part", async () => {
    const atMs = Date.parse("2026-12-21T13:10:00Z");
    const result = {
      status: "kept", kept, agent: builder, alerted: false,
      desktop: notSent("computer_limit"), phone: notSent("computer_limit"),
      computerLimit: { limit: "day", most: 100, againInMs: 39_000_000 },
      summary: { count: 2, atMs, pending: true },
    };
    const waiting = withBackend({ answer: () => ({ result }), app: APP });
    expect(await waiting.run(["hi"])).toBe(0);
    expect(waiting.appRequests).toEqual([]);
    expect(waiting.output.stdout).toBe(
      "Kept for the person from Builder. Alert bundled in the Work summary scheduled for 13:10:00 UTC."
      + " The person reads it in your conversation: don't send it again.\nThis is message 9.\n");

    const summary = { count: 2, atMs, pending: false };
    const noApp = { ...result, summary, desktop: notSent("no_app"), phone: notSent("no_phone"),
      shown: "2 new messages in Work" };
    const alone = withBackend({ answer: () => ({ result: noApp }) });
    expect(await alone.run(["hi"])).toBe(0);
    expect(alone.output.stdout).toContain("Work summary at 13:10:00 UTC. Desktop not shown (no Dure app is connected to this host), "
      + "phone not alerted (no phone paired with this host gets messages).");
    const shown = withBackend({ answer: () => ({ result: noApp }), app: APP });
    expect(await shown.run(["--json", "hi"])).toBe(0);
    expect(shown.appRequests[0].body.message).toBe(noApp.shown);
    expect(JSON.parse(shown.output.stdout)).toMatchObject({
      status: "delivered", alerted: true, summary, computerLimit: result.computerLimit,
    });
  });

  it("says when nothing was kept, and why", async () => {
    const spent = { status: "rate_limited", retryAfterMs: 4_000, kept: null, notKept: "rate_limited", agent: builder,
      desktop: notSent("rate_limited"), phone: notSent("rate_limited") };
    const limited = withBackend({ answer: () => ({ result: spent }) });
    expect(await limited.run(["hi"], { DURE_AGENT_ID: "agent-1" })).toBe(1);
    expect(limited.output.stdout).toBe("Rate limited; nothing was kept or shown. Try again in 4 s.\n");

    const unkept = { status: "delivered", notice: "n.5", kept: null, notKept: "store_unavailable", agent: builder,
      desktop: { status: "shown" }, phone: notSent("no_phone") };
    const shownOnly = withBackend({ answer: () => ({ result: unkept }) });
    expect(await shownOnly.run(["hi"], { DURE_AGENT_ID: "agent-1" })).toBe(0);
    expect(shownOnly.output.stdout).toBe(
      "Not kept: Dure could not keep it just now. Delivered from Builder: desktop shown, "
      + "phone not alerted (no phone paired with this host gets messages). "
      + "Whether a phone paired with the person's computer alerts is decided on that computer, not on this host.\n");

    // Longer than an alert carries and not kept: nothing showed a part of
    // it, no app is asked to, and the agent can send it again.
    const partOnly = { status: "not_delivered", notice: "n.6", kept: null, notKept: "store_unavailable", agent: builder,
      desktop: notSent("not_kept"), phone: notSent("not_kept") };
    const long = withBackend({ answer: () => ({ result: partOnly }), app: APP });
    expect(await long.run(["word ".repeat(100).trim()], { DURE_AGENT_ID: "agent-1" })).toBe(1);
    expect(long.output.stdout).toMatch(/^Not kept: Dure could not keep it just now\./u);
    expect(long.appRequests).toEqual([]);
  });

  it("takes up to 16 KiB from an agent, and 280 characters from anything else or through the app", async () => {
    const answered = { status: "kept", kept, agent: builder, desktop: notSent("no_app"), phone: notSent("no_phone") };
    const most = withBackend({ answer: () => ({ result: answered }) });
    expect(await most.run(["x".repeat(16 * 1024)], { DURE_AGENT_ID: "agent-1" })).toBe(0);
    const over = withBackend({ answer: () => ({ result: answered }) });
    expect(await over.run(["--json", "x".repeat(16 * 1024 + 1)], { DURE_AGENT_ID: "agent-1" })).toBe(2);
    expect(JSON.parse(over.output.stderr).error.reason).toBe("too_long");
    expect(over.backendRequests).toEqual([]);
    const command = withBackend({ answer: () => ({ result: answered }) });
    expect(await command.run(["x".repeat(281)])).toBe(2);
    expect(command.backendRequests).toEqual([]);

    const appOnly = withBackend({ answer: refusedBy("backend_operation_unsupported"), app: APP });
    expect(await appOnly.run(["--json", "x".repeat(281)], { DURE_AGENT_ID: "agent-1" })).toBe(2);
    const refused = JSON.parse(appOnly.output.stderr).error;
    expect(refused).toMatchObject({ code: "notify_message_invalid", reason: "too_long" });
    expect(refused.message).toContain("this host's Dure backend does not take messages");
    expect(appOnly.appRequests).toEqual([]);
  });

  it("asks a busy backend again, so it still keeps an agent's long message (#3152)", async () => {
    const long = "word ".repeat(100).trim();
    const answered = { status: "kept", kept, agent: builder, desktop: notSent("no_app"), phone: notSent("no_phone") };
    const busy = withBackend({ answer: refusedFirst(2, "backend_busy", () => ({ result: answered })) });
    expect(await busy.run([long], { DURE_AGENT_ID: "agent-1" })).toBe(0);
    expect(busy.backendRequests.map((request) => request.body.text)).toEqual([long, long, long]);
    expect(busy.pauses).toEqual([250, 1_000]);
    expect(busy.output.stdout).toBe("Kept for the person from Builder, with no notification: "
      + "desktop not shown (no Dure app is connected to this host), "
      + "phone not alerted (no phone paired with this host gets messages)."
      + " The person reads it in your conversation: don't send it again.\nThis is message 9.\n");

    // Still busy: the message is fine and was not kept, so the same command
    // is the next step, not a shorter message.
    const stays = withBackend({ answer: refusedBy("backend_busy"), app: APP });
    expect(await stays.run(["--json", long], { DURE_AGENT_ID: "agent-1" })).toBe(1);
    const refused = JSON.parse(stays.output.stderr).error;
    expect(refused.code).toBe("backend_busy");
    expect(refused).not.toHaveProperty("reason");
    expect(refused.message).toBe("The message is longer than 280 characters. Only this host's Dure backend keeps "
      + "a longer one, and this host's Dure backend stayed busy (backend_busy). Nothing was shown. "
      + "Run the same command again shortly.");
    expect(stays.backendRequests).toHaveLength(4);
    expect(stays.pauses).toEqual([250, 1_000, 3_000]);
    expect(stays.appRequests).toEqual([]);

    const noApp = withBackend({ answer: refusedBy("backend_busy") });
    expect(await noApp.run(["hi"], { DURE_AGENT_ID: "agent-1" })).toBe(1);
    expect(noApp.output.stderr).toContain("stayed busy (backend_busy), so nothing was shown. Run the same command again shortly.");
  });

  it("reads an agent's files itself and sends each in parts before the message that names them", async () => {
    const root = mkdtempSync(join(tmpdir(), "dure-notify-files-"));
    cleanups.push(() => rmSync(root, { recursive: true, force: true }));
    const plan = join(root, "plan.png");
    writeFileSync(plan, "the plan");
    const big = join(root, "big.bin");
    const bigBytes = Buffer.alloc(300 * 1024, 7);
    writeFileSync(big, bigBytes);
    const answered = { status: "kept", kept, agent: builder, desktop: notSent("no_app"), phone: notSent("no_phone") };
    const sent = withBackend({ answer: uploads({ notify: () => ({ result: answered }) }),
      capabilities: ["phone_hub.v1", "team.v1"] });
    expect(await sent.run(["--file", plan, "--file", big, "The plan"], { DURE_AGENT_ID: "agent-1" })).toBe(0);
    const [begin, ...rest] = sent.backendRequests;
    expect(begin.operation).toBe("team.personal_upload");
    expect(begin.requiredCapabilities).toEqual(["team.v1"]);
    expect(begin.body).toEqual({
      schemaVersion: 1, do: "begin", name: "plan.png", clientId: expect.stringMatching(/^n-[0-9a-f]{32}-f0$/u),
      bytes: 8, sha256: createHash("sha256").update("the plan").digest("hex"), agent: { agentId: "agent-1" },
    });
    // No conversation: the backend puts it in the agent's own with the person.
    expect(begin.body).not.toHaveProperty("conversation");
    const steps = rest.map((request) => request.body.do ?? request.operation);
    expect(steps).toEqual(["part", "end", "begin", "part", "part", "part", "end", "phone_hub.notify"]);
    const parts = rest.filter((request) => request.body.do === "part" && request.body.upload === "upload-2");
    expect(parts.map((request) => request.body.offset)).toEqual([0, 131072, 262144]);
    expect(Buffer.concat(parts.map((request) => Buffer.from(request.body.data, "base64")))).toEqual(bigBytes);
    expect(rest.at(-1).body).toEqual({
      schemaVersion: 1, text: "The plan", sender: { agentId: "agent-1" }, attachments: ["file-1", "file-2"],
    });

    const empty = join(root, "empty.txt");
    writeFileSync(empty, "");
    const pipe = join(root, "pipe");
    const madePipe = spawnSync("mkfifo", [pipe]).status === 0;
    for (const [files, says] of [
      [[join(root, "gone.png")], "No file can be read at"],
      [[root], "is not a file"],
      [[empty], "is empty"],
      [["/dev/null"], "is not a file"],
      ...(madePipe ? [[[pipe], "is not a file"]] : []),
      [Array.from({ length: 11 }, () => plan), "at most 10 files"],
    ]) {
      const refused = withBackend({ answer: uploads({}), capabilities: ["phone_hub.v1", "team.v1"] });
      const args = ["--json", ...files.flatMap((file) => ["--file", file]), "The plan"];
      expect(await refused.run(args, { DURE_AGENT_ID: "agent-1" })).toBe(2);
      const error = JSON.parse(refused.output.stderr).error;
      expect(error.code).toBe("notify_message_invalid");
      expect(error.message).toContain(says);
      expect(refused.backendRequests).toEqual([]);
    }
    // Only an agent's message is kept, and so carries files.
    const command = withBackend({ answer: uploads({}), capabilities: ["phone_hub.v1", "team.v1"] });
    expect(await command.run(["--file", plan, "The plan"])).toBe(2);
    expect(command.output.stderr).toContain("Only an agent's message carries files");
    expect(command.backendRequests).toEqual([]);
  });

  it("sends no message when a file did not go, and says why", async () => {
    const root = mkdtempSync(join(tmpdir(), "dure-notify-files-"));
    cleanups.push(() => rmSync(root, { recursive: true, force: true }));
    const plan = join(root, "plan.png");
    writeFileSync(plan, "the plan");
    const agent = { DURE_AGENT_ID: "agent-1" };
    const both = ["phone_hub.v1", "team.v1"];

    const secret = withBackend({ capabilities: both, app: APP,
      answer: uploads({ end: () => ({ refused: { refused: "invalid_file", why: "secret" } }) }) });
    expect(await secret.run(["--file", plan, "--json", "The plan"], agent)).toBe(1);
    const refused = JSON.parse(secret.output.stderr).error;
    expect(refused.code).toBe("notify_files_unsent");
    expect(refused.message).toContain("invalid_file: secret");
    expect(secret.backendRequests.map((request) => request.operation)).not.toContain("phone_hub.notify");
    expect(secret.appRequests).toEqual([]);

    const older = withBackend({ capabilities: both, app: APP,
      answer: uploads({ begin: refusedBy("backend_operation_unsupported") }) });
    expect(await older.run(["--file", plan, "The plan"], agent)).toBe(1);
    expect(older.output.stderr).toContain("does not take files yet");
    expect(older.appRequests).toEqual([]);

    const nobody = withBackend({ capabilities: both, answer: uploads({ begin: refusedBy("team_agent_unknown") }) });
    expect(await nobody.run(["--file", plan, "The plan"], agent)).toBe(1);
    expect(nobody.output.stderr).toContain("runs no agent here");
    const waits = withBackend({ capabilities: both, answer: uploads({ begin: refusedBy("team_upload_rate_limited") }) });
    expect(await waits.run(["--file", plan, "The plan"], agent)).toBe(1);
    expect(waits.output.stderr).toContain("Rate limited");

    // A busy backend is asked again for each step, as for the message.
    const answered = { status: "kept", kept, agent: builder, desktop: notSent("no_app"), phone: notSent("no_phone") };
    const busy = withBackend({ capabilities: both, answer: refusedFirst(1, "backend_busy", uploads({
      part: refusedFirst(1, "recovering", (request) => ({ received: request.body.offset })),
      notify: refusedFirst(1, "backend_busy", () => ({ result: answered })),
    })) });
    expect(await busy.run(["--file", plan, "The plan"], agent)).toBe(0);
    expect(busy.backendRequests.map((request) => request.body.do ?? request.operation))
      .toEqual(["begin", "begin", "part", "part", "end", "phone_hub.notify", "phone_hub.notify"]);
    expect(busy.pauses).toEqual([250, 250, 250]);
    expect(busy.backendRequests.at(-1).body.attachments).toEqual(["file-1"]);

    // An upload that fails partway is let go of, not left to take room.
    const broken = withBackend({ capabilities: both, answer: uploads({ part: refusedBy("team_request_invalid") }) });
    expect(await broken.run(["--file", plan, "--json", "The plan"], agent)).toBe(1);
    expect(JSON.parse(broken.output.stderr).error.code).toBe("team_request_invalid");
    expect(broken.backendRequests.map((request) => request.body.do ?? request.operation))
      .toEqual(["begin", "part", "cancel"]);
    expect(broken.backendRequests.at(-1).body.upload).toBe("upload-1");
    const unteamed = withBackend({ capabilities: ["phone_hub.v1"], answer: uploads({}), app: APP });
    expect(await unteamed.run(["--file", plan, "The plan"], agent)).toBe(1);
    expect(unteamed.output.stderr).toContain("does not take files yet");
    expect(unteamed.backendRequests).toEqual([]);

    // The app shows words only: with no backend to keep them, nothing goes.
    const appOnly = withBackend({ answer: uploads({}), app: APP });
    expect(await appOnly.run(["--file", plan, "--json", "The plan"], agent)).toBe(1);
    const unsent = JSON.parse(appOnly.output.stderr).error;
    expect(unsent.code).toBe("notify_files_unsent");
    expect(appOnly.backendRequests).toEqual([]);
    expect(appOnly.appRequests).toEqual([]);
    const notices = withBackend({ capabilities: both, app: APP,
      answer: uploads({ notify: refusedBy("backend_operation_unsupported") }) });
    expect(await notices.run(["--file", plan, "--json", "The plan"], agent)).toBe(1);
    expect(JSON.parse(notices.output.stderr).error.code).toBe("notify_files_unsent");
    expect(notices.appRequests).toEqual([]);
    const before = withBackend({ capabilities: both, app: APP,
      answer: uploads({ notify: refusedBy("phone_hub_notice_invalid") }) });
    expect(await before.run(["--file", plan, "The plan"], agent)).toBe(2);
    expect(before.output.stderr).toContain("a backend from before Dure kept files takes none");
  });

  it("lets an app from before the notice feed show the beginning of what was kept", async () => {
    const long = "word ".repeat(100).trim();
    const told = { status: "kept", notice: "cnv-1:9", kept, alerted: false, agent: builder,
      desktop: notSent("no_app"), phone: notSent("no_phone") };
    const older = withBackend({ answer: () => ({ result: told }), app: APP });
    expect(await older.run(["--json", long], { DURE_AGENT_ID: "agent-1" })).toBe(0);
    const shown = older.appRequests[0].body.message;
    expect([...shown].length).toBeLessThanOrEqual(280);
    expect(shown.endsWith("word…")).toBe(true);
    expect(JSON.parse(older.output.stdout)).toMatchObject({
      status: "delivered", alerted: true, kept, notice: "cnv-1:9", desktop: { status: "shown" },
    });

    // What the backend's alerts show, without what looks like a secret.
    const redacted = { ...told, shown: "the token is [redacted]" };
    const careful = withBackend({ answer: () => ({ result: redacted }), app: APP });
    expect(await careful.run(["the token is ghp_0123456789abcdef0123456789abcdef0123"], { DURE_AGENT_ID: "agent-1" }))
      .toBe(0);
    expect(careful.appRequests[0].body.message).toBe("the token is [redacted]");

    const failing = { ...APP, receipt: () => { throw Object.assign(new Error("refused"), { code: "client_request_failed" }); } };
    const keptAnyway = withBackend({ answer: () => ({ result: told }), app: failing });
    expect(await keptAnyway.run(["hi"], { DURE_AGENT_ID: "agent-1" })).toBe(0);
    expect(keptAnyway.output.stdout).toContain("Kept for the person from Builder");
  });
});

describe("dure notify asks the person (#2843)", () => {
  const builder = { id: "agent-1", name: "Builder" };
  const agent = { DURE_AGENT_ID: "agent-1" };
  const notSent = (reason) => ({ status: "not_sent", reason });
  const asked = { schemaVersion: 1, status: "delivered", alerted: true, notice: "cnv-1:9",
    kept: { organizationId: "org-1", conversation: "cnv-1", seq: 9 }, agent: builder,
    desktop: { status: "shown" }, phone: { status: "queued" } };
  const options = (labels) => labels.map((label, at) => ({ id: String(at + 1), label }));

  it("asks with choices or fields beside the words, and names the question's message", async () => {
    const choice = withBackend({ answer: () => ({ result: asked }), app: APP });
    expect(await choice.run(["--option", "Start fresh", "--option", "Keep going", "Which way?"], agent)).toBe(0);
    expect(choice.backendRequests[0].body).toEqual({
      schemaVersion: 1, text: "Which way?", sender: { agentId: "agent-1" },
      ask: { response: { kind: "select", options: options(["Start fresh", "Keep going"]),
        minSelections: 1, maxSelections: 1 } },
    });
    expect(choice.appRequests).toEqual([]);
    expect(choice.output.stdout).toBe("Kept for the person and delivered from Builder: desktop shown, phone queued.\n"
      + "The question is message 9; dure notify --withdraw 9 withdraws it.\n");

    const many = withBackend({ answer: () => ({ result: asked }) });
    await many.run(["--many", "--option", "a", "--option", "b", "--option", "c", "Which ones?"], agent);
    expect(many.backendRequests[0].body.ask.response).toMatchObject({ minSelections: 1, maxSelections: 3 });

    const fields = withBackend({ answer: () => ({ result: asked }) });
    expect(await fields.run(["--field", "Day=Monday", "--field", "Time", "--field", " Room =", "--field", "Note=a=b",
      "--json", "When?"], agent)).toBe(0);
    expect(fields.backendRequests[0].body.ask).toEqual({ response: { kind: "fields", fields: [
      { id: "1", label: "Day", value: "Monday" }, { id: "2", label: "Time" }, { id: "3", label: "Room" },
      { id: "4", label: "Note", value: "a=b" }] } });
    expect(JSON.parse(fields.output.stdout)).toEqual({ ok: true, ...asked });
  });

  it("says why the host did not take a question, and shows nothing", async () => {
    const refusal = (why) => ({ result: { schemaVersion: 1, status: "not_delivered", notice: "n.7", kept: null,
      notKept: "refused", refusal: { refused: "invalid_ask", why }, agent: builder,
      desktop: notSent("not_kept"), phone: notSent("not_kept") } });
    for (const [why, says] of [
      ["not_2_to_6_options", "A question has 2 to 6 choices: give --option 2 to 6 times."],
      ["asks_for_secret", "A field is not for a password, a key or a token: a command that needs one gets it with dure secret run."],
      ["too_many_open", "20 of your questions wait for the person. "
        + "Withdraw one that needs no answer any more first: dure notify --withdraw SEQ."],
      ["a_newer_reason", "Dure did not take the question (a_newer_reason)."],
    ]) {
      const refused = withBackend({ answer: () => refusal(why), app: APP });
      expect(await refused.run(["--option", "Only", "Which?"], agent)).toBe(1);
      expect(refused.output.stdout).toBe(`Not asked: ${says} Nothing was shown.\n`);
      expect(refused.appRequests).toEqual([]);
    }
  });

  it("asks only as an agent, through this host's backend, and never as words alone", async () => {
    for (const [args, says] of [
      [["--option", "a", "--field", "b", "Which?"], "Ask with --option or with --field, not both."],
      [["--many", "Which?"], "--many goes with --option."],
    ]) {
      const wrong = withBackend({ answer: () => ({ result: asked }) });
      expect(await wrong.run(args, agent)).toBe(2);
      expect(wrong.output.stderr).toBe(`${says}\n`);
      expect(wrong.backendRequests).toEqual([]);
    }
    const command = withBackend({ answer: () => ({ result: asked }) });
    expect(await command.run(["--option", "a", "--option", "b", "Which?"])).toBe(2);
    expect(command.output.stderr).toContain("Only an agent asks the person");
    expect(command.backendRequests).toEqual([]);

    // No backend that takes notices, or one from before questions: the app
    // would show the words without the choices, so nothing is shown.
    const none = withBackend({ capabilities: [], app: APP });
    expect(await none.run(["--option", "a", "--option", "b", "Which?"], agent)).toBe(1);
    expect(none.output.stderr).toContain("A question goes only through this host's Dure backend");
    expect(none.appRequests).toEqual([]);
    const before = withBackend({ answer: refusedBy("phone_hub_notice_invalid"), app: APP });
    expect(await before.run(["--option", "a", "--option", "b", "Which?"], agent)).toBe(2);
    expect(before.output.stderr).toContain("it takes one only from an agent it runs, "
      + "and one from before Dure took questions takes none");
    expect(before.output.stderr).toContain("update Dure on this host, or ask in words, without --option and --field. "
      + "Nothing was shown.");
    // The refused request was the only one: nothing went to the app or again to the backend.
    expect(before.backendRequests.map((request) => request.operation)).toEqual(["phone_hub.notify"]);
    expect(before.appRequests).toEqual([]);
  });

  it("withdraws a question of the agent's own in its conversation with the person", async () => {
    const conversations = { schemaVersion: 1, answer: { answer: "recent", with: { items: [
      { conversation: "cnv-2", kind: "channel", with: [], unread: 0, lastReadSeq: 0 },
      { conversation: "cnv-1", kind: "dm", with: [{ principal: "prn-mina", kind: "person" }], unread: 0, lastReadSeq: 0 },
    ] } } };
    const answers = (command) => (request) => ({
      result: request.operation === "team.personal_query" ? conversations : command,
    });
    const capabilities = ["phone_hub.v1", "team.v1"];
    const done = withBackend({ capabilities, answer: answers({ schemaVersion: 1, reply: { reply: "done" } }) });
    expect(await done.run(["--withdraw", "9"], agent)).toBe(0);
    expect(done.backendRequests).toEqual([
      { operation: "team.personal_query", requiredCapabilities: ["team.v1"], body: { schemaVersion: 1,
        query: { read: "recent", kinds: ["dm"], limit: 50 }, agent: { agentId: "agent-1" } } },
      { operation: "team.personal_command", requiredCapabilities: ["team.v1"], body: { schemaVersion: 1,
        command: { do: "set_ask", conversation: "cnv-1", seq: 9, to: { state: "withdrawn" } }, agent: { agentId: "agent-1" } } },
    ]);
    expect(done.output.stdout).toBe("Withdrew the question of message 9: the person no longer sees it waiting.\n");

    // The conversation with the person on a later page of direct messages.
    const later = { schemaVersion: 1, answer: { answer: "recent", with: { items: [
      { conversation: "cnv-3", kind: "dm", with: [{ principal: "prn-agent", kind: "agent", agentId: "agent-2" }],
        unread: 0, lastReadSeq: 0 }], next: { at: 5, conversation: "cnv-3" } } } };
    const queries = [];
    const paged = withBackend({ capabilities, answer: (request) => {
      if (request.operation !== "team.personal_query") return { result: { schemaVersion: 1, reply: { reply: "done" } } };
      queries.push(request.body.query);
      return { result: queries.length === 1 ? later : conversations };
    } });
    expect(await paged.run(["--withdraw", "9"], agent)).toBe(0);
    expect(queries).toEqual([{ read: "recent", kinds: ["dm"], limit: 50 },
      { read: "recent", kinds: ["dm"], limit: 50, after: { at: 5, conversation: "cnv-3" } }]);
    expect(paged.backendRequests.at(-1).body.command.conversation).toBe("cnv-1");

    const settled = withBackend({ capabilities,
      answer: answers({ schemaVersion: 1, refused: { refused: "invalid_ask", why: "settled" } }) });
    expect(await settled.run(["--withdraw", "9"], agent)).toBe(1);
    expect(settled.output.stderr).toBe("The question of message 9 is answered already.\n");

    for (const args of [["--withdraw", "nine"], ["--withdraw", "0"], ["--withdraw", "9", "and", "words"]]) {
      const wrong = withBackend({ capabilities, answer: answers({}) });
      expect(await wrong.run(args, agent)).toBe(2);
      expect(wrong.backendRequests).toEqual([]);
    }
    const command = withBackend({ capabilities, answer: answers({}) });
    expect(await command.run(["--withdraw", "9"])).toBe(2);
    const older = withBackend({ answer: answers({}) });
    expect(await older.run(["--withdraw", "9"], agent)).toBe(1);
    expect(older.output.stderr).toContain("Questions are kept only by this host's Dure backend");
  });

  it("refuses to send a plain permission question as quiet progress", async () => {
    const text = "May I publish the release notes?";
    const quiet = withBackend({
      answer: () => ({ result: {
        schemaVersion: 1, status: "kept", alerted: false, progress: true, agent: builder, shown: text,
        kept: { organizationId: "org-1", conversation: "cnv-1", throughSeq: 4 },
        desktop: notSent("quiet_progress"), phone: notSent("quiet_progress"),
      } }),
      app: APP,
    });
    expect(await quiet.run(["--progress", "--permission", text], agent)).toBe(2);
    expect(quiet.output.stderr).toContain("--progress cannot be combined");
    expect(quiet.backendRequests).toEqual([]);
    expect(quiet.appRequests).toEqual([]);
  });

  it("sends quiet interim progress through the backend without falling back to desktop popups and refuses decisions", async () => {
    const quiet = withBackend({
      answer: () => ({
        result: {
          schemaVersion: 1,
          status: "kept",
          alerted: false,
          progress: true,
          agent: { id: "agent-1", name: "Codex", project: "Workspace" },
          shown: "Checked retry logs; patching now.",
          kept: { organizationId: "org-1", conversation: "cnv-1", throughSeq: 4 },
          desktop: { status: "not_sent", reason: "quiet_progress" },
          phone: { status: "not_sent", reason: "quiet_progress" },
        },
      }),
      app: APP,
    });
    expect(await quiet.run(["--progress", "Checked retry logs; patching now."], agent)).toBe(0);
    expect(quiet.backendRequests).toEqual([
      {
        operation: "phone_hub.notify",
        requiredCapabilities: ["phone_hub.v1"],
        body: {
          schemaVersion: 1,
          text: "Checked retry logs; patching now.",
          sender: { agentId: "agent-1" },
          progress: true,
        },
      },
    ]);
    expect(quiet.appRequests).toEqual([]);
    expect(quiet.output.stdout).toContain("Kept quiet progress");

    // Decisions and blockers must surface immediately via plain dure notify, never --progress.
    const askProgress = withBackend({ app: APP });
    expect(await askProgress.run(["--progress", "--option", "A", "--option", "B", "Pick one"], agent)).toBe(2);
    expect(askProgress.output.stderr).toContain("--progress cannot be combined");
    expect(askProgress.backendRequests).toEqual([]);
    expect(askProgress.appRequests).toEqual([]);

    // Outside an agent pane or without a backend, --progress never falls back to a popup.
    const command = withBackend({ app: APP });
    expect(await command.run(["--progress", "Checking"])).toBe(2);
    expect(command.backendRequests).toEqual([]);
    const noBackend = withBackend({ capabilities: [], app: APP });
    expect(await noBackend.run(["--progress", "Checking"], agent)).toBe(1);
    expect(noBackend.appRequests).toEqual([]);
  });
});

describe("notify message option placement", () => {
  it.each(["--json", "--file", "--help", "-h", "--option", "--field", "--many"])("refuses trailing %s before sending anything", async (flag) => {
    const { run, requests } = await fixture();
    for (const message of [["--", "수정 완료"], ["수정 완료", "--"]]) {
      const result = await run([...message, flag]);
      expect(result.code).toBe(2);
      expect(result.stderr).toBe(`${flag} came after the message; put options before the message or before --\n`);
    }
    expect(requests).toEqual([]);
  });

  it.each([
    [["--json", "use --json here"], "use --json here"],
    [["use --json here", "--json"], "use --json here"],
    [["--json", "--", "-dash", "--unknown"], "-dash --unknown"],
  ])("keeps message text with options before or after it: %j", async (args, message) => {
    const { run, requests } = await fixture();
    expect((await run(args)).code).toBe(0);
    expect(requests[0].body.message).toBe(message);
  });
});
