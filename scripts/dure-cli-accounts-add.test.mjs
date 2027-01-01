import assert from "node:assert/strict";
import fs from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "vitest";
import { ACCOUNTS_HELP, parseAccountsCommand, runAccountsCommand } from "../cli/lib/accounts-command.mjs";
import { processInterrupt } from "../cli/lib/process-interrupt.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { CLOSE_TO_OTHERS } from "../cli/lib/spawn-credential-refusal.mjs";
import { LOGIN_OBSERVATION_CAPABILITY, SIGN_IN_CAPABILITY } from "../cli/lib/recovery-accounts.mjs";

const NOW = Date.parse("2026-12-13T09:00:00Z");
const EXPIRES = NOW + 15 * 60_000;
const REGISTER = "provider_credential_profile.register";
const SIGN_IN = (action) => `provider_credential_profile.sign_in.${action}`;
const ID = "0123456789abcdef0123456789abcdef";
const remoteError = (code) => new BackendTransportError("backend_transport_remote_error",
  { details: { code } });

/** One sign-in as the backend reports it. */
const signIn = (providerId, directory, revision, fields = {}) => ({ schemaVersion: 1, signIn: {
  signInId: ID, providerId, profileDirectoryName: directory, revision, stage: "starting", asksForCode: false,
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
      expected: { capabilities: ["account_recovery.v1", LOGIN_OBSERVATION_CAPABILITY, REGISTER,
        SIGN_IN_CAPABILITY] } },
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

test("add can still start when the account folder cannot be inspected", async () => {
  const root = fs.mkdtempSync(join(tmpdir(), "dure-add-"));
  try {
    fs.writeFileSync(join(root, "accounts"), "");
    const f = fixture(backend({ start: [signedIn("codex", "codex-work", 1)] }));
    const { profile } = await f.options.resolveBackend();
    profile.transport.kind = "local";
    assert.equal(await runAccountsCommand(["add", "codex", "--name", "work"], {
      ...f.options, environment: { DURE_HOME: root }, resolveBackend: async () => ({ profile }),
    }), true);
    assert.deepEqual(f.errors, []);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("local add inherits the home store only when the account has none", async () => {
  const root = fs.mkdtempSync(join(tmpdir(), "dure-add-"));
  try {
    const account = join(root, "accounts/codex-work");
    const etc = join(root, "etc/codex");
    for (const dir of [account, etc, join(root, ".codex")]) fs.mkdirSync(dir, { recursive: true });
    fs.writeFileSync(join(etc, "config.toml"), 'cli_auth_credentials_store = "file"');
    fs.writeFileSync(join(root, ".codex/config.toml"), 'cli_auth_credentials_store = "auto"');
    for (const explicit of [false, true]) {
      fs.writeFileSync(join(account, "config.toml"), explicit ? 'cli_auth_credentials_store = "file"' : 'model = "example"');
      const f = fixture(backend({ start: [signedIn("codex", "codex-work", 1)] }));
      const { profile } = await f.options.resolveBackend();
      profile.transport.kind = "local";
      const events = [];
      assert.equal(await runAccountsCommand(["add", "codex", "--name", "work"], {
        ...f.options, homeDirectory: root, resolveBackend: async () => ({ profile }),
        environment: { DURE_HOME: root, CODEX_HOME: account, NODE_ENV: "test", DURE_TEST_CODEX_SYSTEM_DIR: etc },
        errorOutput: line => events.push(line),
        requestBackend: (...args) => {
          if (args[1].operation === SIGN_IN("start")) events.push("start");
          return f.options.requestBackend(...args);
        },
      }), true);
      if (explicit) assert.deepEqual(events, ["start"]);
      else {
        assert.equal(events.length, 2);
        assert.match(events[0], /^Codex may keep this login in .+\. If you start signing in again and don't finish, the account may be signed out\.$/u);
        assert.equal(events[1], "start");
      }
    }
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("add warns only for an existing local Codex account, before start, even with JSON", async () => {
  const root = fs.mkdtempSync(join(tmpdir(), "dure-add-"));
  try {
    const etc = join(root, "etc/codex");
    fs.mkdirSync(etc, { recursive: true });
    fs.writeFileSync(join(etc, "config.toml"), 'cli_auth_credentials_store = "keyring"');
    fs.mkdirSync(join(root, "accounts/codex-work"), { recursive: true });
    for (const [kind, name] of [["ssh", "work"], ["local", "new"], ["local", "work"]]) {
      const directory = `codex-${name}`;
      const f = fixture(backend({ start: [signedIn("codex", directory, 1)] }));
      const { profile } = await f.options.resolveBackend();
      profile.transport.kind = kind;
      const events = [];
      const ok = await runAccountsCommand(["add", "codex", "--name", name, "--json"], {
        ...f.options, homeDirectory: root, environment: { DURE_HOME: root, NODE_ENV: "test", DURE_TEST_CODEX_SYSTEM_DIR: etc },
        resolveBackend: async () => ({ profile }),
        errorOutput: (line) => events.push(line),
        requestBackend: (...args) => {
          if (args[1].operation === SIGN_IN("start")) events.push("start");
          return f.options.requestBackend(...args);
        },
      });
      assert.equal(ok, true);
      assert.equal(JSON.parse(f.output[0]).stage, "signed_in");
      assert.deepEqual(events, kind === "local" && name === "work" ?
        [`Codex keeps this login in ${process.platform === "darwin" ? "Keychain" :
          process.platform === "win32" ? "Windows Credential Manager" : "the system keyring"}. If you start signing in again and don't finish, the account is signed out.`, "start"] :
        ["start"]);
    }
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("add codex shows its page and code in one block, then registers the folder and shows it as list does", async () => {
  const f = fixture(backend({
    start: [signIn("codex", "codex-1", 1)],
    read: [codexWaiting(), signedIn("codex", "codex-1", 3)],
  }));
  assert.equal(await runAccountsCommand(["add", "codex", "--backend", "vm"], f.options), true);

  assert.deepEqual(operations(f), ["sign_in.start", "sign_in.read", "sign_in.read", "register",
    "provider_recovery.get"]);
  assert.deepEqual(f.requests[0], { operation: SIGN_IN("start"),
    requiredCapabilities: [SIGN_IN_CAPABILITY], body: { schemaVersion: 1, providerId: "codex" } });
  // Every later request names the sign-in by the ID its start returned, and a
  // read waits on the backend for what comes after the revision it saw.
  assert.deepEqual(f.requests[1].body, { schemaVersion: 1, providerId: "codex", signInId: ID,
    afterRevision: 1, waitMs: 4000 });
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
    stage: "waiting_for_person", backend: "vm", providerId: "codex", signInId: ID, accountId: "codex-work",
    url: "https://auth.openai.com/codex/device", code: "ZML1-2ZVMR", asksForCode: false,
    caution: "Enter the code only if you started this sign-in.", expiresAt: "2026-12-13T09:15:00.000Z" });
  assert.deepEqual(result, { schemaVersion: 1, kind: "dure.accounts.add", complete: true,
    stage: "signed_in", backend: "vm", providerId: "codex", accountId: "codex-work", newlyRegistered: true,
    account: { referenceId: "codex-work", aliasReferenceIds: [], credentialGeneration: "credential-v2-new",
      name: null, profileName: null, signedIn: true, usage: null, organization: null, agentRan: null, recoveryListed: null } });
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
    { schemaVersion: 1, providerId: "claude", signInId: ID, answer: "short" },
    { schemaVersion: 1, providerId: "claude", signInId: ID, answer: "abc#def" },
  ]);
  assert.deepEqual(f.output.slice(0, 2), [
    [
      "To sign claude in on backend vm, open this page and sign in:",
      "  https://claude.ai/oauth/authorize?z-test",
      "Then paste the code the page shows here.",
      "Sign in and send the code back only if you started this sign-in.",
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
    `Then send the code the page shows: dure accounts add claude --sign-in ${ID} --code CODE --backend vm\n` +
    "Sign in and send the code back only if you started this sign-in."), waiting.output[0]);

  const json = fixture(backend({
    start: [claudeWaiting(2)],
    read: [claudeWaiting(2), signedIn("claude", "claude-work", 4)],
  }));
  assert.equal(await runAccountsCommand(["add", "claude", "--name", "work", "--json"], json.options), true);
  const record = JSON.parse(json.output[0]);
  assert.equal(record.answerCommand, `dure accounts add claude --sign-in ${ID} --code CODE --backend vm`);
  assert.equal(record.caution, "Sign in and send the code back only if you started this sign-in.");

  const answering = fixture(backend({
    read: [claudeWaiting(2), signedIn("claude", "claude-work", 4)],
    answer: [claudeWaiting(3)],
  }));
  assert.equal(await runAccountsCommand(["add", "claude", "--sign-in", ID, "--code", "abc#def",
    "--backend", "vm", "--json"], answering.options), true);
  assert.deepEqual(operations(answering), ["sign_in.read", "sign_in.answer", "sign_in.read", "register",
    "provider_recovery.get"]);
  assert.deepEqual(answering.requests[0].body, { schemaVersion: 1, providerId: "claude", signInId: ID });
  assert.deepEqual(answering.requests[1].body, { schemaVersion: 1, providerId: "claude", signInId: ID,
    answer: "abc#def" });
  // The folder comes from the sign-in, and is the one registered.
  assert.equal(answering.requests[3].body.profileDirectoryName, "claude-work");
  assert.equal(JSON.parse(answering.output.at(-1)).stage, "signed_in");
});

test("--code ends when the provider does not take the code, saying how to send it again", async () => {
  const f = fixture(backend({
    read: [claudeWaiting(2), claudeWaiting(4, { notice: "That doesn't look like the full code." })],
    answer: [claudeWaiting(3)],
  }), { codes: [] });
  // A person types the code only where the page shows: --code asks for none.
  f.options.codeReader = () => { throw new Error("--code asked for a code"); };
  assert.equal(await runAccountsCommand(["add", "claude", "--sign-in", ID, "--code", "short",
    "--backend", "vm"], f.options), false);
  // The person already has the page: only the provider's word on the code shows.
  assert.deepEqual(f.output, []);
  assert.deepEqual(f.errors, ["claude did not take that code: That doesn't look like the full code. The " +
    `sign-in still waits; send the whole code the page shows: dure accounts add claude --sign-in ${ID} ` +
    "--code CODE --backend vm"]);
  // It is left waiting for the next code.
  assert.deepEqual(f.canceled, []);
});

test("--code waits out what the provider says just before it signs in", async () => {
  const f = fixture(backend({
    read: [claudeWaiting(2), claudeWaiting(4, { notice: "Login successful." }),
      claudeWaiting(4, { notice: "Login successful." }), signedIn("claude", "claude-work", 5)],
    answer: [claudeWaiting(3)],
  }));
  assert.equal(await runAccountsCommand(["add", "claude", "--sign-in", ID, "--code", "abc#def",
    "--backend", "vm"], f.options), true);
  assert.match(f.output.at(-1), /^Signed claude in on backend vm and registered it as account claude-work\./u);
});

test("re-signing in a blocked account on a remote backend includes --backend in conflict commands (#5218)", async () => {
  const listing = {
    schemaVersion: 1,
    policy: null,
    signedOut: [],
    profiles: [{
      schemaVersion: 1,
      providerId: "codex",
      referenceId: "codex-work",
      credentialGeneration: "credential-v2-new",
    }],
    blockedProfiles: [{
      providerId: "codex",
      referenceId: "codex-work",
      credentialGeneration: "credential-v2-new",
      check: "credential_overlay_wrong_type",
      entries: ["plugins", "sessions"],
    }],
    logins: [{ credentialGeneration: "credential-v2-new", signedIn: true, usage: null }],
  };
  const f = fixture(backend(
    { start: [signedIn("codex", "codex-work", 1, { registeredAs: "codex-work" })] },
    { listing },
  ));
  assert.equal(await runAccountsCommand(["add", "codex", "--name", "work", "--backend", "vm"], f.options), true);
  const text = f.output.join("\n");
  assert.ok(text.includes("folder conflict"));
  assert.ok(text.includes("Sign in separately: dure accounts add codex --backend vm --name <new-name>."));
  assert.ok(text.includes("Forget this ID: dure accounts forget codex --account codex-work --backend vm."));
});

test("--code without a sign-in that waits for one says why and how to start one", async () => {
  for (const [reply, expected] of [
    [signedIn("claude", "claude-work", 4), `No claude sign-in ${ID} on backend vm waits for a code. ` +
      "Start one: dure accounts add claude --name work --backend vm"],
    [remoteError("provider_sign_in_not_found"), `No claude sign-in ${ID} on backend vm waits for a code. ` +
      "Start one: dure accounts add claude --backend vm"],
    [failed("claude", "claude-work", 4, { code: "provider_sign_in_expired" }), "The sign-in expired before " +
      "it was finished. For a new page, run dure accounts add claude --name work --backend vm"],
    // An old code's sign-in is never another one's.
    [signIn("claude", "claude-work", 2, { signInId: "f".repeat(32), stage: "waiting_for_person",
      url: "https://claude.ai/oauth/authorize?z-test", asksForCode: true }),
    "Could not sign claude in: The backend returned an invalid sign-in."],
  ]) {
    const f = fixture(backend({ read: [reply] }));
    assert.equal(await runAccountsCommand(["add", "claude", "--sign-in", ID, "--code", "abc#def",
      "--backend", "vm"], f.options), false);
    assert.deepEqual(operations(f), ["sign_in.read"]);
    assert.deepEqual(f.errors, [expected]);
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
    [{ code: "provider_credential_profile_unavailable", message: "credential_changeable_by_others: Other accounts may" },
      `Other accounts on backend vm's computer may change what codex-1 uses. ${CLOSE_TO_OTHERS}`],
    [{ code: "provider_credential_profile_unavailable", message: "credential_changeable_by_others: Other accounts " +
      "on this computer may change codex-1 in accounts. Take their access away under its Properties, Security." },
      "Other accounts on backend vm's computer may change codex-1 in accounts. Take their access away under its " +
      "Properties, Security. Check the settings there for anything you didn't add, then run the command again."],
    [{ code: "provider_credential_profile_unavailable", message: "credential_multiple_accounts_unsupported: Several" },
      "Backend vm predates several codex accounts on Windows. Update Dure on that host, then run `dure backend " +
      "activate` there (its agents keep running, and Chats keep their turn and the commands they started)."],
    [{ code: "provider_sign_in_name_conflict", message: "codex-Work is in use there, and a disk that ignores " +
      "case counts it as the same folder." }, "Backend vm can't sign codex in as codex-1. codex-Work is in use " +
      "there, and a disk that ignores case counts it as the same folder. Choose another --name."],
    [{ code: "provider_sign_in_abandoned" }, "The sign-in in codex-1 on backend vm stopped because no " +
      "command followed it for a minute. For a new page, run dure accounts add codex --name 1 --backend vm"],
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

/** A backend whose profile doesn't declare `missing`. */
function olderBackend(...missing) {
  const f = fixture(backend({}));
  const { resolveBackend } = f.options;
  f.options.resolveBackend = async () => {
    const resolved = await resolveBackend();
    const { expected } = resolved.profile;
    expected.capabilities = expected.capabilities.filter((capability) => !missing.includes(capability));
    return resolved;
  };
  return f;
}

const PREDATES = "Backend vm predates dure accounts add. Update Dure on that host, then run " +
  "`dure backend activate` there (its agents keep running, and Chats keep their turn and the commands they started).";

test("a backend that predates add prints the commands that sign in on its host and register the login", async () => {
  for (const [args, expected] of [
    [["codex", "--name", "work"], [
      "To sign codex in by hand instead, run on that host:",
      "  mkdir -p ~/.dure/accounts/codex-work",
      "  chmod 700 ~/.dure/accounts ~/.dure/accounts/codex-work",
      '  if dure accounts help 2>/dev/null | grep -Fq "dure accounts login codex"; then',
      "    CODEX_HOME=~/.dure/accounts/codex-work dure accounts login codex --device-auth",
      "  else",
      "    CODEX_HOME=~/.dure/accounts/codex-work codex login --device-auth",
      "  fi",
      "Then register it from this computer:",
      "  dure accounts register codex --dir codex-work --backend vm"]],
    // Only the backend knows which names are free there.
    [["claude"], [
      "To sign claude in by hand instead, run on that host, with a name of your own for NAME:",
      "  mkdir -p ~/.dure/accounts/claude-NAME",
      "  chmod 700 ~/.dure/accounts ~/.dure/accounts/claude-NAME",
      "  CLAUDE_CONFIG_DIR=~/.dure/accounts/claude-NAME claude auth login",
      "Then register it from this computer:",
      "  dure accounts register claude --dir claude-NAME --backend vm"]],
  ]) {
    const f = olderBackend(SIGN_IN_CAPABILITY);
    assert.equal(await runAccountsCommand(["add", ...args, "--backend", "vm"], f.options), false);
    assert.deepEqual(f.requests, []);
    assert.deepEqual(f.errors, [[PREDATES, ...expected].join("\n")]);
  }

  const json = olderBackend(SIGN_IN_CAPABILITY);
  assert.equal(await runAccountsCommand(["add", "codex", "--name", "work", "--json"], json.options), false);
  assert.match(JSON.parse(json.output[0]).error.guidance, /\n {2}dure accounts register codex --dir codex-work --backend vm$/u);

  // A backend its profile says signs in, but that no longer does.
  const live = fixture(backend({ start: [new BackendTransportError("backend_transport_capability_missing",
    { details: { capability: SIGN_IN_CAPABILITY } })] }));
  assert.equal(await runAccountsCommand(["add", "codex", "--backend", "vm"], live.options), false);
  assert.match(live.errors[0], /^Backend vm predates dure accounts add\..+\nTo sign codex in by hand instead/u);
});

test("the way by hand is left out where it can't work", async () => {
  for (const [provider, missing] of [
    // The backend can't register a login either.
    ["codex", [SIGN_IN_CAPABILITY, REGISTER]],
    // Its own sign-in would sign the person's own login in, not the folder's.
    ["antigravity", [SIGN_IN_CAPABILITY]],
  ]) {
    const f = olderBackend(...missing);
    assert.equal(await runAccountsCommand(["add", provider, "--backend", "vm"], f.options), false);
    assert.deepEqual(f.errors, [PREDATES]);
  }
});

test("an update is suggested only for a provider a newer backend signs in", async () => {
  const unsupported = () => fixture(backend({ start: [remoteError("provider_sign_in_unsupported")] }));
  const older = unsupported();
  assert.equal(await runAccountsCommand(["add", "antigravity", "--backend", "vm"], older.options), false);
  assert.deepEqual(older.errors, [PREDATES.replace("accounts add.", "accounts add antigravity.")]);

  const never = "dure accounts add signs in claude, codex and antigravity.";
  // Whether the backend predates add or refuses the provider itself.
  for (const refusing of [unsupported, () => olderBackend(SIGN_IN_CAPABILITY)]) {
    const kimi = refusing();
    assert.equal(await runAccountsCommand(["add", "kimi", "--name", "work", "--backend", "vm"], kimi.options), false);
    assert.deepEqual(kimi.errors, [[
      `Backend vm can't sign kimi in. ${never}`,
      "To sign kimi in by hand instead, run on that host:",
      "  mkdir -p ~/.dure/accounts/kimi-work",
      "  chmod 700 ~/.dure/accounts ~/.dure/accounts/kimi-work",
      "  KIMI_CODE_HOME=~/.dure/accounts/kimi-work kimi login",
      "Then register it from this computer:",
      "  dure accounts register kimi --dir kimi-work --backend vm",
    ].join("\n")]);

    // It has no separate accounts to sign in to.
    const gemini = refusing();
    assert.equal(await runAccountsCommand(["add", "gemini", "--backend", "vm"], gemini.options), false);
    assert.deepEqual(gemini.errors, [`Backend vm can't sign gemini in. ${never}`]);
  }
});

test("interrupting the wait cancels the sign-in on the backend", async () => {
  let interrupt;
  const f = fixture(backend({
    start: [codexWaiting()],
    read: [() => { setImmediate(() => interrupt()); return new Promise(() => {}); }],
    cancel: [failed("codex", "codex-1", 3, { code: "provider_sign_in_canceled" })],
  }), { interrupt: (handler) => { interrupt = handler; } });
  assert.equal(await runAccountsCommand(["add", "codex", "--backend", "vm"], f.options), false);
  assert.deepEqual(f.canceled, [{ schemaVersion: 1, providerId: "codex", signInId: ID }]);
  assert.deepEqual(f.errors, ["The sign-in in codex-1 on backend vm was canceled."]);
});

test("a command that ends on an error cancels its sign-in; a signal to end it is an interrupt", async () => {
  const timeout = new BackendTransportError("backend_transport_timeout");
  const f = fixture(backend({
    start: [codexWaiting()],
    read: [timeout],
    cancel: [failed("codex", "codex-1", 3, { code: "provider_sign_in_canceled" })],
  }));
  assert.equal(await runAccountsCommand(["add", "codex", "--backend", "vm"], f.options), false);
  assert.deepEqual(f.canceled, [{ schemaVersion: 1, providerId: "codex", signInId: ID }]);
  assert.equal(f.errors.length, 1);

  const handler = () => {};
  const stop = processInterrupt(handler);
  for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"]) {
    assert.ok(process.listeners(signal).includes(handler), signal);
  }
  stop();
  for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"]) {
    assert.ok(!process.listeners(signal).includes(handler), signal);
  }
});

test("a code that could not be sent says so at once and is asked for again", async () => {
  const claude = claudeSignIn();
  let refusedOnce = false;
  const f = fixture((request) => {
    if (request.operation === SIGN_IN("answer") && !refusedOnce) {
      refusedOnce = true;
      throw new BackendTransportError("backend_transport_timeout");
    }
    return claude(request);
  }, { codes: ["abc#def", "abc#def"] });
  assert.equal(await runAccountsCommand(["add", "claude", "--name", "work"], f.options), true);
  assert.match(f.output[1], /^Couldn't send the code to claude: /u);
  assert.equal(f.requests.filter(({ operation }) => operation === SIGN_IN("answer")).length, 2);
  assert.match(f.output.at(-1), /^Signed claude in on backend vm and registered it as account claude-work\./u);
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

  const waiting = (fields) => signIn("codex", "codex-1", 2, { stage: "waiting_for_person",
    url: "https://auth.openai.com/codex/device", ...fields });
  for (const reply of [
    codexWaiting("codex-2"),
    signIn("claude", "codex-1", 2),
    waiting({ signInId: "x" }),
    waiting({ signInId: undefined }),
    waiting({ url: "https://x/\u001b[2J" }),
    waiting({ url: "https://auth.openai.com@evil.example/codex/device" }),
    waiting({ url: "https://auth.openai.com:8443/codex/device" }),
    waiting({ url: "http://auth.openai.com/codex/device" }),
    waiting({ url: undefined }),
    waiting({ notice: 7 }),
    signIn("codex", "codex-1", 2, { stage: "failed", failure: { code: "x", message: ["a"] } }),
  ]) {
    const invalid = fixture(backend({ start: [reply] }));
    assert.equal(await runAccountsCommand(["add", "codex", "--name", "1"], invalid.options), false);
    assert.deepEqual(invalid.errors, ["Could not sign codex in: The backend returned an invalid sign-in."]);
  }
});

test("a provider's line that is not printable is never shown, and the sign-in goes on", async () => {
  const f = fixture(backend({
    start: [claudeWaiting(2, { notice: "reordered \u202Etxet" })],
    read: [claudeWaiting(3, { notice: "two\u2028lines" }), claudeWaiting(4, { notice: "zero\u200Bwidth" }),
      signedIn("claude", "claude-work", 5)],
  }));
  assert.equal(await runAccountsCommand(["add", "claude", "--name", "work", "--json"], f.options), true);
  const records = f.output.map((line) => JSON.parse(line));
  assert.equal(records.length, 2);
  assert.equal(records[0].notice, undefined);
  assert.equal(records.at(-1).stage, "signed_in");

  const refused = fixture(backend({ start: [failed("codex", "codex-1", 1,
    { code: "provider_sign_in_refused", message: "Couldn't log in\u202E." })] }));
  assert.equal(await runAccountsCommand(["add", "codex", "--backend", "vm"], refused.options), false);
  assert.deepEqual(refused.errors, ["codex did not sign in on backend vm. For a new page, run " +
    "dure accounts add codex --name 1 --backend vm"]);
});

test("add parses the provider, a folder name, and a code for the sign-in its ID names", () => {
  assert.deepEqual(parseAccountsCommand(["add", "claude", "--sign-in", ID, "--code", "a#b", "--json"]),
    { action: "add", providerId: "claude", directory: undefined, signInId: ID, code: "a#b", backend: undefined,
      json: true });
  assert.deepEqual(parseAccountsCommand(["add", "codex", "--name", "work-2", "--backend", "vm"]),
    { action: "add", providerId: "codex", directory: "codex-work-2", signInId: undefined, code: undefined,
      backend: "vm", json: false });
  for (const args of [["add"], ["add", "--name", "work"], ["add", "claude", "--code", "a#b"],
    ["add", "claude", "--sign-in", ID], ["add", "claude", "--name", "work", "--sign-in", ID, "--code", "a#b"],
    ["add", "claude", "--sign-in", ID.toUpperCase(), "--code", "a#b"],
    ["add", "claude", "--sign-in", ID, "--code", "a b"], ["add", "codex", "--dir", "codex-work"]]) {
    assert.throws(() => parseAccountsCommand(args), (error) => error.message === ACCOUNTS_HELP, args.join(" "));
  }
  // A disk that ignores case would take Work for work.
  for (const name of ["../work", "a/b", "w.rk", "", "Work", "a".repeat(160)]) {
    assert.throws(() => parseAccountsCommand(["add", "codex", "--name", name]),
      /--name takes one directory name.* It must use only lowercase letters, digits, - and _\./u, name);
  }
});
