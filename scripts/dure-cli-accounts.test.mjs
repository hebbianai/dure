import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test, vi } from "vitest";
import { sshBackendProfile } from "./lib/dure-cli-ssh-fixture.mjs";
import { hmuxSession, hostGeneration } from "./lib/dure-session-test-fixture.mjs";
import { ACCOUNTS_HELP, parseAccountsCommand, runAccountsCommand } from "../cli/lib/accounts-command.mjs";
import { FORGET_CAPABILITY } from "../cli/lib/accounts-forget.mjs";
import { createPrivateFolder } from "../cli/lib/app-control-location.mjs";
import { backendProfileQueryContext } from "../cli/lib/backend-query-context.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { LOGIN_OBSERVATION_CAPABILITY, SIGN_IN_CAPABILITY } from "../cli/lib/recovery-accounts.mjs";
import { runRecoveryCommand } from "../cli/lib/recovery-command.mjs";

const registered = (providerId, referenceId) => ({ schemaVersion: 1, profile: { schemaVersion: 1,
  providerId, referenceId, credentialGeneration: "credential-v2-generation" } });
const remoteError = (code) => new BackendTransportError("backend_transport_remote_error",
  { details: { code } });

const MINUTE = 60_000;
const NOW = Date.parse("2026-12-05T09:00:00Z");

function fixture(requestBackend, backendId = "vm",
  capabilities = ["account_recovery.v1", LOGIN_OBSERVATION_CAPABILITY, SIGN_IN_CAPABILITY, FORGET_CAPABILITY],
  transport = "ssh_stdio") {
  const output = [];
  const errors = [];
  const routes = [];
  const requests = [];
  return { output, errors, routes, requests, options: {
    resolveBackend: async (selection) => {
      routes.push(selection);
      return { profile: { id: backendId, transport: { kind: transport },
        expected: { capabilities } },
      transportOptions: { deadlineMs: 5000 } };
    },
    requestBackend: async (profile, request, transportOptions) => {
      requests.push({ profile, request, transportOptions });
      return requestBackend(request);
    },
    output: (text) => output.push(text),
    errorOutput: (text) => errors.push(text),
    now: () => NOW,
  } };
}

const succeeds = ({ body }) => ({ result: registered(body.providerId, body.referenceId) });

const windowsSignIn = "On Windows, only Codex and Claude can have more than one account for now. Other agents use this computer's sign-in.";
const unsupported = "credential_multiple_accounts_unsupported";
const registerOther = ["register", "antigravity", "--dir", "antigravity-work"];
const register = ["register", "codex", "--dir", "codex-work"];

test("local Windows registration refuses before any request, in text and JSON", async () => {
  const f = fixture(succeeds, "local", undefined, "local");
  const options = { ...f.options, platform: "win32" };
  assert.equal(await runAccountsCommand(registerOther, options), false);
  assert.equal(await runAccountsCommand([...registerOther, "--json"], options), false);
  assert.deepEqual(f.requests, []);
  assert.deepEqual(f.errors, [windowsSignIn]);
  const report = JSON.parse(f.output[0]);
  assert.equal(report.complete, false);
  assert.equal(report.error.code, unsupported);
  assert.equal(report.error.message, windowsSignIn);
});

test("local Windows registration of a Codex account goes to the backend", async () => {
  const f = fixture(succeeds, "local", undefined, "local");
  assert.equal(await runAccountsCommand(register, { ...f.options, platform: "win32" }), true);
  assert.equal(f.requests.length, 1);
  assert.deepEqual(f.errors, []);
});

test("on Windows a folder that isn't signed in yet is left to dure accounts add", async () => {
  const unready = () => { throw remoteError("provider_credential_profile_unavailable"); };
  const said = async (platform) => {
    const f = fixture(unready, "local", undefined, "local");
    assert.equal(await runAccountsCommand(register, { ...f.options, platform }), false);
    return f.errors.join("\n");
  };
  const onWindows = await said("win32");
  assert.match(onWindows, /dure accounts add codex --name work --backend local/u);
  assert.doesNotMatch(onWindows, /mkdir|chmod/u);
  assert.match(await said("darwin"), /mkdir -p/u);
});

test("Windows registration reads the default destination without bootstrapping a local backend", async ({ onTestFinished }) => {
  const root = mkdtempSync(join(tmpdir(), "dure-register-"));
  const home = join(root, "dure");
  onTestFinished(() => {
    vi.unstubAllEnvs();
    rmSync(root, { recursive: true, force: true });
  });
  vi.stubEnv("HOME", join(root, "home"));
  vi.stubEnv("DURE_HOME", home);
  vi.stubEnv("HMUX_DISCOVERY_ROOT", join(root, "discovery"));
  vi.stubEnv("DURE_CONTROL_PLANE_BIN", join(root, "missing-control-plane"));
  vi.stubEnv("DURE_BACKEND_PROFILE", undefined);
  const f = fixture(succeeds);
  const options = { ...f.options, platform: "win32", resolveBackend: backendProfileQueryContext };
  assert.equal(await runAccountsCommand(registerOther, options), false);
  assert.equal(existsSync(home), false);
  assert.deepEqual(f.requests, []);
  assert.deepEqual(f.errors, [windowsSignIn]);

  createPrivateFolder(home);
  writeFileSync(join(home, "backend-profiles.json"), JSON.stringify({
    schemaVersion: 1, kind: "dure.backend_profiles",
    profiles: [sshBackendProfile({ id: "vm", defaultProfile: true })],
  }), { mode: 0o600 });
  assert.equal(await runAccountsCommand(register, options), true);
  assert.equal(f.requests[0].profile.id, "vm");
});

test("Windows can register on a remote host, and a backend of an older release there is named", async () => {
  const args = [...register, "--backend", "vm"];
  const remote = fixture(succeeds);
  assert.equal(await runAccountsCommand(args, { ...remote.options, platform: "win32" }), true);
  assert.equal(remote.requests[0].request.operation, "provider_credential_profile.register");

  const f = fixture(() => { throw remoteError(unsupported); });
  const options = { ...f.options, platform: "darwin" };
  assert.equal(await runAccountsCommand(args, options), false);
  assert.equal(await runAccountsCommand([...args, "--json"], options), false);
  assert.equal(f.errors.length, 1);
  assert.match(f.errors[0], /^Backend vm predates several codex accounts on Windows\. Update Dure on that host/);
  const { error } = JSON.parse(f.output[0]);
  assert.equal(error.remoteCode, unsupported);
  assert.equal(error.guidance, f.errors[0]);
});

test("register sends only names to the chosen backend, with the directory as the account ID", async () => {
  const f = fixture(succeeds);
  assert.equal(await runAccountsCommand(["register", "codex", "--dir", "codex-work",
    "--backend", "vm"], f.options), true);
  assert.deepEqual(f.routes, [{ backend: "vm", backendSpecified: true }]);
  assert.equal(f.requests.length, 1);
  assert.equal(f.requests[0].profile.id, "vm");
  assert.deepEqual(f.requests[0].transportOptions, { deadlineMs: 5000 });
  assert.deepEqual(f.requests[0].request, {
    operation: "provider_credential_profile.register",
    requiredCapabilities: ["provider_credential_profile.register"],
    body: { schemaVersion: 1, providerId: "codex", referenceId: "codex-work",
      profileDirectoryName: "codex-work" },
  });
  assert.deepEqual(f.output, [[
    "Registered codex account codex-work on backend vm.",
    "Switch a Run to it: dure runs switch-account RUN --account codex-work --backend vm --confirm-restart",
  ].join("\n")]);
  assert.deepEqual(f.errors, []);
});

test("running register again repeats the same request and account ID", async () => {
  const f = fixture(succeeds);
  const args = ["register", "claude", "--dir", "claude-work", "--json"];
  assert.equal(await runAccountsCommand(args, f.options), true);
  assert.equal(await runAccountsCommand(args, f.options), true);
  assert.deepEqual(f.requests[1].request, f.requests[0].request);
  const report = { schemaVersion: 1, kind: "dure.accounts.register", complete: true, backend: "vm",
    providerId: "claude", accountId: "claude-work", profile: registered("claude", "claude-work").profile };
  assert.deepEqual(f.output.map((text) => JSON.parse(text)), [report, report]);
});

test("without --backend the command leaves backend selection to the default", async () => {
  const f = fixture(succeeds, "local");
  assert.equal(await runAccountsCommand(["register", "codex", "--dir", "codex-work"], f.options), true);
  assert.deepEqual(f.routes, [{ backend: undefined, backendSpecified: false }]);
  assert.match(f.output[0], /on backend local\./u);
});

test("a directory that is not one provider-scoped name is refused before any backend request", async () => {
  for (const directory of ["~/.dure/accounts/codex-work", "../codex-work", "codex-", "work",
    "claude-work", "codex-w.rk", `codex-${"a".repeat(160)}`]) {
    const f = fixture(succeeds);
    await assert.rejects(runAccountsCommand(["register", "codex", "--dir", directory], f.options),
      /--dir takes one directory name/u, directory);
    assert.deepEqual(f.requests, [], directory);
  }
});

test("incomplete or unknown invocations show the command's usage", () => {
  for (const args of [["register"], ["register", "--dir", "codex-work"], ["register", "codex"],
    ["add", "codex", "--dir", "codex-work"], ["register", "codex", "--dir", "codex-a", "--dir", "codex-b"],
    ["register", "codex", "--dir", "codex-a", "--profile", "x"], ["status"], ["list", "claude", "codex"],
    ["list", "claude", "--dir", "claude-work"], ["list", "../claude"]]) {
    assert.throws(() => parseAccountsCommand(args), (error) => error.message === ACCOUNTS_HELP, args.join(" "));
  }
  assert.throws(() => parseAccountsCommand(["list", "--backend"]), { message: "--backend needs a backend profile ID." });
  for (const args of [[], ["help"], ["--help"], ["register", "--help"], ["register", "codex", "-h"]]) {
    assert.deepEqual(parseAccountsCommand(args), { action: "help" }, args.join(" "));
  }
});

test("a directory that is not ready says what to run on the host, for each provider", async () => {
  for (const [provider, signIn] of [
    ["codex", "CODEX_HOME=~/.dure/accounts/codex-work codex login --device-auth"],
    ["claude", "CLAUDE_CONFIG_DIR=~/.dure/accounts/claude-work claude auth login"],
  ]) {
    const f = fixture(() => { throw remoteError("provider_credential_profile_unavailable"); });
    assert.equal(await runAccountsCommand(["register", provider, "--dir", `${provider}-work`,
      "--backend", "vm"], f.options), false);
    assert.deepEqual(f.output, []);
    assert.match(f.errors[0], new RegExp(`Directory ${provider}-work is not ready on backend vm`, "u"));
    assert.ok(f.errors[0].includes(`chmod 700 ~/.dure/accounts ~/.dure/accounts/${provider}-work`));
    assert.ok(f.errors[0].includes(signIn), signIn);
  }
});

test("a directory that other accounts may change says where to take their access away", async () => {
  const f = fixture(() => { throw remoteError("credential_changeable_by_others"); });
  assert.equal(await runAccountsCommand(["register", "codex", "--dir", "codex-work", "--backend", "vm"], f.options), false);
  assert.match(f.errors[0], /may change what codex-work uses\. Look under Properties, Security/u);
  const named = fixture(() => {
    throw Object.assign(remoteError("credential_changeable_by_others"),
      { message: "Other accounts on this computer may change auth.json in codex-work. Take their access away" });
  });
  assert.equal(await runAccountsCommand(["register", "codex", "--dir", "codex-work", "--backend", "vm"], named.options), false);
  assert.match(named.errors[0], /backend vm's computer may change auth\.json in codex-work\. Take their access away/u);
});

test("a directory the app already registered points at its existing account ID", async () => {
  const f = fixture(() => { throw remoteError("provider_credential_profile_conflict"); });
  assert.equal(await runAccountsCommand(["register", "codex", "--dir", "codex-app",
    "--backend", "vm"], f.options), false);
  assert.match(f.errors[0], /registered differently on backend vm/u);
  assert.ok(f.errors[0].includes("dure accounts list codex --backend vm"));
});

test("--json failures keep the backend's code and add the same guidance", async () => {
  const f = fixture(() => { throw remoteError("provider_credential_profile_conflict"); });
  assert.equal(await runAccountsCommand(["register", "codex", "--dir", "codex-app",
    "--backend", "vm", "--json"], f.options), false);
  assert.deepEqual(f.errors, []);
  const report = JSON.parse(f.output[0]);
  assert.equal(report.kind, "dure.accounts.error");
  assert.equal(report.complete, false);
  assert.equal(report.error.remoteCode, "provider_credential_profile_conflict");
  assert.equal(report.error.profileId, "vm");
  assert.match(report.error.guidance, /dure accounts list codex --backend vm/u);
});

test("a missing backend capability or an unselectable backend is reported, not guessed", async () => {
  const unsupported = fixture(() => { throw new BackendTransportError(
    "backend_transport_capability_missing", { details: { capability: "provider_credential_profile.register" } }); });
  assert.equal(await runAccountsCommand(["register", "codex", "--dir", "codex-work", "--json"],
    unsupported.options), false);
  assert.equal(JSON.parse(unsupported.output[0]).error.capability, "provider_credential_profile.register");

  const f = fixture(succeeds);
  const options = { ...f.options, resolveBackend: async () => ({ error: new Error("no such backend") }) };
  assert.equal(await runAccountsCommand(["register", "codex", "--dir", "codex-work"], options), false);
  assert.deepEqual(f.requests, []);
  assert.match(f.errors[0], /Could not register codex-work/u);
});

test("a response for a different account is refused instead of reported as registered", async () => {
  for (const result of [{}, registered("codex", "acc-other"), registered("claude", "codex-work"),
    { schemaVersion: 1, profile: { ...registered("codex", "codex-work").profile, credentialGeneration: "" } }]) {
    const f = fixture(() => ({ result }));
    assert.equal(await runAccountsCommand(["register", "codex", "--dir", "codex-work"], f.options), false);
    assert.deepEqual(f.output, []);
    assert.match(f.errors[0], /invalid account registration/u);
  }
});

test("the CLI dispatches accounts help without an app, registry or backend", () => {
  assert.match(ACCOUNTS_HELP, /open Settings → Agents, the new-agent dialog/u);
  const root = mkdtempSync(join(tmpdir(), "dure-accounts-help-"));
  const cli = join(import.meta.dirname, "../cli/dure.mjs");
  const env = { PATH: process.env.PATH, HOME: join(root, "home"), DURE_HOME: join(root, "dure"),
    HMUX_DISCOVERY_ROOT: join(root, "discovery") };
  for (const args of [["accounts", "--help"], ["help", "accounts"]]) {
    assert.equal(execFileSync(process.execPath, [cli, ...args], { env, encoding: "utf8" }).trim(), ACCOUNTS_HELP);
  }
});

/** One provider's registered logins as the backend lists them. */
const listed = (providerId, profiles, { logins = [], policy = null } = {}) => ({ schemaVersion: 1, policy,
  profiles: profiles.map(([referenceId, credentialGeneration]) =>
    ({ schemaVersion: 1, providerId, referenceId, credentialGeneration })), signedOut: [], logins });
const servesListings = (listings) => ({ body }) => ({ result: listings[body.providerId] ?? listed(body.providerId, []) });
const FOOTER = [
  "Switch with: dure runs switch-account RUN --account NAME, or an account ID. Any ID of one login selects the same credential.",
  "Use the provider's default login, which needs no registration: dure runs switch-account RUN --account default --confirm-restart",
];

test("list parses an optional provider, the backend and --json", () => {
  for (const [args, expected] of [
    [["list"], { providerId: undefined, backend: undefined, json: false }],
    [["list", "claude"], { providerId: "claude", backend: undefined, json: false }],
    [["list", "--backend", "vm", "--json"], { providerId: undefined, backend: "vm", json: true }],
    [["list", "codex", "--json", "--backend", "vm"], { providerId: "codex", backend: "vm", json: true }],
  ]) {
    const { action, providerId, backend, json } = parseAccountsCommand(args);
    assert.deepEqual({ action, providerId, backend, json }, { action: "list", ...expected }, args.join(" "));
  }
});

test("list shows one provider's logins on the chosen backend, signed in or not, with their usage", async () => {
  const f = fixture(servesListings({ claude: listed("claude",
    [["claude-work", "credential-v2-work"], ["claude-spare", "credential-v2-spare"]], { logins: [
      { credentialGeneration: "credential-v2-work", signedIn: true, usage: { capturedAtMs: NOW - 5 * MINUTE,
        fiveHour: { usedPercent: 100, resetsAtMs: null, capturedAtMs: NOW - 5 * MINUTE } } },
      { credentialGeneration: "credential-v2-spare", signedIn: false, usage: null },
    ] }) }));
  assert.equal(await runAccountsCommand(["list", "claude", "--backend", "vm"], f.options), true);
  assert.deepEqual(f.routes, [{ backend: "vm", backendSpecified: true }]);
  assert.deepEqual(f.requests.map(({ request }) => request), [{ operation: "provider_recovery.get",
    requiredCapabilities: ["account_recovery.v1"],
    body: { schemaVersion: 1, providerId: "claude", observeLogins: true } }]);
  assert.deepEqual(f.requests[0].transportOptions, { deadlineMs: 5000 });
  assert.equal(f.output.join("\n"), [
    "claude accounts on backend vm (automatic recovery: not configured)",
    "  claude-work   name unknown  5h 100% (reset time unknown) · observed 5m ago",
    "  claude-spare  name unknown  signed out",
    "Profile directory names are read from this computer, so they are unknown for remote backend vm.",
    ...FOOTER,
    "Sign claude in on this backend's host: dure accounts add claude --backend vm (see dure accounts help)",
  ].join("\n"));
  assert.deepEqual(f.errors, []);
});

test("list without a provider lists every provider that has accounts, with the shared notes once", async () => {
  const f = fixture(servesListings({ claude: listed("claude", [["claude-work", "credential-v2-work"]],
    { policy: { enabled: false, revision: 2 } }) }));
  assert.equal(await runAccountsCommand(["list"], f.options), true);
  assert.deepEqual(f.routes, [{ backend: undefined, backendSpecified: false }]);
  assert.deepEqual(f.requests.map(({ request }) => request.body),
    ["claude", "codex", "kimi", "antigravity"].map((providerId) =>
      ({ schemaVersion: 1, providerId, observeLogins: true })));
  assert.equal(f.output.join("\n"), [
    "claude accounts on backend vm (automatic recovery: off, revision 2)",
    "  claude-work  name unknown  usage unknown",
    "codex accounts on backend vm (automatic recovery: not configured)",
    "  No codex accounts are registered on this backend.",
    "kimi accounts on backend vm (automatic recovery: not configured)",
    "  No kimi accounts are registered on this backend.",
    "antigravity accounts on backend vm (automatic recovery: not configured)",
    "  No antigravity accounts are registered on this backend.",
    "Profile directory names are read from this computer, so they are unknown for remote backend vm.",
    ...FOOTER,
    "Sign claude, codex or antigravity in on this backend's host: dure accounts add PROVIDER --backend vm, " +
      "or add a login signed in there: dure accounts register PROVIDER --dir NAME --backend vm (see dure accounts help)",
  ].join("\n"));
});

test("list points a provider the backend does not sign in to registering a login signed in there", async () => {
  const f = fixture(servesListings({}));
  assert.equal(await runAccountsCommand(["list", "kimi", "--backend", "vm"], f.options), true);
  assert.equal(f.output.join("\n").split("\n").at(-1),
    "Add a login signed in on this backend's host: dure accounts register kimi --dir NAME --backend vm " +
    "(see dure accounts help)");
});

test("list on a backend that predates add points only to registering a login signed in there", async () => {
  for (const [args, provider] of [[["list", "claude"], "claude"], [["list"], "PROVIDER"]]) {
    const f = fixture(servesListings({}));
    const { resolveBackend } = f.options;
    f.options.resolveBackend = async (selection) => {
      const backend = await resolveBackend(selection);
      backend.profile.expected.capabilities = ["account_recovery.v1", LOGIN_OBSERVATION_CAPABILITY];
      return backend;
    };
    assert.equal(await runAccountsCommand([...args, "--backend", "vm"], f.options), true);
    assert.equal(f.output.join("\n").split("\n").at(-1), "Add a login signed in on this backend's host: " +
      `dure accounts register ${provider} --dir NAME --backend vm (see dure accounts help)`, args.join(" "));
  }
});

test("list --json returns each provider's summarized logins", async () => {
  const f = fixture(servesListings({ codex: listed("codex", [["codex-work", "credential-v2-work"]], { logins: [
    { credentialGeneration: "credential-v2-work", signedIn: true, usage: null }] }) }));
  assert.equal(await runAccountsCommand(["list", "codex", "--json"], f.options), true);
  assert.deepEqual(JSON.parse(f.output[0]), { schemaVersion: 1, kind: "dure.accounts.list", backend: "vm",
    providers: [{ providerId: "codex", policy: null, loginsObserved: true, registeredAccounts: [
      { referenceId: "codex-work", aliasReferenceIds: [], credentialGeneration: "credential-v2-work",
        name: null, profileName: null, signedIn: true, usage: null, organization: null, agentRan: null, recoveryListed: null }] }] });

  const { logins: _, ...unobserved } = listed("codex", []);
  const older = fixture(() => ({ result: unobserved }));
  older.options.resolveBackend = async () => ({ profile: { id: "vm", transport: { kind: "ssh_stdio" },
    expected: { capabilities: ["account_recovery.v1"] } }, transportOptions: {} });
  assert.equal(await runAccountsCommand(["list", "codex", "--json"], older.options), true);
  assert.deepEqual(older.requests[0].request.body, { schemaVersion: 1, providerId: "codex" });
  assert.equal(JSON.parse(older.output[0]).providers[0].loginsObserved, false);
});

test("list names each login as its backend keeps it, before the name its recovery policy gives it (#2659)", async () => {
  const work = { schemaVersion: 1, providerId: "codex", referenceId: "codex-work",
    credentialGeneration: "credential-v2-work" };
  const f = fixture(servesListings({ codex: { ...listed("codex", [["codex-work", "credential-v2-work"],
    ["codex-spare", "credential-v2-spare"]], { policy: { schemaVersion: 1, providerId: "codex", revision: 1,
    enabled: false, accounts: [{ profile: work, name: "Work" }] } }),
  names: [{ credentialGeneration: "credential-v2-work", name: "Office" }] } }));
  assert.equal(await runAccountsCommand(["list", "codex", "--json"], f.options), true);
  assert.deepEqual(JSON.parse(f.output[0]).providers[0].registeredAccounts.map(({ referenceId, name }) =>
    ({ referenceId, name })), [{ referenceId: "codex-work", name: "Office" }, { referenceId: "codex-spare", name: null }]);
});

test("list reports a backend that cannot list accounts instead of a partial list", async () => {
  const missing = fixture(() => { throw new BackendTransportError("backend_transport_capability_missing",
    { details: { capability: "account_recovery.v1" } }); });
  assert.equal(await runAccountsCommand(["list", "--json"], missing.options), false);
  const report = JSON.parse(missing.output.at(-1));
  assert.equal(report.kind, "dure.accounts.error");
  assert.equal(report.action, "list");
  assert.equal(report.error.capability, "account_recovery.v1");
  assert.equal(report.error.profileId, "vm");

  const human = fixture(() => { throw new BackendTransportError("backend_transport_capability_missing",
    { details: { capability: "account_recovery.v1" } }); });
  assert.equal(await runAccountsCommand(["list", "claude"], human.options), false);
  assert.deepEqual(human.output, []);
  assert.match(human.errors[0], /^Could not list accounts on backend vm: /u);

  for (const result of [{}, { schemaVersion: 1, profiles: [{ providerId: "codex" }] }]) {
    const invalid = fixture(() => ({ result }));
    assert.equal(await runAccountsCommand(["list", "claude"], invalid.options), false);
    assert.deepEqual(invalid.output, []);
    assert.match(invalid.errors[0], /invalid account list/u);
  }
});

test("remove asks the backend to sign an Antigravity account out and delete it with its sign-in", async () => {
  const f = fixture(({ body }) => ({ result: { schemaVersion: 1,
    removed: { providerId: body.providerId, accountId: body.accountId, signedOut: true } } }));
  assert.equal(await runAccountsCommand(["remove", "antigravity", "--account", "antigravity-work",
    "--backend", "vm"], f.options), true);
  assert.deepEqual(f.requests.map(({ request }) => request), [{
    operation: "provider_credential_profile.remove",
    requiredCapabilities: [SIGN_IN_CAPABILITY],
    body: { schemaVersion: 1, providerId: "antigravity", accountId: "antigravity-work" },
  }]);
  // The provider's sign-out may take longer than an ordinary request.
  assert.equal(f.requests[0].transportOptions.deadlineMs, 60_000);
  assert.deepEqual(f.output, [
    "Signed antigravity account antigravity-work out on backend vm and removed it with its sign-in.",
  ]);

  const unsigned = fixture(({ body }) => ({ result: { schemaVersion: 1,
    removed: { providerId: body.providerId, accountId: body.accountId, signedOut: null } } }));
  assert.equal(await runAccountsCommand(["remove", "antigravity", "--account", "acc-agy", "--json"],
    unsigned.options), true);
  assert.deepEqual(JSON.parse(unsigned.output[0]), { schemaVersion: 1, kind: "dure.accounts.remove",
    complete: true, backend: "vm", providerId: "antigravity", accountId: "acc-agy", signedOut: null });
});

test("remove says why the backend refused it", async () => {
  const refusal = (reasonCode) => new BackendTransportError("backend_transport_remote_error",
    { details: { code: "provider_credential_profile_request_invalid", reasonCode } });
  const missing = fixture(() => { throw refusal("provider_account_not_found"); });
  assert.equal(await runAccountsCommand(["remove", "antigravity", "--account", "antigravity-gone"],
    missing.options), false);
  assert.deepEqual(missing.errors, ["Backend vm has no antigravity account antigravity-gone. " +
    "dure accounts list antigravity --backend vm shows its accounts."]);

  const codex = fixture(() => { throw refusal("provider_account_remove_unsupported"); });
  assert.equal(await runAccountsCommand(["remove", "codex", "--account", "codex-work"], codex.options), false);
  assert.match(codex.errors[0], /^dure accounts remove removes only antigravity accounts/u);
  assert.ok(codex.errors[0].endsWith("dure accounts forget codex --account codex-work --backend vm " +
    "forgets it on the backend and keeps its folder and sign-in."), codex.errors[0]);

  const older = fixture(() => { throw new BackendTransportError("backend_transport_remote_error",
    { details: { code: "backend_operation_unsupported" } }); });
  assert.equal(await runAccountsCommand(["remove", "antigravity", "--account", "antigravity-work"],
    older.options), false);
  assert.deepEqual(older.errors, ["Backend vm predates dure accounts remove. Update Dure on that host, then run `dure backend activate` there (its agents keep running, and Chats keep their turn and the commands they started)."]);

  assert.throws(() => parseAccountsCommand(["remove", "antigravity"]), { message: ACCOUNTS_HELP });
});

/** A backend that keeps registrations as `registered` lists them, and forgets
 * one ID per request. */
const forgets = (registered) => ({ body }) => {
  const known = registered.delete(`${body.providerId}/${body.referenceId}`);
  return { result: { schemaVersion: 1, forgotten: { providerId: body.providerId,
    referenceId: body.referenceId, registered: known } } };
};

test("Windows can list and forget an existing local account", async () => {
  const list = fixture(servesListings({ codex: listed("codex", [["codex-work", "credential-v2-work"]]) }),
    "local", undefined, "local");
  assert.equal(await runAccountsCommand(["list", "codex", "--json"], { ...list.options, platform: "win32" }), true);
  assert.equal(JSON.parse(list.output[0]).providers[0].registeredAccounts[0].referenceId, "codex-work");
  const forget = fixture(forgets(new Set(["codex/codex-work"])), "local", undefined, "local");
  assert.equal(await runAccountsCommand(["forget", "codex", "--account", "codex-work", "--json"],
    { ...forget.options, platform: "win32" }), true);
  assert.equal(JSON.parse(forget.output[0]).registered, true);
});

test("forget asks the backend to forget one account ID, and forgetting it again forgets nothing", async () => {
  const f = fixture(forgets(new Set(["claude/acc-work"])));
  const args = ["forget", "claude", "--account", "acc-work", "--backend", "vm"];
  assert.equal(await runAccountsCommand(args, f.options), true);
  assert.equal(await runAccountsCommand(args, f.options), true);
  assert.deepEqual(f.requests.map(({ request }) => request), Array(2).fill({
    operation: "provider_credential_profile.forget",
    requiredCapabilities: ["provider_credential_profile.forget.v1"],
    body: { schemaVersion: 1, providerId: "claude", referenceId: "acc-work" },
  }));
  assert.deepEqual(f.requests[0].transportOptions, { deadlineMs: 5000 });
  assert.deepEqual(f.output, [
    "Forgot claude account ID acc-work on backend vm: new agents, switches and recovery no longer take " +
      "this ID. Its folder and sign-in stay there, and agents already on it keep running. A Dure app on that " +
      "computer that still lists the account registers it again when it next starts, so remove it there.",
    "Backend vm has no claude account acc-work registered, so nothing was forgotten.",
  ]);
  assert.deepEqual(f.errors, []);

  const json = fixture(forgets(new Set(["codex/codex-work"])));
  for (let run = 0; run < 2; run += 1) {
    assert.equal(await runAccountsCommand(["forget", "codex", "--account", "codex-work", "--json"],
      json.options), true);
  }
  assert.deepEqual(json.output.map((text) => JSON.parse(text)), [true, false].map((registered) =>
    ({ schemaVersion: 1, kind: "dure.accounts.forget", complete: true, backend: "vm",
      providerId: "codex", accountId: "codex-work", registered })));
});

test("forget on a backend that predates it says so and sends nothing", async () => {
  const f = fixture(forgets(new Set()), "old",
    ["account_recovery.v1", LOGIN_OBSERVATION_CAPABILITY, SIGN_IN_CAPABILITY]);
  assert.equal(await runAccountsCommand(["forget", "claude", "--account", "acc-work"], f.options), false);
  assert.deepEqual(f.requests, []);
  assert.deepEqual(f.errors, ["Backend old predates dure accounts forget. Update Dure on that host, then " +
    "run `dure backend activate` there (its agents keep running, and Chats keep their turn and the " +
    "commands they started)."]);

  const json = fixture(forgets(new Set()), "old", []);
  assert.equal(await runAccountsCommand(["forget", "claude", "--account", "acc-work", "--json"],
    json.options), false);
  const report = JSON.parse(json.output[0]);
  assert.equal(report.kind, "dure.accounts.error");
  assert.equal(report.action, "forget");
  assert.equal(report.error.code, "backend_capability_unsupported");
  assert.equal(report.error.details.capability, "provider_credential_profile.forget.v1");
  assert.match(report.error.guidance, /^Backend old predates dure accounts forget\./u);
});

test("forget refuses an answer about another account instead of reporting it", async () => {
  for (const result of [{}, { schemaVersion: 1, forgotten: { providerId: "claude", referenceId: "acc-other",
    registered: true } }, { schemaVersion: 1, forgotten: { providerId: "codex", referenceId: "acc-work",
    registered: true } }, { schemaVersion: 1, forgotten: { providerId: "claude", referenceId: "acc-work" } },
  { schemaVersion: 2, forgotten: { providerId: "claude", referenceId: "acc-work", registered: true } }]) {
    const f = fixture(() => ({ result }));
    assert.equal(await runAccountsCommand(["forget", "claude", "--account", "acc-work"], f.options), false);
    assert.deepEqual(f.output, []);
    assert.deepEqual(f.errors, ["Could not forget claude account acc-work: The backend returned an " +
      "invalid answer to forgetting an account."], JSON.stringify(result));
  }
  const json = fixture(() => ({ result: {} }));
  assert.equal(await runAccountsCommand(["forget", "claude", "--account", "acc-work", "--json"],
    json.options), false);
  assert.equal(JSON.parse(json.output[0]).error.code, "backend_transport_malformed_response");
});

test("forget takes one provider and one account ID", () => {
  assert.deepEqual(parseAccountsCommand(["forget", "claude", "--account", "acc-work", "--backend", "vm", "--json"]),
    { action: "forget", providerId: "claude", accountId: "acc-work", backend: "vm", json: true });
  assert.deepEqual(parseAccountsCommand(["forget", "codex", "--account", "codex-work"]),
    { action: "forget", providerId: "codex", accountId: "codex-work", backend: undefined, json: false });
  for (const args of [["forget"], ["forget", "claude"], ["forget", "--account", "acc-work"],
    ["forget", "claude", "--account", "../acc-work"],
    ["forget", "claude", "--account", "a", "--account", "b"], ["forget", "claude", "--dir", "claude-work"],
    ["forget", "claude", "codex", "--account", "acc-work"]]) {
    assert.throws(() => parseAccountsCommand(args), { message: ACCOUNTS_HELP }, args.join(" "));
  }
  assert.throws(() => parseAccountsCommand(["forget", "claude", "--account"]), { message: "--account needs an account ID." });
  assert.deepEqual(parseAccountsCommand(["forget", "claude", "--help"]), { action: "help" });
});

const usageCapability = "account_usage.by_agent.v1";
const compareCapability = "account_usage.by_agent.compare.v1";
const modelCapabilities = [usageCapability, compareCapability, "account_usage.by_agent.models.v1"];
const sample = { providerId: "claude", accountId: "work", agentId: "worker", agentName: "Worker",
  calls: 2, input: 12345, cached: 1000000, cacheWrite: 88, output: 12, firstAtMs: NOW - 1000,
  lastAtMs: NOW, uncertain: false };
const usageFixture = (rows, complete = true) => fixture(() => ({ result: { schemaVersion: 1,
  fromMs: NOW - 24 * 60 * MINUTE, toMs: NOW, complete, resumable: false, rows } }), "vm", [usageCapability]);

test("usage requests a bounded backend window and sorts each login by tokens", async () => {
  const f = usageFixture([{ ...sample, agentName: null, agentId: null, uncertain: true, cached: 0 }, sample,
    { ...sample, providerId: "codex", accountId: "default", cacheWrite: null }], false);
  assert.equal(await runAccountsCommand(["usage", "--backend", "vm"], f.options), true);
  assert.deepEqual(f.routes, [{ backend: "vm", backendSpecified: true }]);
  assert.deepEqual(f.requests.map(({ request }) => request), [{ operation: "account_usage.by_agent",
    requiredCapabilities: [usageCapability], body: { schemaVersion: 1, hours: 24 } }]);
  assert.match(f.output[0], /claude.*work[\s\S]+AGENT\s+CALLS\s+INPUT\s+CACHED\s+OUTPUT[\s\S]+Worker\s+2\s+12\.3K\s+1M\s+12[\s\S]+Unknown agent[\s\S]+codex.*default/u);
  assert.match(f.output[0], /Some logs could not be read completely\./u);
  assert.match(f.output[0], /Not counted: deleted logs and work on other computers\.$/u);
  assert.doesNotMatch(f.output[0], /%/u);
  for (const hours of ["0", "-1", "1.5", "721", "1e2"]) {
    assert.throws(() => parseAccountsCommand(["usage", "--hours", hours]));
  }
});

test("usage JSON includes only exact usage fields and honors provider and account", async () => {
  const f = usageFixture([{ ...sample, content: "private message", directory: "/home/example" }]);
  assert.equal(await runAccountsCommand(["usage", "claude", "--hours", "720", "--account", "work", "--json"], f.options), true);
  assert.deepEqual(f.requests[0].request.body, { schemaVersion: 1, providerId: "claude", accountId: "work", hours: 720 });
  assert.deepEqual(JSON.parse(f.output[0]), { schemaVersion: 1, kind: "dure.accounts.usage", backend: "vm",
    fromMs: NOW - 24 * 60 * MINUTE, toMs: NOW, complete: true, resumable: false, rows: [sample] });
});

test("usage distinguishes old backends, an unknown account and an empty span", async () => {
  const old = fixture(succeeds);
  assert.equal(await runAccountsCommand(["usage"], old.options), false);
  assert.deepEqual(old.requests, []);
  assert.match(old.errors[0], /predates dure accounts usage/u);
  const stale = fixture(() => { throw new BackendTransportError("backend_transport_capability_missing"); }, "vm", [usageCapability]);
  assert.equal(await runAccountsCommand(["usage"], stale.options), false);
  assert.match(stale.errors[0], /predates dure accounts usage/u);
  const missing = fixture(() => { throw remoteError("provider_account_not_found"); }, "vm", [usageCapability]);
  assert.equal(await runAccountsCommand(["usage", "--account", "gone"], missing.options), false);
  assert.match(missing.errors[0], /no account.*gone/iu);
  const empty = usageFixture([]);
  assert.equal(await runAccountsCommand(["usage"], empty.options), true);
  assert.match(empty.output[0], /No usage/u);
});

const unknownActivity = (agent) => ({ ...agent, running: null, latestTurnAtMs: null, latestTurnAgeMs: null, model: null });
const supersededActivity = (agent) => ({ ...agent, running: false, latestTurnAtMs: null, latestTurnAgeMs: null, model: null });

test("recovery get distinguishes a superseded agent from its namesake on another login", async () => {
  const current = { agentId: "current", name: "Anne" };
  const old = { agentId: "old", name: "Anne", supersededBy: current };
  const unreachable = { agentId: "unreachable", name: "Bob" };
  const f = fixture(servesListings({ codex: { ...listed("codex", [["work", "a"], ["home", "b"]]),
    agents: { work: [old, unreachable], home: [current] } } }));
  assert.equal(await runRecoveryCommand(["get", "codex"], f.options), true);
  assert.match(f.output[0], /Anne \(superseded by Anne \[current\]\), Bob/u);
  assert.match(f.output[0], /Agents: Anne$/mu);
  assert.equal(await runRecoveryCommand(["get", "codex", "--json"], f.options), true);
  const accounts = JSON.parse(f.output[1]).registeredAccounts;
  assert.deepEqual(accounts.find((a) => a.referenceId === "work").agents, [old, unreachable]);
  assert.deepEqual(accounts.find((a) => a.referenceId === "home").agents, [current]);
  assert.equal(f.requests.length, 2);
});

test("list marks a superseded agent not running, omits the holder's turn, and excludes it from --running", async () => {
  const current = { agentId: "current", name: "Anne" };
  const old = { agentId: "old", name: "Anne", supersededBy: current };
  const unreachable = { agentId: "unreachable", name: "Bob" };
  const f = activityFixture({ codex: { ...listed("codex", [["work", "a"], ["home", "b"]]),
    cloudAgentIds: [], agents: { work: [old, unreachable], home: [current] } } },
  [{ id: "current", health: "healthy" }, { id: "unreachable", health: "stale_transport" }],
  [turn("current", 5, "gpt-5"), turn("old", 5, "gpt-5"), turn("unreachable", 20)]);
  assert.equal(await runAccountsCommand(["list", "codex"], f.options), true);
  assert.match(f.output[0], /Agents: Bob \(unknown, 20m ago\), Anne \(superseded by Anne \[current\]\)/u);
  assert.match(f.output[0], /Agents: Anne \(running, 5m ago, gpt-5\)$/mu);
  assert.equal(await runAccountsCommand(["list", "codex", "--json"], f.options), true);
  const accounts = JSON.parse(f.output[1]).providers[0].registeredAccounts;
  assert.deepEqual(accounts.find((a) => a.referenceId === "work").agents, [
    { ...unreachable, running: null, latestTurnAtMs: NOW - 20 * MINUTE, latestTurnAgeMs: 20 * MINUTE, model: null },
    supersededActivity(old),
  ]);
  assert.deepEqual(accounts.find((a) => a.referenceId === "home").agents, [
    { ...current, running: true, latestTurnAtMs: NOW - 5 * MINUTE, latestTurnAgeMs: 5 * MINUTE, model: "gpt-5" },
  ]);
  assert.ok(!turnBatches(f).flat().includes("old"));
  assert.equal(await runAccountsCommand(["list", "codex", "--running", "--json"], f.options), true);
  const runningAccounts = JSON.parse(f.output[2]).providers[0].registeredAccounts;
  assert.deepEqual(runningAccounts.find((a) => a.referenceId === "work").agents, []);
  assert.deepEqual(runningAccounts.find((a) => a.referenceId === "home").agents.map(({ agentId }) => agentId), ["current"]);
});

test("list names current agents across aliases without another request on an older backend", async () => {
  const agents = ["Anne", "Bob", "Cal", "Dee", "Eli"].map((name, i) => ({ agentId: "a" + i, name }));
  const f = fixture(servesListings({ codex: { ...listed("codex", [["work", "same"], ["alias", "same"]]),
    agents: { alias: agents } } }));
  assert.equal(await runAccountsCommand(["list", "codex"], f.options), true);
  assert.equal(f.requests.length, 1);
  assert.ok(f.output[0].includes("Anne (unknown, last turn unknown), Bob (unknown, last turn unknown), Cal (unknown, last turn unknown) and 2 more"));
  assert.equal(await runAccountsCommand(["list", "codex", "--json"], f.options), true);
  assert.deepEqual(JSON.parse(f.output[1]).providers[0].registeredAccounts[0].agents, agents.map(unknownActivity));
});

const agent = (agentId) => ({ agentId, name: agentId.toUpperCase() });
const turn = (agentId, minutes, model = null) => ({ agentId, selected: { model: "configured-only-model" },
  latestTurn: { atMs: NOW - minutes * MINUTE, model } });
const loginList = (groups, provider = "codex") => ({
  ...listed(provider, Object.keys(groups).map((id) => [id, "g-" + id])),
  cloudAgentIds: [],
  agents: Object.fromEntries(Object.entries(groups).map(([id, ids]) => [id, ids.map(agent)])),
});
const activityFixture = (listings, sessions, turns, overrides = {}) => fixture((request) => {
  const { operation } = request;
  if (overrides[operation]) return overrides[operation](request);
  if (operation === "provider_recovery.get") return servesListings(listings)(request);
  if (operation === "agent_runtime.turn_model.list") {
    const ids = new Set(request.body.agents.map(({ agentId }) => agentId));
    return { result: { schemaVersion: 1, agents: turns.filter(({ agentId }) => ids.has(agentId)) } };
  }
  const result = {
    "sessions.list": { complete: true, sessions: sessions.map(({ id, health, chatRuntime }) =>
      hmuxSession(id, { health, chatRuntime })) },
    "agent_runtime.native_session.list": { sessions: sessions.filter(({ chatRuntime }) => !chatRuntime).map(({ id, generation }) => ({
      sessionId: "session-" + id, agents: [{ agentId: id, workspaceId: "workspace-" + id, generation: hostGeneration(generation) }],
    })) },
    "agent_runtime.resting.list": { agents: [] },
  }[operation];
  assert.ok(result, operation);
  return { result: { schemaVersion: 1, ...result } };
}, "vm", ["account_recovery.v1", LOGIN_OBSERVATION_CAPABILITY, "sessions.list", "sessions.list.pagination_v1",
  "agent_runtime.native_session.list.v1", "agent_runtime.turn_model.list.v1", "agent_runtime.resting.list.v1",
  "agent_spawn.cloud.v1"]);

const listedAgents = (f) => JSON.parse(f.output.at(-1)).providers[0].registeredAccounts.flatMap((login) => login.agents);
const turnBatches = (f) => f.requests.filter(({ request }) => request.operation === "agent_runtime.turn_model.list")
  .map(({ request }) => request.body.agents.map(({ agentId }) => agentId));

test("list orders each login by live session and latest turn, preserving all earlier JSON fields and login order", async () => {
  const listings = { codex: loginList({ work: ["old", "lost", "idle", "missing", "live", "ended"], spare: [] }) };
  const f = activityFixture(listings, [
    { id: "lost", health: "stale_transport" }, { id: "ended", health: "exited" }, { id: "old", health: "exited" },
    { id: "missing", health: "unprobed" },
    { id: "idle", health: "healthy" }, { id: "live", health: "healthy" },
  ], [turn("old", 14 * 1440), turn("idle", 65), turn("ended", 1), turn("missing", 2),
    turn("live", 4, "gpt-5"), turn("lost", 3)]);
  assert.equal(await runAccountsCommand(["list", "codex", "--json"], f.options), true);
  const login = (id, agents) => ({ referenceId: id, aliasReferenceIds: [], credentialGeneration: "g-" + id,
    name: null, profileName: null, signedIn: null, usage: null, organization: null, agents, agentRan: null, recoveryListed: null });
  const expected = (id, running, minutes, model = null) => ({ ...agent(id), running,
    latestTurnAtMs: NOW - minutes * MINUTE, latestTurnAgeMs: minutes * MINUTE, model });
  assert.equal(f.output[0], JSON.stringify({ schemaVersion: 1, kind: "dure.accounts.list", backend: "vm",
    providers: [{ providerId: "codex", policy: null, loginsObserved: true, registeredAccounts: [
      login("work", [expected("live", true, 4, "gpt-5"), expected("idle", true, 65),
        expected("missing", null, 2), expected("lost", null, 3), expected("ended", false, 1), expected("old", false, 14 * 1440)]),
      login("spare", []),
    ] }] }));
  assert.equal(await runAccountsCommand(["list", "codex"], f.options), true);
  assert.match(f.output[1], /Agents: LIVE \(running, 4m ago, gpt-5\), IDLE \(running, 1h ago\), MISSING \(unknown, 2m ago\) and 3 more/u);
  assert.doesNotMatch(f.output[1], /configured-only-model/u);
});

test("list --running keeps logins and counts unknown agents only when it leaves them out", async () => {
  assert.match(ACCOUNTS_HELP, /list .*--running/u);
  assert.throws(() => parseAccountsCommand(["usage", "--running"]));
  for (const unknown of [[], ["missing", "stale"]]) {
    const f = activityFixture({ codex: loginList({ work: ["ended", ...unknown], spare: ["live"] }) }, [
      { id: "ended", health: "exited" }, { id: "stale", health: "healthy", generation: { terminalEpoch: "older" } },
      { id: "missing", health: "stale_transport" },
      { id: "live", health: "healthy", chatRuntime: { agentId: "live", interactionSessionId: "chat", timelineEpoch: "epoch",
        lifecycle: "running", activity: "working", attention: "none", turnCompletedSequence: "4",
        executionProfile: { kind: "credential_reference", reference_id: "spare", credential_generation: "g-spare" } } },
    ], [turn("ended", 4320)]);
    const args = ["list", "codex", "--running", "--backend", "vm"];
    assert.equal(await runAccountsCommand(args, f.options), true);
    assert.match(f.output[0], /LIVE \(running, last turn unknown\)/u);
    assert.doesNotMatch(f.output[0], /ENDED|STALE|MISSING/u);
    assert.equal(f.output[0].includes("couldn't tell"), unknown.length > 0);
    if (unknown.length) assert.match(f.output[0], /Left out 2 agents because Dure couldn't tell/u);
    assert.equal(await runAccountsCommand([...args, "--json"], f.options), true);
    assert.deepEqual(JSON.parse(f.output[1]).providers[0].registeredAccounts.map((login) => login.agents),
      [[], [{ ...unknownActivity(agent("live")), running: true }]]);
    assert.equal(await runAccountsCommand(["list", "codex"], f.options), true);
    assert.match(f.output[2], /ENDED \(not running, 3d ago\)/u);
  }
});

test("list counts running agents beyond the text limit and shares all reads across providers", async () => {
  const ids = ["a", "b", "c", "d", "e"];
  const f = activityFixture({ codex: loginList({ work: [...ids, "old"] }), claude: loginList({ other: ["f"] }, "claude") },
    [...ids, "f"].map((id) => ({ id, health: "healthy" })), []);
  assert.equal(await runAccountsCommand(["list"], f.options), true);
  assert.match(f.output[0], /and 3 more \(2 running\)/u);
  assert.match(f.output[0], /F \(running,/u);
  assert.equal(f.requests.length, 9);
  assert.deepEqual(turnBatches(f), [[...ids, "f"], ["old"]]);
  assert.equal(await runAccountsCommand(["list", "--running"], f.options), true);
  assert.match(f.output[1], /and 2 more \(2 running\)/u);
  assert.doesNotMatch(f.output[1], /couldn't tell/u);
  assert.deepEqual(turnBatches(f).slice(2), [[...ids, "f"]]);
});

test("list starts the census with login observation and skips turn reads for empty logins", async () => {
  for (const count of [0, 1, 500]) {
    const ids = Array.from({ length: count }, (_, i) => "a" + i);
    const f = activityFixture({ codex: loginList({ first: ids.slice(0, 1), second: ids.slice(1) }) },
      [{ id: "a0", health: "exited" }], ids.map((id, i) => turn(id, 20160 + i)));
    assert.equal(await runAccountsCommand(["list", "codex", "--json"], f.options), true);
    assert.deepEqual(f.requests.map(({ request }) => request.operation).sort(), [
      "agent_runtime.native_session.list", "agent_runtime.resting.list", ...(count ? ["agent_runtime.turn_model.list"] : []),
      "provider_recovery.get", "sessions.list",
    ]);
    const agents = JSON.parse(f.output[0]).providers[0].registeredAccounts.flatMap((login) => login.agents);
    assert.equal(agents.length, count);
    if (count) {
      assert.equal(f.requests.find(({ request }) => request.operation === "agent_runtime.turn_model.list").request.body.agents.length, count);
      assert.equal(agents.at(-1).latestTurnAtMs, NOW - (20160 + count - 1) * MINUTE);
    }
  }
});

test("list asks for the live group first and uses the same requests for 1 and 500 older agents", async () => {
  for (const count of [1, 500]) {
    const ids = Array.from({ length: count }, (_, index) => "old-" + index);
    const f = activityFixture({ codex: loginList({ work: [...ids, "live"] }) }, [{ id: "live", health: "healthy" }],
      ids.map((id) => turn(id, 20160)));
    assert.equal(await runAccountsCommand(["list", "codex", "--json"], f.options), true);
    assert.equal(f.requests.length, 6);
    assert.deepEqual(turnBatches(f), [["live"], ids]);
    assert.equal(listedAgents(f).filter((entry) => entry.running === false).length, count);
  }
});

test("a complete census rules out other agents only when each possible live row can be attributed", async () => {
  const listings = { codex: loginList({ work: ["old", "lost", "live", "ended"] }) };
  const sessions = [{ id: "live", health: "healthy" }, { id: "lost", health: "stale_transport" },
    { id: "ended", health: "exited" }];
  for (const binding of ["lost", null, "nobody"]) {
    const f = activityFixture(listings, sessions, [], {
      "agent_runtime.native_session.list": ({ body }) => ({ result: { sessions: body.sessionIds.flatMap((sessionId) => {
        const id = sessionId.slice("session-".length);
        if (id === "lost" && binding === null) return [];
        return [{ sessionId, agents: id === "lost" && binding === "nobody" ? []
          : [{ agentId: id, workspaceId: "workspace-" + id, generation: hostGeneration() }] }];
      }) } }),
    });
    assert.equal(await runAccountsCommand(["list", "codex", "--json"], f.options), true);
    assert.ok(f.requests.find(({ request }) => request.operation === "agent_runtime.native_session.list")
      .request.body.sessionIds.includes("session-lost"));
    assert.deepEqual(Object.fromEntries(listedAgents(f).map(({ agentId, running }) => [agentId, running])),
      { live: true, ended: false, lost: binding === "nobody" ? false : null, old: binding === null ? null : false });
  }
});

test("an unfinished census cannot rule out a live session, but a resting agent has stopped", async () => {
  const f = activityFixture({ codex: loginList({ work: ["old", "rest"] }) }, [], [], {
    "sessions.list": ({ body }) => {
      if (body.page) throw new BackendTransportError("backend_transport_timeout");
      return { result: { schemaVersion: 1, complete: true, sessions: [hmuxSession("a", { health: "exited" })],
        truncation: { items: true, omittedCount: 1 } } };
    },
    "agent_runtime.resting.list": () => ({ result: { agents: [{ agentId: "rest", restingSinceMs: NOW - MINUTE }] } }),
  });
  assert.equal(await runAccountsCommand(["list", "codex", "--json"], f.options), true);
  assert.deepEqual(listedAgents(f).map(({ agentId, running }) => [agentId, running]), [["old", null], ["rest", false]]);
});

test("a backend covers its own Host over SSH, but neither other Hosts nor a provider's cloud", async () => {
  const codex = { ...loginList({ work: ["cloud", "here", "away", "legacy"] }), cloudAgentIds: ["cloud"] };
  const f = activityFixture({ codex }, [], []);
  const resolve = f.options.resolveBackend;
  f.options.resolveBackend = async (selection) => {
    const backend = await resolve(selection);
    backend.profile.transport.kind = "ssh";
    return backend;
  };
  const remote = (id, backendProfileId) => ({ id, runtimeBinding: { source: "ssh", hostId: "vm", backendProfileId } });
  f.options.loadRegistry = () => ({ agents: [remote("here", "vm"), remote("away", "another"), remote("legacy")] });
  assert.equal(await runAccountsCommand(["list", "codex", "--json"], f.options), true);
  assert.deepEqual(Object.fromEntries(listedAgents(f).map(({ agentId, running }) => [agentId, running])),
    { cloud: null, here: false, away: null, legacy: null });
  delete codex.cloudAgentIds;
  assert.equal(await runAccountsCommand(["list", "codex", "--json"], f.options), true);
  assert.equal(listedAgents(f).find(({ agentId }) => agentId === "cloud").running, null);
  codex.cloudAgentIds = [null];
  assert.equal(await runAccountsCommand(["list", "codex", "--json"], f.options), true);
  assert.equal(listedAgents(f).find(({ agentId }) => agentId === "cloud").running, null);
});

test("--running counts an unknown agent once across login aliases and separate logins", async () => {
  const codex = loginList({ work: ["lost"], alias: ["lost"], other: ["lost"] });
  codex.profiles[1].credentialGeneration = codex.profiles[0].credentialGeneration;
  const f = activityFixture({ codex }, [{ id: "lost", health: "stale_transport" }], []);
  assert.equal(await runAccountsCommand(["list", "codex", "--running"], f.options), true);
  assert.match(f.output[0], /Left out 1 agent because Dure couldn't tell/u);
  assert.deepEqual(turnBatches(f), []);
});

const later = (ms, value) => new Promise((resolve) => { setTimeout(() => resolve(value), ms); });

test("the live batch does not wait for the independent resting list", async () => {
  vi.useFakeTimers();
  try {
    const f = activityFixture({ codex: loginList({ work: ["live", "rest"] }) }, [{ id: "live", health: "healthy" }], [], {
      "agent_runtime.resting.list": () => later(2200, { result: { agents: [{ agentId: "rest", restingSinceMs: NOW }] } }),
      "agent_runtime.turn_model.list": ({ body }) => later(2000, { result: { agents: body.agents.map(({ agentId }) => turn(agentId, 1)) } }),
    });
    const pending = runAccountsCommand(["list", "codex"], f.options);
    await vi.advanceTimersByTimeAsync(2000);
    assert.deepEqual(turnBatches(f), [["live"], ["rest"]]);
    await vi.advanceTimersByTimeAsync(200);
    assert.equal(await pending, true);
    assert.match(f.output[0], /LIVE \(running, 1m ago\), REST \(not running, 1m ago\)/u);
  } finally {
    vi.useRealTimers();
  }
});

test("a late second turn read keeps live results and suggests retrying only in text", async () => {
  vi.useFakeTimers();
  try {
    for (const json of [false, true]) {
      const f = activityFixture({ codex: loginList({ work: ["old", "live"] }) }, [{ id: "live", health: "healthy" }], [], {
        "agent_runtime.turn_model.list": ({ body }) => body.agents[0].agentId === "live"
          ? later(2900, { result: { agents: [turn("live", 2, "gpt-5")] } }) : new Promise(() => {}),
      });
      const pending = runAccountsCommand(["list", "codex", ...(json ? ["--json"] : [])], f.options);
      await vi.advanceTimersByTimeAsync(3000);
      assert.deepEqual(turnBatches(f), [["live"], ["old"]]);
      assert.equal(await pending, true);
      if (json) {
        assert.deepEqual(listedAgents(f).map(({ running, model }) => [running, model]), [[true, "gpt-5"], [false, null]]);
      } else {
        assert.match(f.output[0], /LIVE \(running, 2m ago, gpt-5\), OLD \(not running, last turn unknown\)/u);
        assert.match(f.output[0], /^Some turn times and models are missing\. Running the command again usually shows them\.$/mu);
      }
    }
  } finally {
    vi.useRealTimers();
  }
});

test("slow login, resting and session reads overlap and leave a full budget for both slow turn batches", async () => {
  vi.useFakeTimers();
  try {
    const codex = loginList({ work: ["old", "live"] });
    const f = activityFixture({ codex }, [{ id: "live", health: "healthy" }], [], {
      "provider_recovery.get": () => later(2400, { result: codex }),
      "agent_runtime.resting.list": () => later(2400, { result: { agents: [] } }),
      "sessions.list": () => later(2400, { result: { schemaVersion: 1, complete: true, sessions: [hmuxSession("live")] } }),
      "agent_runtime.turn_model.list": ({ body }) => later(2900,
        { result: { agents: body.agents.map(({ agentId }) => turn(agentId, 4, "gpt-5")) } }),
    });
    const pending = runAccountsCommand(["list", "codex"], f.options);
    await vi.advanceTimersByTimeAsync(2400);
    assert.deepEqual(turnBatches(f), [["live"], ["old"]]);
    await vi.advanceTimersByTimeAsync(2900);
    assert.equal(await pending, true);
    assert.match(f.output[0], /LIVE \(running, 4m ago, gpt-5\), OLD \(not running, 4m ago, gpt-5\)/u);
    assert.doesNotMatch(f.output[0], /missing|again/u);
  } finally {
    vi.useRealTimers();
  }
});

test("a transport timeout on older records warns once, but missing or unreadable models do not", async () => {
  for (const code of ["backend_transport_timeout", "backend_transport_malformed_response"]) {
    const f = activityFixture({ codex: loginList({ work: ["live", "old"] }) }, [{ id: "live", health: "healthy" }], [], {
      "agent_runtime.turn_model.list": ({ body }) => {
        if (body.agents[0].agentId === "live") return { result: { agents: [] } };
        throw new BackendTransportError(code);
      },
    });
    assert.equal(await runAccountsCommand(["list", "codex"], f.options), true);
    assert.equal(f.output[0].split("\n").filter((line) => line.includes("usually shows")).length,
      code === "backend_transport_timeout" ? 1 : 0);
  }
});

test("when both turn requests time out, liveness survives and the two reads cost one deadline", async () => {
  vi.useFakeTimers();
  try {
    const f = activityFixture({ codex: loginList({ work: ["live", "old"] }) }, [{ id: "live", health: "healthy" }], [], {
      "agent_runtime.turn_model.list": () => later(3500, { result: { agents: [] } }),
    });
    const pending = runAccountsCommand(["list", "codex"], f.options);
    await vi.advanceTimersByTimeAsync(3000);
    assert.deepEqual(turnBatches(f), [["live"], ["old"]]);
    assert.equal(await pending, true);
    assert.match(f.output[0], /LIVE \(running, last turn unknown\), OLD \(not running, last turn unknown\)/u);
    assert.match(f.output[0], /Running the command again/u);
  } finally {
    vi.useRealTimers();
  }
});

test("list finds a live agent beyond retained sessions and passes the Host conversation to the turn reader", async () => {
  const old = hmuxSession("a", { health: "exited" });
  const f = activityFixture({ codex: loginList({ work: ["b"] }) }, [{ id: "b", health: "healthy" }], [turn("b", 1)], {
    "sessions.list": ({ body }) => ({ result: { schemaVersion: 1, complete: true, ...(body.page
      ? { sessions: [old, hmuxSession("b")] }
      : { sessions: [old], truncation: { items: true, omittedCount: 1 } }) } }),
  });
  assert.equal(await runAccountsCommand(["list", "codex", "--running"], f.options), true);
  assert.match(f.output[0], /B \(running, 1m ago\)/u);
  assert.deepEqual(f.requests.find(({ request }) => request.operation === "agent_runtime.turn_model.list").request.body.agents,
    [{ agentId: "b", running: { sessionId: "session-b", conversationId: "conversation-1" } }]);
});

test("an unreadable model cannot inject terminal controls into agent names", async () => {
  const f = activityFixture({ codex: loginList({ work: ["one"] }) }, [], [turn("one", 1, "model\u001b[2J")]);
  assert.equal(await runAccountsCommand(["list", "codex"], f.options), true);
  assert.match(f.output[0], /ONE \(not running, 1m ago\)/u);
  assert.doesNotMatch(f.output[0], /\u001b/u);
  assert.equal(await runAccountsCommand(["list", "codex", "--json"], f.options), true);
  assert.equal(JSON.parse(f.output[1]).providers[0].registeredAccounts[0].agents[0].model, null);
});

test("unreadable answers and a backend that never finishes the optional reads still give the account list", async () => {
  vi.useFakeTimers();
  try {
    for (const read of [() => ({ result: {} }), () => new Promise(() => {})]) {
      const f = activityFixture({ codex: loginList({ work: ["one"] }) }, [], [],
        { "sessions.list": read, "agent_runtime.turn_model.list": read });
      const listed = runAccountsCommand(["list", "codex", "--json"], f.options);
      await vi.advanceTimersByTimeAsync(5500);
      assert.equal(await listed, true);
      assert.deepEqual(JSON.parse(f.output[0]).providers[0].registeredAccounts[0].agents, [unknownActivity(agent("one"))]);
      assert.deepEqual(f.errors, []);
    }
    const f = activityFixture({ codex: loginList({ work: ["one"] }) }, [{ id: "one", health: "healthy" }], [],
      { "agent_runtime.turn_model.list": () => new Promise(() => {}) });
    const pending = runAccountsCommand(["list", "codex"], f.options);
    await vi.advanceTimersByTimeAsync(3000);
    assert.equal(await pending, true);
    assert.match(f.output[0], /ONE \(running, last turn unknown\)/u);
  } finally {
    vi.useRealTimers();
  }
});

test("the local backend advertises the capability usage requests", async () => {
  const { CONTROL_PLANE_CAPABILITIES } = await import("../cli/lib/control-plane-contract.mjs");
  const f = fixture(() => ({ result: { schemaVersion: 1, fromMs: 1, toMs: NOW, rows: [], agents: [], complete: true } }),
    "local", CONTROL_PLANE_CAPABILITIES);
  assert.equal(await runAccountsCommand(["usage", "codex"], f.options), true);
  assert.deepEqual(f.requests[0].request.requiredCapabilities, modelCapabilities);
});

test("usage rejects figures for a different login without repeating the offending data", async () => {
  const f = usageFixture([{ ...sample, accountId: "another", content: "private message", agentName: "/home/example" }]);
  assert.equal(await runAccountsCommand(["usage", "--account", "work", "--json"], f.options), false);
  assert.equal(JSON.parse(f.output[0]).error.code, "backend_transport_malformed_response");
  assert.doesNotMatch(f.output[0], /another|private message|home/u);
});

test("usage distinguishes unreadable logs from no calls and explains account omissions", async () => {
  const unreadable = usageFixture([], false);
  assert.equal(await runAccountsCommand(["usage"], unreadable.options), true);
  assert.equal(unreadable.output[0], "Usage could not be read completely. Try a shorter span with --hours N or one provider at a time.\nNot counted: deleted logs and work on other computers.");
  const f = fixture(() => ({ result: { schemaVersion: 1, rows: [sample], complete: true, fromMs: NOW - MINUTE, toMs: NOW,
    unknownAccountCalls: 15 } }), "vm", [usageCapability]);
  await runAccountsCommand(["usage", "--account", "work"], f.options);
  assert.match(f.output[0], /15 calls.*unknown login/iu);
  await runAccountsCommand(["usage", "--account", "work", "--json"], f.options);
  assert.equal(JSON.parse(f.output[1]).unknownAccountCalls, 15);
  assert.match(ACCOUNTS_HELP, /\/clear[\s\S]*removed[\s\S]*Unknown agent/u);
  assert.match(ACCOUNTS_HELP, /--account[\s\S]*unknown login/u);
});

test("account names with slash and wide characters survive both tables, control characters do not", async () => {
  const names = ["한글/검토", "Repo\\Lead", "bad\u001b"];
  const list = fixture(servesListings({ codex: { ...listed("codex", [["work", "g"]]), agents: { work: names.map((name, i) => ({ agentId: "a" + i, name })) } } }));
  await runAccountsCommand(["list", "codex", "--json"], list.options);
  assert.deepEqual(JSON.parse(list.output[0]).providers[0].registeredAccounts[0].agents,
    [{ agentId: "a0", name: names[0] }, { agentId: "a1", name: names[1] }, { agentId: "a2", name: "a2" }].map(unknownActivity));
  const usage = usageFixture([{...sample, agentName: names[0]}, {...sample,agentName:"Lead", agentId:"lead"}]);
  assert.equal(await runAccountsCommand(["usage"], usage.options), true);
  assert.match(usage.output[0], /한글\/검토 {6}2.*\nLead {11}2/u);
  const bad = usageFixture([{...sample, agentName: names[2]}]);
  assert.equal(await runAccountsCommand(["usage"], bad.options), false);
});

test("list keeps two agents with the same name and excludes private fields", async () => {
  const agents = [{ agentId: "one", name: "Anne" }, { agentId: "two", name: "Anne" }];
  const f = fixture(servesListings({ codex: { ...listed("codex", [["work", "g"]]),
    agents: { work: agents.map((a) => ({ ...a, secret: "hidden" })) } } }));
  await runAccountsCommand(["list", "codex", "--json"], f.options);
  const login = JSON.parse(f.output[0]).providers[0].registeredAccounts[0];
  assert.deepEqual(login.agents, agents.map(unknownActivity));
  assert.ok(!("agentNames" in login));
});

function progressingUsage(replies) {
  let clock = NOW;
  const f = fixture(() => {
    clock += 4000;
    return { result: { schemaVersion: 1, fromMs: clock - 24 * 60 * MINUTE, toMs: clock,
      complete: false, resumable: true, rows: [], ...(replies.shift() ?? {}) } };
  }, "vm", [usageCapability]);
  f.options.now = () => clock;
  f.options.sleep = async (ms) => { clock += ms; };
  return f;
}

test("usage retries resumable snapshots, prints only the final figures and keeps the selection", async () => {
  const f = progressingUsage([{}, { rows: [sample] }, { rows: [{ ...sample, calls: 17 }], complete: true, resumable: false }]);
  await runAccountsCommand(["usage", "claude", "--account", "work", "--backend", "vm", "--json"], f.options);
  assert.equal(f.requests.length, 3);
  assert.deepEqual(f.requests[0].request, f.requests[2].request);
  assert.equal(f.output.length, 1);
  const result = JSON.parse(f.output[0]);
  assert.equal(result.complete, true);
  assert.equal(result.resumable, false);
  assert.equal(result.rows[0].calls, 17);
});

test("usage stops after about thirty seconds and keeps the last figures through a busy reply", async () => {
  for (const rows of [[], [sample]]) {
    const f = progressingUsage([{ rows }]);
    await runAccountsCommand(["usage"], f.options);
    assert.ok(f.requests.length >= 7 && f.requests.length <= 8);
    assert.doesNotMatch(f.output[0], /No usage found/u);
    assert.match(f.output[0], rows.length ? /Worker[\s\S]*Some logs could not be read completely/u
      : /Usage could not be read completely. Try again/u);
  }
  const stopped = progressingUsage([{ resumable: false }]);
  await runAccountsCommand(["usage"], stopped.options);
  assert.equal(stopped.requests.length, 1);
  assert.doesNotMatch(stopped.output[0], /No usage found/u);
});

test("usage bounds the last transport request and preserves a partial snapshot on timeout", async () => {
  let now = NOW;
  const f = fixture(() => {
    if (now > NOW) throw new BackendTransportError("backend_transport_timeout");
    now += 24_000;
    return { result: { schemaVersion: 1, fromMs: NOW - MINUTE, toMs: NOW,
      rows: [sample], complete: false, resumable: true } };
  }, "vm", [usageCapability]);
  f.options.now = () => now;
  f.options.sleep = async (ms) => { now += ms; };
  f.options.resolveBackend = async () => ({ profile: { id: "vm", expected: { capabilities: [usageCapability] } },
    transportOptions: { deadlineMs: 60_000 } });
  assert.equal(await runAccountsCommand(["usage", "--json"], f.options), true);
  assert.ok(f.requests[1].transportOptions.deadlineMs <= 6000);
  const result = JSON.parse(f.output[0]);
  assert.equal(result.complete, false);
  assert.equal(result.resumable, true);
  assert.deepEqual(result.rows, [sample]);
});

function filteredUsage(unknownAccountCalls, rows) {
  return fixture(() => ({ result: { schemaVersion: 1, rows, complete: true, resumable: false,
    fromMs: NOW - 24 * 60 * MINUTE, toMs: NOW, unknownAccountCalls } }), "vm", [usageCapability]);
}

test("usage hides zero omissions in text but preserves zero in JSON", async () => {
  for (const rows of [[], [sample]]) {
    const f = filteredUsage(0, rows);
    await runAccountsCommand(["usage", "--account", "work"], f.options);
    assert.doesNotMatch(f.output[0], /Left out|unknown login/u);
    await runAccountsCommand(["usage", "--account", "work", "--json"], f.options);
    assert.equal(JSON.parse(f.output[1]).unknownAccountCalls, 0);
  }
});

test("usage gives only the account explanation when all five calls have unknown logins", async () => {
  const f = filteredUsage(5, []);
  await runAccountsCommand(["usage", "--account", "work"], f.options);
  assert.equal(f.output[0], "No usage is known to be this account's in the last 24h. Left out 5 calls with an unknown login.");
});

test("usage that cannot go on says once what a smaller request is", async () => {
  for (const [args, hint] of [
    [["--hours", "720"], " Try a shorter span with --hours N or one provider at a time."],
    [["claude", "--hours", "720"], " Try a shorter span with --hours N."],
    [["--hours", "1"], " Try one provider at a time."],
    [["claude", "--hours", "1"], ""],
  ]) {
    const f = usageFixture([sample], false);
    await runAccountsCommand(["usage", ...args], f.options);
    assert.equal(f.requests.length, 1);
    assert.ok(f.output[0].includes(`\nSome logs could not be read completely.${hint}\n`), f.output[0]);
    assert.equal(f.output[0].match(/completely|incomplete|resume/giu).length, 1);
  }
});

test("an incomplete account count stays partial and never recommends an impossible shorter span", async () => {
  const f = progressingUsage([{ complete: false, resumable: false, unknownAccountCalls: 5 }]);
  await runAccountsCommand(["usage", "--hours", "1", "--account", "work"], f.options);
  assert.match(f.output[0], /Left out 5 calls with an unknown login/u);
  assert.match(f.output[0], /Some logs could not be read completely\./u);
  assert.doesNotMatch(f.output[0], /No usage|shorter span|Try again/u);
  assert.match(ACCOUNTS_HELP, /shorter span/u);
});

const part = (calls) => ({ calls, input: 10 * calls, cached: 2 * calls, cacheWrite: calls, output: 3 * calls });
const splitRow = { ...sample, ...part(4), breakdown: { itself: part(1), forks: part(2), unknown: part(1) } };
const day = 24 * 60 * MINUTE;
const span = { schemaVersion: 1, fromMs: NOW - day, toMs: NOW, rows: [splitRow], complete: true };
const prior = { fromMs: NOW - 2 * day, toMs: NOW - day - 1, complete: false, resumable: false,
  rows: [{ ...splitRow, ...part(3), firstAtMs: NOW - 2 * day, lastAtMs: NOW - day - 1,
    breakdown: { itself: part(3), forks: part(0), unknown: part(0) } }] };

test("usage compares the same agents and sources in adjacent windows with one bounded read", async () => {
  const f = fixture(() => ({ result: { ...span, previous: prior } }), "vm", [usageCapability, compareCapability]);
  const args = ["usage", "claude", "--hours", "24", "--compare", "--account", "work"];
  assert.equal(await runAccountsCommand(args, f.options), true);
  assert.deepEqual(f.requests.map(({ request }) => request), [{ operation: "account_usage.by_agent",
    requiredCapabilities: [usageCapability, compareCapability],
    body: { schemaVersion: 1, providerId: "claude", hours: 24, accountId: "work", compare: true } }]);
  assert.match(f.output[0], /Worker\s+4\s+40\s+8\s+12/u);
  assert.match(f.output[0], /^  itself\s+1\s+10\s+2\s+3/mu);
  assert.match(f.output[0], /^  its forks\s+2\s+20\s+4\s+6/mu);
  assert.match(f.output[0], /^  unknown\s+1\s+10\s+2\s+3/mu);
  assert.match(f.output[0], /previous 24h[\s\S]*Worker\s+3\s+30\s+6\s+9/iu);
  assert.match(f.output[0], /previous 24h could not be read completely/iu);
  assert.doesNotMatch(f.output[0], /Some logs|%/u);
  assert.equal(await runAccountsCommand([...args, "--json"], f.options), true);
  const result = JSON.parse(f.output[1]);
  assert.deepEqual(result.rows, [splitRow]);
  assert.deepEqual(result.previous, prior);
  assert.equal(result.complete, true);
  assert.throws(() => parseAccountsCommand(["usage", "--compare", "--compare"]));
  assert.throws(() => parseAccountsCommand(["list", "--compare"]));
});

test("usage clips wide names, suppresses an own-only split and projects only counts", async () => {
  const row = { ...splitRow, agentName: "한".repeat(60), breakdown: { ...splitRow.breakdown,
    conversation: "secret", forks: { ...part(2), path: "/secret", text: "secret" } } };
  const f = fixture(() => ({ result: { ...span, rows: [row, { ...prior.rows[0], agentId: "solo" }] } }),
    "vm", [usageCapability, compareCapability]);
  assert.equal(await runAccountsCommand(["usage"], f.options), true);
  assert.equal(f.output[0].match(/itself/gu).length, 1);
  const { cellWidth } = await import("../cli/lib/session-tui-model.mjs");
  assert.ok(f.output[0].split("\n").every((line) => cellWidth(line) <= 80));
  assert.equal(await runAccountsCommand(["usage", "--json"], f.options), true);
  assert.doesNotMatch(f.output.join(""), /secret/u);
  assert.deepEqual(JSON.parse(f.output[1]).rows[0].breakdown, splitRow.breakdown);
});

test("usage falls back to the original table and request on a pre-split backend", async () => {
  for (const args of [[], ["--compare"]]) {
    const f = usageFixture([sample]);
    assert.equal(await runAccountsCommand(["usage", ...args], f.options), true);
    assert.deepEqual(f.requests[0].request.requiredCapabilities, [usageCapability]);
    assert.deepEqual(f.requests[0].request.body, { schemaVersion: 1, hours: 24 });
    assert.match(f.output[0], /Worker\s+2[\s\S]*split.*newer backend/iu);
    assert.deepEqual(f.errors, []);
  }
});

test("usage rejects an inconsistent breakdown or previous window without disclosing records", async () => {
  for (const result of [{ ...span, rows: [{ ...sample, breakdown: splitRow.breakdown }] },
    { ...span, previous: { ...prior, toMs: NOW } },
    { ...span, previous: { ...prior, rows: [{ ...splitRow, breakdown: { forks: "secret" } }] } }]) {
    const f = fixture(() => ({ result }), "vm", [usageCapability, compareCapability]);
    assert.equal(await runAccountsCommand(["usage", "--json", ...(result.previous ? ["--compare"] : [])], f.options), false);
    assert.equal(JSON.parse(f.output[0]).error.code, "backend_transport_malformed_response");
    assert.doesNotMatch(f.output[0], /secret/u);
  }
});

test("usage retries a stale capability once and keeps remote diagnostics private", async () => {
  const f = fixture(({ requiredCapabilities }) => {
    if (requiredCapabilities.includes(compareCapability)) throw new BackendTransportError("backend_transport_capability_missing");
    return { result: { ...span, rows: [sample] } };
  }, "vm", [usageCapability, compareCapability]);
  assert.equal(await runAccountsCommand(["usage", "--compare"], f.options), true);
  assert.equal(f.requests.length, 2);
  assert.match(f.output[0], /split.*newer backend/iu);
  const failed = fixture(() => {
    throw new BackendTransportError("backend_transport_remote_error", {
      details: { code: "account_usage_read_failed", remoteMessage: "/private/example", reasonLogin: "private" },
    });
  }, "vm", [usageCapability]);
  assert.equal(await runAccountsCommand(["usage", "--json"], failed.options), false);
  assert.doesNotMatch(failed.output[0], /private/u);
});

test("usage continues a partial previous window even when the current window is complete", async () => {
  let n = 0;
  const f = fixture(() => ({ result: { ...span, previous: { ...prior, complete: ++n > 1, resumable: n === 1 } } }),
    "vm", [usageCapability, compareCapability]);
  f.options.sleep = async () => {};
  assert.equal(await runAccountsCommand(["usage", "--compare", "--json"], f.options), true);
  assert.equal(n, 2);
  assert.equal(JSON.parse(f.output[0]).previous.complete, true);
});

test("usage matches rows across windows without treating a missing partial row as zero", async () => {
  const accountId = "a".repeat(100);
  const past = { ...prior, rows: [{ ...prior.rows[0], accountId, agentId: "other", agentName: "Other" }] };
  const f = fixture(() => ({ result: { ...span, rows: [{ ...splitRow, accountId }], previous: past } }),
    "vm", [usageCapability, compareCapability]);
  assert.equal(await runAccountsCommand(["usage", "--compare"], f.options), true);
  assert.match(f.output[0], /Worker\s+4[\s\S]*Other\s+0[\s\S]*previous 24h[\s\S]*Worker\s+—[\s\S]*Other\s+3/u);
  assert.ok(f.output[0].split("\n").every((line) => line.length <= 80));
});

test("usage keeps the uncertainty mark after clipping a wide name", async () => {
  const f = usageFixture([{ ...sample, agentName: "검토".repeat(30), uncertain: true }]);
  assert.equal(await runAccountsCommand(["usage"], f.options), true);
  const line = f.output[0].split("\n").find((line) => line.startsWith("검토"));
  const { cellWidth } = await import("../cli/lib/session-tui-model.mjs");
  assert.match(line, /… +\?\s+2\s+12\.3K/u);
  assert.ok(cellWidth(line) <= 80);
});

for (const older of [false, true]) {
  test("usage retains omitted calls through a busy reply in the " + (older ? "previous" : "current") + " window", async () => {
    let clock = NOW;
    const counts = [1, 5, 2, 0];
    const f = fixture(() => {
      clock += 7000;
      const omitted = counts.shift();
      const partial = { complete: false, resumable: true, rows: [] };
      return { result: { ...span, ...partial, unknownAccountCalls: older ? 0 : omitted,
        previous: { ...prior, ...partial, unknownAccountCalls: older ? omitted : 0 } } };
    }, "vm", [usageCapability, compareCapability]);
    f.options.now = () => clock;
    f.options.sleep = async (ms) => { clock += ms; };
    assert.equal(await runAccountsCommand(["usage", "--account", "work", "--compare", "--json"], f.options), true);
    assert.equal(f.requests.length, 4);
    const result = JSON.parse(f.output[0]);
    assert.equal((older ? result.previous : result).unknownAccountCalls, 5);
  });
}


function modelWindow() {
  const bucket = (model, modelTokens, own, helper) => ({
    providerId: "claude", model, modelTokens, ...part(own + helper),
    breakdown: { itself: part(own), forks: part(helper), unknown: part(0) },
  });
  const group = (agentId, loginCount, model) => ({
    agentId, agentName: "Same", loginCount, uncertain: false, models: [model],
  });
  const agents = [group("lead", 4, bucket("first", 160, 2, 4)), group("other", 1, bucket("first", 160, 4, 0)),
    group("worker", 1, bucket("second", 96, 6, 0))];
  const rows = agents.flatMap((a) => {
    const make = (accountId, counts) => ({
      ...sample, accountId, agentId: a.agentId, agentName: a.agentName, ...part(counts.calls), breakdown: counts.breakdown,
    });
    return a.agentId === "lead" ? [0, 1, 2, 3].map((i) =>
      make("login-" + i, i < 2 ? bucket("first", 160, 0, 2) : bucket("first", 160, 1, 0))) : [make("work", a.models[0])];
  });
  rows.sort((a, b) => a.accountId.localeCompare(b.accountId) || b.calls - a.calls);
  return { ...span, rows, agents };
}

test("usage shows one combined list, with different denominators for model and fork shares", async () => {
  const current = modelWindow();
  current.agents[0].models[0].file = "/private";
  const yesterday = { ...prior, agents: [], rows: [] };
  const f = fixture(() => ({ result: { ...current, previous: yesterday } }), "vm", modelCapabilities);
  assert.equal(await runAccountsCommand(["usage", "--compare"], f.options), true);
  assert.equal(f.requests.length, 1);
  assert.deepEqual(f.requests[0].request.requiredCapabilities, modelCapabilities);
  const text = f.output[0];
  assert.match(text, /Same · lead · 4 known logins[\s\S]*first\s+6\s+60\s+12\s+6\s+18\s+60%\s+66\.7%/u);
  assert.match(text, /Same · worker[\s\S]*second\s+6\s+60\s+12\s+6\s+18\s+100%\s+0%/u);
  assert.match(text, /previous\s+—\s+—/u);
  assert.match(text, /previous 24h could not be read completely/u);
  assert.equal(text.match(/Same · lead/gu).length, 1);
  assert.ok(text.split("\n").every((line) => line.length <= 80));
  assert.equal(await runAccountsCommand(["usage", "--compare", "--json"], f.options), true);
  const result = JSON.parse(f.output[1]);
  assert.deepEqual(result.rows, current.rows);
  assert.deepEqual(result.previous.agents, []);
  assert.equal(result.agents.length, 3);
  assert.doesNotMatch(f.output.join(""), /private/u);
});

test("no model share for missing metadata or partial periods, no fork share for unknown origins", async () => {
  const data = modelWindow();
  const worker = data.agents[2].models[0];
  worker.model = null;
  worker.modelTokens = null;
  worker.breakdown.itself = part(0);
  worker.breakdown.unknown = part(6);
  const f = fixture(() => ({ result: data }), "vm", modelCapabilities);
  assert.equal(await runAccountsCommand(["usage"], f.options), true);
  assert.match(f.output[0], /Unknown model\s+6\s+60\s+12\s+6\s+18\s+—\s+—/u);
  data.complete = false;
  assert.equal(await runAccountsCommand(["usage"], f.options), true);
  assert.doesNotMatch(f.output[1], /%/u);
});

test("rejects conflicting token denominators, duplicate identities and unsafe model names", async () => {
  for (const change of [(a) => { a.models[0].modelTokens++; }, (a) => { a.agentId = "worker"; },
    (a) => { a.models[0].model = "/private/path"; }]) {
    const data = modelWindow();
    change(data.agents[0]);
    const f = fixture(() => ({ result: data }), "vm", modelCapabilities);
    assert.equal(await runAccountsCommand(["usage", "--json"], f.options), false);
    assert.doesNotMatch(f.output.join(""), /private/u);
  }
});

test("a single login and a host without model attribution keep the per-login table", async () => {
  for (const account of [true, false]) {
    const f = fixture(() => ({ result: span }), "vm", account ? modelCapabilities : modelCapabilities.slice(0, 2));
    assert.equal(await runAccountsCommand(["usage", ...(account ? ["claude", "--account", "work"] : [])], f.options), true);
    assert.deepEqual(f.requests[0].request.requiredCapabilities, modelCapabilities.slice(0, 2));
    assert.match(f.output[0], /claude · work/u);
    assert.equal(f.output[0].includes("Grouping by agent and model needs a newer backend."), !account);
  }
});

test("a stale model capability keeps the preceding period and usage split on an older host", async () => {
  const f = fixture(({ requiredCapabilities }) => {
    if (requiredCapabilities.length === 3) throw new BackendTransportError("backend_transport_capability_missing");
    return { result: { ...span, previous: prior } };
  }, "vm", modelCapabilities);
  assert.equal(await runAccountsCommand(["usage", "--compare"], f.options), true);
  assert.deepEqual(f.requests.map(({ request }) => request.requiredCapabilities), [
    modelCapabilities, modelCapabilities.slice(0, 2),
  ]);
  assert.match(f.output[0], /its forks[\s\S]*previous 24h[\s\S]*Grouping by agent and model needs a newer backend/u);
});

test("compaction figures stay with the model and period, including an unobserved next input", async () => {
  const current = modelWindow();
  const previous = { ...modelWindow(), fromMs: prior.fromMs, toMs: prior.toMs };
  const observed = {
    count: 2, paired: 1, medianBeforeTokens: 245000, medianAfterTokens: 88000,
    intervals: 1, medianIntervalMs: 960000,
  };
  const missing = {
    count: 1, paired: 0, medianBeforeTokens: null, medianAfterTokens: null,
    intervals: 0, medianIntervalMs: null,
  };
  current.agents[0].models[0].compaction = { ...observed, path: "/private" };
  previous.agents[0].models[0].compaction = missing;
  const f = fixture(() => ({ result: { ...current, previous } }), "vm", modelCapabilities);
  assert.equal(await runAccountsCommand(["usage", "--compare", "--json"], f.options), true);
  const result = JSON.parse(f.output[0]);
  assert.deepEqual(result.agents[0].models[0].compaction, observed);
  assert.deepEqual(result.previous.agents[0].models[0].compaction, missing);
  assert.equal(result.agents[1].models[0].compaction, undefined);
  assert.equal(await runAccountsCommand(["usage", "--compare"], f.options), true);
  assert.match(f.output[1], /245K → 88K.*1\/2/);
  assert.match(f.output[1], /16 min/);
  assert.match(f.output[1], /—.*0\/1/);
  assert.doesNotMatch(f.output.join(""), /private/);
  assert.ok(f.output[1].split("\n").every((line) => line.length <= 80));
  for (const bad of [{ paired: 3 }, { intervals: 2 }, { medianIntervalMs: -1 }, { medianAfterTokens: null }]) {
    current.agents[0].models[0].compaction = { ...observed, ...bad };
    assert.equal(await runAccountsCommand(["usage", "--compare", "--json"], f.options), true);
    const usable = JSON.parse(f.output.at(-1));
    assert.equal(usable.agents[0].models[0].compaction, undefined);
    assert.equal(usable.agents[0].models[0].calls, current.agents[0].models[0].calls);
    assert.deepEqual(usable.previous.agents[0].models[0].compaction, missing);
  }
});
