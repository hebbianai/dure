import assert from "node:assert/strict";
import { test } from "vitest";
import { ACCOUNTS_HELP, parseAccountsCommand, runAccountsCommand } from "../cli/lib/accounts-command.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { LOGIN_OBSERVATION_CAPABILITY } from "../cli/lib/recovery-accounts.mjs";

const NOW = Date.parse("2026-12-13T09:00:00Z");
const EXPIRES = NOW + 15 * 60_000;
const REGISTER = "provider_credential_profile.register";
const SIGN_IN = (action) => `provider_credential_profile.sign_in.${action}`;
const remoteError = (code) => new BackendTransportError("backend_transport_remote_error",
  { details: { code } });

/** One sign-in as the backend reports it. */
const signIn = (providerId, directory, revision, fields = {}) => ({ schemaVersion: 1, signIn: {
  providerId, profileDirectoryName: directory, revision, stage: "starting", asksForCode: false,
  expiresAtMs: EXPIRES, ...fields } });
const codexWaiting = (directory = "codex-1", revision = 2) => signIn("codex", directory, revision, {
  stage: "waiting_for_person", url: "https://auth.openai.com/codex/device", code: "ZML1-2ZVMR" });
const claudeWaiting = (revision, fields = {}) => signIn("claude", "claude-work", revision, {
  stage: "waiting_for_person", url: "https://claude.ai/oauth/authorize?z-test", asksForCode: true, ...fields });
const signedIn = (providerId, directory, revision, fields = {}) =>
  signIn(providerId, directory, revision, { stage: "signed_in", ...fields });
const failed = (providerId, directory, revision, failure) =>
  signIn(providerId, directory, revision, { stage: "failed", failure });

/** A backend whose sign-in answers each operation with the next of its
 * replies, registers what it is asked to, and lists the registered login. */
function backend(replies, { listing } = {}) {
  const queues = Object.fromEntries(Object.entries(replies).map(([key, value]) => [key, [...value]]));
  const next = (operation) => {
    const queue = queues[operation];
    assert.ok(queue?.length, `no reply left for ${operation}`);
    const reply = queue.length > 1 ? queue.shift() : queue[0];
    if (reply instanceof Error) throw reply;
    return typeof reply === "function" ? reply() : reply;
  };
  return ({ operation, body }) => {
    if (operation === REGISTER) {
      return { result: { schemaVersion: 1, profile: { schemaVersion: 1, providerId: body.providerId,
        referenceId: body.referenceId, credentialGeneration: "credential-v2-new" } } };
    }
    if (operation === "provider_recovery.get") {
      return { result: listing ?? { schemaVersion: 1, policy: null, signedOut: [], profiles: [
        { schemaVersion: 1, providerId: body.providerId, referenceId: "codex-1",
          credentialGeneration: "credential-v2-new" }],
      logins: [{ credentialGeneration: "credential-v2-new", signedIn: true, usage: null }] } };
    }
    const reply = next(operation.replace("provider_credential_profile.sign_in.", ""));
    return reply instanceof Promise ? reply.then((result) => ({ result })) : { result: reply };
  };
}

function fixture(serve, { codes, interrupt } = {}) {
  let clock = NOW;
  const output = [];
  const errors = [];
  const requests = [];
  const canceled = [];
  return { output, errors, requests, options: {
    resolveBackend: async () => ({ profile: { id: "vm", deadlineMs: 10_000, transport: { kind: "ssh" },
      expected: { capabilities: ["account_recovery.v1", LOGIN_OBSERVATION_CAPABILITY, REGISTER] } },
    transportOptions: {} }),
    requestBackend: async (profile, request, transportOptions) => {
      requests.push(request);
      if (request.operation === SIGN_IN("cancel")) canceled.push(request.body);
      return serve(request, transportOptions);
    },
    output: (text) => output.push(text),
    errorOutput: (text) => errors.push(text),
    now: () => clock,
    sleep: async (ms) => { clock += ms; },
    codeReader: codes ? () => ({ next: async () => codes.shift(), close: () => {} }) : undefined,
    onInterrupt: (handler) => { interrupt?.(handler); return () => {}; },
  }, canceled };
}

const operations = (f) => f.requests.map(({ operation }) => operation.replace("provider_credential_profile.", ""));

test("add codex shows its page and code in one block, then registers the folder and shows it as list does", async () => {
  const f = fixture(backend({
    start: [signIn("codex", "codex-1", 1)],
    read: [codexWaiting(), signedIn("codex", "codex-1", 3)],
  }));
  assert.equal(await runAccountsCommand(["add", "codex", "--backend", "vm"], f.options), true);

  assert.deepEqual(operations(f), ["sign_in.start", "sign_in.read", "sign_in.read", "register",
    "provider_recovery.get"]);
  assert.deepEqual(f.requests[0], { operation: SIGN_IN("start"), requiredCapabilities: [REGISTER],
    body: { schemaVersion: 1, providerId: "codex" } });
  // The backend named the folder; every later request names it, and a read
  // waits on the backend for what comes after the revision it saw.
  assert.deepEqual(f.requests[1].body, { schemaVersion: 1, providerId: "codex",
    profileDirectoryName: "codex-1", afterRevision: 1, waitMs: 4000 });
  assert.deepEqual(f.requests[3].body, { schemaVersion: 1, providerId: "codex", referenceId: "codex-1",
    profileDirectoryName: "codex-1" });
  assert.deepEqual(f.output, [
    "Starting codex's sign-in in codex-1 on backend vm…",
    [
      "To sign codex in on backend vm, open this page and enter the code:",
      "  https://auth.openai.com/codex/device",
      "  Code: ZML1-2ZVMR",
      "Enter the code only if you started this sign-in.",
      "The sign-in expires in 15 minutes. Waiting for it…",
    ].join("\n"),
    [
      "Signed codex in on backend vm and registered it as account codex-1.",
      "  codex-1  name unknown  usage unknown",
      "Switch a Run to it: dure runs switch-account RUN --account codex-1 --backend vm --confirm-restart",
    ].join("\n"),
  ]);
  assert.deepEqual(f.errors, []);
});

test("add --json gives the page, code and expiry while it waits, then the result", async () => {
  const f = fixture(backend({
    start: [codexWaiting("codex-work", 2)],
    read: [codexWaiting("codex-work", 2), signedIn("codex", "codex-work", 3)],
    }, { listing: { schemaVersion: 1, policy: null, signedOut: [], profiles: [{ schemaVersion: 1,
      providerId: "codex", referenceId: "codex-work", credentialGeneration: "credential-v2-new" }],
    logins: [{ credentialGeneration: "credential-v2-new", signedIn: true, usage: null }] } }));
  assert.equal(await runAccountsCommand(["add", "codex", "--name", "work", "--json"], f.options), true);

  assert.deepEqual(f.requests[0].body, { schemaVersion: 1, providerId: "codex",
    profileDirectoryName: "codex-work" });
  const [waiting, result, ...rest] = f.output.map((line) => JSON.parse(line));
  assert.deepEqual(rest, []);
  assert.deepEqual(waiting, { schemaVersion: 1, kind: "dure.accounts.add", complete: false,
    stage: "waiting_for_person", backend: "vm", providerId: "codex", accountId: "codex-work",
    url: "https://auth.openai.com/codex/device", code: "ZML1-2ZVMR", asksForCode: false,
    expiresAt: "2026-12-13T09:15:00.000Z" });
  assert.deepEqual(result, { schemaVersion: 1, kind: "dure.accounts.add", complete: true,
    stage: "signed_in", backend: "vm", providerId: "codex", accountId: "codex-work", newlyRegistered: true,
    account: { referenceId: "codex-work", aliasReferenceIds: [], credentialGeneration: "credential-v2-new",
      name: null, profileName: null, signedIn: true, usage: null, organization: null, agentRan: null } });
});

/** A Claude sign-in as the backend keeps it: a read waits for the next
 * revision, and each answer moves it on, to signed in for the right code. */
function claudeSignIn() {
  let state = claudeWaiting(2);
  const waiters = [];
  const others = backend({});
  return (request) => {
    const { operation, body } = request;
    if (operation === SIGN_IN("start")) return { result: state };
    if (operation === SIGN_IN("read")) {
      return body.afterRevision === state.signIn.revision
        ? new Promise((resolve) => waiters.push(() => resolve({ result: state }))) : { result: state };
    }
    if (operation === SIGN_IN("answer")) {
      const revision = state.signIn.revision + 1;
      state = body.answer === "abc#def" ? signedIn("claude", "claude-work", revision)
        : claudeWaiting(revision, { notice: "That doesn't look like the full code." });
      waiters.splice(0).forEach((wake) => wake());
      return { result: state };
    }
    return others(request);
  };
}

test("claude in a terminal: the person pastes the code the page shows, again after the provider refuses one", async () => {
  const f = fixture(claudeSignIn(), { codes: ["short", "abc#def"] });
  assert.equal(await runAccountsCommand(["add", "claude", "--name", "work"], f.options), true);

  const answers = f.requests.filter(({ operation }) => operation === SIGN_IN("answer"));
  assert.deepEqual(answers.map(({ body }) => body), [
    { schemaVersion: 1, providerId: "claude", profileDirectoryName: "claude-work", answer: "short" },
    { schemaVersion: 1, providerId: "claude", profileDirectoryName: "claude-work", answer: "abc#def" },
  ]);
  assert.deepEqual(f.output.slice(0, 2), [
    [
      "To sign claude in on backend vm, open this page and sign in:",
      "  https://claude.ai/oauth/authorize?z-test",
      "Then paste the code the page shows here.",
      "The sign-in expires in 15 minutes. Waiting for it…",
    ].join("\n"),
    "claude: That doesn't look like the full code.",
  ]);
  assert.match(f.output.at(-1), /^Signed claude in on backend vm and registered it as account claude-work\./u);
});

test("claude without a terminal says how to send the code, and --code answers the sign-in that waits", async () => {
  const waiting = fixture(backend({
    start: [claudeWaiting(2)],
    read: [claudeWaiting(2), signedIn("claude", "claude-work", 4)],
  }));
  assert.equal(await runAccountsCommand(["add", "claude", "--name", "work", "--backend", "vm"],
    waiting.options), true);
  assert.ok(waiting.output[0].includes(
    "Then send the code the page shows: dure accounts add claude --name work --code CODE --backend vm"),
  waiting.output[0]);

  const answering = fixture(backend({
    read: [claudeWaiting(2), signedIn("claude", "claude-work", 4)],
    answer: [claudeWaiting(3)],
  }));
  assert.equal(await runAccountsCommand(["add", "claude", "--name", "work", "--code", "abc#def",
    "--backend", "vm", "--json"], answering.options), true);
  assert.deepEqual(operations(answering), ["sign_in.read", "sign_in.answer", "sign_in.read", "register",
    "provider_recovery.get"]);
  assert.deepEqual(answering.requests[0].body, { schemaVersion: 1, providerId: "claude",
    profileDirectoryName: "claude-work" });
  assert.equal(answering.requests[1].body.answer, "abc#def");
  assert.equal(JSON.parse(answering.output.at(-1)).stage, "signed_in");
});

test("--code ends when the provider does not take the code, saying how to send it again", async () => {
  const f = fixture(backend({
    read: [claudeWaiting(2), claudeWaiting(4, { notice: "That doesn't look like the full code." })],
    answer: [claudeWaiting(3)],
  }), { codes: [] });
  // A person types the code only where the page shows: --code asks for none.
  f.options.codeReader = () => { throw new Error("--code asked for a code"); };
  assert.equal(await runAccountsCommand(["add", "claude", "--name", "work", "--code", "short",
    "--backend", "vm"], f.options), false);
  // The person already has the page: only the provider's word on the code shows.
  assert.deepEqual(f.output, []);
  assert.deepEqual(f.errors, ["claude did not take that code: That doesn't look like the full code. The " +
    "sign-in still waits; send the whole code the page shows: dure accounts add claude --name work --code " +
    "CODE --backend vm"]);
});

test("--code waits out what the provider says just before it signs in", async () => {
  const f = fixture(backend({
    read: [claudeWaiting(2), claudeWaiting(4, { notice: "Login successful." }),
      claudeWaiting(4, { notice: "Login successful." }), signedIn("claude", "claude-work", 5)],
    answer: [claudeWaiting(3)],
  }));
  assert.equal(await runAccountsCommand(["add", "claude", "--name", "work", "--code", "abc#def",
    "--backend", "vm"], f.options), true);
  assert.match(f.output.at(-1), /^Signed claude in on backend vm and registered it as account claude-work\./u);
});

test("--code without a sign-in that waits for one says how to start one", async () => {
  for (const reply of [signedIn("claude", "claude-work", 4), remoteError("provider_sign_in_not_found")]) {
    const f = fixture(backend({ read: [reply] }));
    assert.equal(await runAccountsCommand(["add", "claude", "--name", "work", "--code", "abc#def",
      "--backend", "vm"], f.options), false);
    assert.deepEqual(operations(f), ["sign_in.read"]);
    assert.equal(f.errors[0], "No sign-in in claude-work on backend vm waits for a code. Start one: " +
      "dure accounts add claude --name work --backend vm");
  }
});

test("a sign-in that fails says why and how to start again", async () => {
  for (const [failure, expected] of [
    [{ code: "provider_sign_in_refused", message: "Couldn't log in: That code wasn't accepted." },
      "codex did not sign in on backend vm. Couldn't log in: That code wasn't accepted. For a new page, " +
      "run dure accounts add codex --name 1 --backend vm"],
    [{ code: "provider_sign_in_expired" },
      "The sign-in expired before it was finished. For a new page, run dure accounts add codex --name 1 --backend vm"],
    [{ code: "provider_executable_not_found", message: "Provider executable not found on the execution host." },
      "codex can't run on backend vm's host. Provider executable not found on the execution host."],
    [{ code: "provider_credential_profile_unavailable", message: "credential_overlay_wrong_type: shared entry" },
      "Folder codex-1 can't be signed in on backend vm. credential_overlay_wrong_type: shared entry"],
  ]) {
    const f = fixture(backend({ start: [failed("codex", "codex-1", 1, failure)] }));
    assert.equal(await runAccountsCommand(["add", "codex", "--backend", "vm"], f.options), false);
    assert.deepEqual(operations(f), ["sign_in.start"]);
    assert.deepEqual(f.errors, [expected]);
  }

  const json = fixture(backend({ start: [codexWaiting()], read: [failed("codex", "codex-1", 3,
    { code: "provider_sign_in_expired" })] }));
  assert.equal(await runAccountsCommand(["add", "codex", "--json"], json.options), false);
  const report = JSON.parse(json.output.at(-1));
  assert.equal(report.kind, "dure.accounts.error");
  assert.equal(report.action, "add");
  assert.equal(report.error.code, "provider_sign_in_expired");
  assert.match(report.error.guidance, /dure accounts add codex --name 1 --backend vm/u);
});

test("a backend that predates add says to update it or register a login signed in there", async () => {
  const f = fixture(backend({ start: [remoteError("backend_operation_unsupported")] }));
  assert.equal(await runAccountsCommand(["add", "codex", "--name", "work", "--backend", "vm"], f.options), false);
  assert.match(f.errors[0], /^Backend vm predates dure accounts add\. Update Dure on that host, or sign in there/u);
  assert.match(f.errors[0], /dure accounts register/u);
});

test("interrupting the wait cancels the sign-in on the backend", async () => {
  let interrupt;
  const f = fixture(backend({
    start: [codexWaiting()],
    read: [() => { setImmediate(() => interrupt()); return new Promise(() => {}); }],
    cancel: [failed("codex", "codex-1", 3, { code: "provider_sign_in_canceled" })],
  }), { interrupt: (handler) => { interrupt = handler; } });
  assert.equal(await runAccountsCommand(["add", "codex", "--backend", "vm"], f.options), false);
  assert.deepEqual(f.canceled, [{ schemaVersion: 1, providerId: "codex", profileDirectoryName: "codex-1" }]);
  assert.deepEqual(f.errors, ["The sign-in in codex-1 on backend vm was canceled."]);
});

test("signing a registered folder in again names and registers it by the account ID it has", async () => {
  const f = fixture(backend({
    start: [signIn("codex", "codex-work", 2, { stage: "waiting_for_person", registeredAs: "acc-app",
      url: "https://auth.openai.com/codex/device", code: "ZML1-2ZVMR" })],
    read: [signedIn("codex", "codex-work", 3, { registeredAs: "acc-app" })],
  }, { listing: { schemaVersion: 1, policy: null, signedOut: [], profiles: [{ schemaVersion: 1,
    providerId: "codex", referenceId: "acc-app", credentialGeneration: "credential-v2-app" }],
  logins: [{ credentialGeneration: "credential-v2-app", signedIn: true, usage: null }] } }));
  assert.equal(await runAccountsCommand(["add", "codex", "--name", "work", "--json"], f.options), true);
  // Registering again under its own ID binds a folder that was replaced since.
  assert.deepEqual(f.requests.find(({ operation }) => operation === REGISTER).body, { schemaVersion: 1,
    providerId: "codex", referenceId: "acc-app", profileDirectoryName: "codex-work" });
  assert.deepEqual(f.output.map((line) => JSON.parse(line).accountId), ["acc-app", "acc-app"]);

  const text = fixture(backend({
    start: [codexWaiting("codex-work", 2)],
    read: [signedIn("codex", "codex-work", 3, { registeredAs: "acc-app" })],
  }, { listing: { schemaVersion: 1, policy: null, signedOut: [], profiles: [{ schemaVersion: 1,
    providerId: "codex", referenceId: "acc-app", credentialGeneration: "credential-v2-app" }],
  logins: [{ credentialGeneration: "credential-v2-app", signedIn: true, usage: null }] } }));
  assert.equal(await runAccountsCommand(["add", "codex", "--name", "work"], text.options), true);
  assert.deepEqual(text.output.at(-1).split("\n"), [
    "Signed codex in again on backend vm, in account acc-app.",
    "  acc-app  name unknown  usage unknown",
    "Switch a Run to it: dure runs switch-account RUN --account acc-app --backend vm --confirm-restart",
  ]);
});

test("reads that fail now and then keep waiting; an answer that is not this sign-in is refused", async () => {
  const timeout = new BackendTransportError("backend_transport_timeout");
  const f = fixture(backend({
    start: [codexWaiting()],
    read: [timeout, timeout, signedIn("codex", "codex-1", 3)],
  }));
  assert.equal(await runAccountsCommand(["add", "codex"], f.options), true);

  for (const reply of [
    codexWaiting("codex-2"),
    signIn("claude", "codex-1", 2),
    signIn("codex", "codex-1", 2, { stage: "waiting_for_person", url: "https://x/\u001b[2J" }),
    signIn("codex", "codex-1", 2, { stage: "waiting_for_person" }),
    signIn("codex", "codex-1", 2, { stage: "failed", failure: { code: "x", message: "a\nb" } }),
  ]) {
    const invalid = fixture(backend({ start: [reply] }));
    assert.equal(await runAccountsCommand(["add", "codex", "--name", "1"], invalid.options), false);
    assert.deepEqual(invalid.errors, ["Could not sign codex in: The backend returned an invalid sign-in."]);
  }
});

test("add parses the provider, a folder name and a code for one named folder", () => {
  assert.deepEqual(parseAccountsCommand(["add", "claude", "--name", "work", "--code", "a#b", "--json"]),
    { action: "add", providerId: "claude", directory: "claude-work", code: "a#b", backend: undefined,
      json: true });
  assert.deepEqual(parseAccountsCommand(["add", "codex", "--backend", "vm"]),
    { action: "add", providerId: "codex", directory: undefined, code: undefined, backend: "vm", json: false });
  for (const args of [["add"], ["add", "--name", "work"], ["add", "claude", "--code", "a#b"],
    ["add", "claude", "--name", "work", "--code", "a b"], ["add", "codex", "--dir", "codex-work"]]) {
    assert.throws(() => parseAccountsCommand(args), (error) => error.message === ACCOUNTS_HELP, args.join(" "));
  }
  for (const name of ["../work", "a/b", "w.rk", "", "a".repeat(160)]) {
    assert.throws(() => parseAccountsCommand(["add", "codex", "--name", name]), /--name takes one directory name/u,
      name);
  }
});
