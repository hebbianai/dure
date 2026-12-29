import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "vitest";
import { LOGIN_OBSERVATION_CAPABILITY, SIGN_IN_CAPABILITY } from "../cli/lib/recovery-accounts.mjs";
import { parseRecoveryCommand, runRecoveryCommand } from "../cli/lib/recovery-command.mjs";
import { RECOVERY_BOUNDARY_CAPABILITY } from "../cli/lib/recovery-pin.mjs";

const profile = { schemaVersion: 1, providerId: "codex", referenceId: "team",
  credentialGeneration: "registered-generation" };
const accounts = [{ profile, name: "Team account" }];

function fixture(requestBackend) {
  const output = [];
  const routes = [];
  return { output, routes, options: {
    resolveBackend: async (selection) => {
      routes.push(selection);
      return { profile: { id: "shared", transport: { kind: "ssh_stdio" } },
        transportOptions: { deadlineMs: 5000 } };
    }, requestBackend, output: (text) => output.push(JSON.parse(text)),
  } };
}

test("recovery settings use the selected backend and exact policy revision without registering accounts", async () => {
  const requests = [];
  const f = fixture(async (route, request, options) => {
    requests.push({ route, request, options });
    return { result: { schemaVersion: 1, policy: { revision: 4 } } };
  });
  assert.equal(await runRecoveryCommand(["put", "codex", "--enabled", "true", "--accounts",
    JSON.stringify(accounts), "--expected-revision", "3", "--idempotency-key", "same-request",
    "--backend", "shared", "--json"], f.options), true);
  assert.deepEqual(f.routes, [{ backend: "shared", backendSpecified: true }]);
  assert.equal(requests.length, 1);
  assert.equal(requests[0].route.id, "shared");
  assert.deepEqual(requests[0].request, { operation: "provider_recovery.put",
    requiredCapabilities: ["account_recovery.v1"], body: {
      schemaVersion: 1, providerId: "codex", expectedRevision: 3,
      idempotencyKey: "same-request", enabled: true, accounts,
    } });
  assert.equal(f.output[0].policy.revision, 4);
});

test("continuing after a reset is sent only when on and requires its capability", async () => {
  const requests = [];
  const f = fixture(async (_, request) => {
    requests.push(request);
    return { result: { schemaVersion: 1, policy: { revision: 1 } } };
  });
  for (const value of ["true", "false"]) {
    assert.equal(await runRecoveryCommand(["put", "claude", "--enabled", "false", "--accounts", "[]",
      "--expected-revision", "0", "--continue-after-reset", value], f.options), true);
  }
  assert.deepEqual(requests.map(({ body, requiredCapabilities }) =>
    [body.continueAfterReset, requiredCapabilities]), [
    [true, ["account_recovery.v1", "account_recovery.continue_after_reset.v1"]],
    [undefined, ["account_recovery.v1"]],
  ]);
  assert.throws(() => parseRecoveryCommand(["put", "claude", "--enabled", "false", "--accounts",
    "[]", "--expected-revision", "0", "--continue-after-reset", "yes"]));
});

test("recovery groups are sent only when named, require the boundary capability, and warn about unlisted accounts", async () => {
  const requests = [];
  const warnings = [];
  const f = fixture(async (_, request) => {
    requests.push(request);
    return { result: { schemaVersion: 1, policy: { revision: 1 } } };
  });
  const options = { ...f.options, warn: (line) => warnings.push(line) };
  const groups = [{ name: "Both jobs", accounts: ["team", "default"] }];
  for (const named of [JSON.stringify(groups), "[]"]) {
    assert.equal(await runRecoveryCommand(["put", "claude", "--enabled", "true", "--accounts", "[]",
      "--expected-revision", "0", "--groups", named], options), true);
  }
  assert.deepEqual(requests.map(({ body, requiredCapabilities }) => [body.groups, requiredCapabilities]), [
    [groups, ["account_recovery.v1", "account_recovery.boundary.v1"]],
    [undefined, ["account_recovery.v1"]],
  ]);
  // `team` is not on `--accounts`, so put warns; `default` is excluded.
  assert.equal(warnings.length, 1);
  assert.ok(warnings[0].includes("team") && warnings[0].includes("Both jobs"));
  assert.ok(!warnings[0].includes("default"));
  assert.deepEqual(f.output[0].warnings, [warnings[0].replace(/^Warning: /, "")]);
  assert.equal(f.output[1].warnings, undefined);

  // When every non-default grouped account is on `--accounts`, no warning is emitted.
  warnings.length = 0;
  const listed = JSON.stringify([{ profile: claudeProfile("team", "credential-v2-team"), name: "Team" }]);
  assert.equal(await runRecoveryCommand(["put", "claude", "--enabled", "true", "--accounts", listed,
    "--expected-revision", "1", "--groups", JSON.stringify(groups)], options), true);
  assert.deepEqual(warnings, []);

  // When a backend reports `warnings: []` (for example after matching a login
  // alias), the CLI trusts it and does not emit a false raw-ID warning.
  const aliasWarnings = [];
  const aliasFixture = fixture(async () => ({
    result: { schemaVersion: 1, policy: { revision: 2 }, warnings: [] },
  }));
  assert.equal(await runRecoveryCommand(["put", "claude", "--enabled", "true", "--accounts", "[]",
    "--expected-revision", "1", "--groups", JSON.stringify(groups)], {
    ...aliasFixture.options, warn: (line) => aliasWarnings.push(line),
  }), true);
  assert.deepEqual(aliasWarnings, []);
  assert.equal(aliasFixture.output[0].warnings, undefined);

  assert.throws(() => parseRecoveryCommand(["put", "claude", "--enabled", "true", "--accounts", "[]",
    "--expected-revision", "0", "--groups", "{}"]));
});

test("a put names the accounts to go on with only when asked, and none takes them back", async () => {
  const requests = [];
  const f = fixture(async (_, request) => {
    requests.push(request);
    return { result: { schemaVersion: 1, policy: { revision: 1 } } };
  });
  const put = ["put", "claude", "--enabled", "false", "--accounts", "[]", "--expected-revision", "0"];
  const goOnWith = [{ profile: { schemaVersion: 1, providerId: "codex", referenceId: "work",
    credentialGeneration: "generation-1" }, name: "Work" }];
  for (const named of [["--go-on-with", JSON.stringify(goOnWith)], ["--go-on-with", "[]"], []]) {
    assert.equal(await runRecoveryCommand([...put, ...named], f.options), true);
  }
  const capability = ["account_recovery.v1", "account_recovery.go_on_with.v1"];
  assert.deepEqual(requests.map(({ body, requiredCapabilities }) => [body.goOnWith, requiredCapabilities]), [
    [goOnWith, capability],
    [[], capability],
    [undefined, ["account_recovery.v1"]],
  ]);
  assert.throws(() => parseRecoveryCommand([...put, "--go-on-with", "{}"]));

  // Terminals are allowed on their own, never by the Chats' option.
  requests.length = 0;
  for (const named of [["--terminals-go-on-with", JSON.stringify(goOnWith)], ["--go-on-with", "[]", "--terminals-go-on-with", "[]"]]) {
    assert.equal(await runRecoveryCommand([...put, ...named], f.options), true);
  }
  assert.deepEqual(requests.map(({ body, requiredCapabilities }) => [body.goOnWith, body.terminalsGoOnWith, requiredCapabilities]), [
    [undefined, goOnWith, ["account_recovery.v1", "account_recovery.terminals_go_on_with.v1"]],
    [[], [], [...capability, "account_recovery.terminals_go_on_with.v1"]],
  ]);
  assert.throws(() => parseRecoveryCommand([...put, "--terminals-go-on-with", "{}"]));

  // Back to Claude is newer than both lists.
  const claude = JSON.stringify([{ ...goOnWith[0], profile: { ...goOnWith[0].profile, providerId: "claude" } }]);
  for (const [option, capability] of [
    ["--go-on-with", "account_recovery.go_on_with.to_claude.v1"],
    ["--terminals-go-on-with", "account_recovery.terminals_go_on_with.to_claude.v1"],
  ]) {
    const { requiredCapabilities } = parseRecoveryCommand(["put", "codex", ...put.slice(2), option, claude]);
    assert.equal(requiredCapabilities.at(-1), capability);
  }
});

test("a lost mutation response exposes the same retry identity and does not retry or change accounts", async () => {
  let calls = 0;
  const f = fixture(async () => { calls++; throw new Error("connection closed"); });
  assert.equal(await runRecoveryCommand(["put", "codex", "--enabled", "false", "--accounts", "[]",
    "--expected-revision", "4", "--idempotency-key", "retain-key"], f.options), false);
  assert.equal(calls, 1);
  assert.equal(f.output[0].idempotencyKey, "retain-key");
});

/** A backend with one Run, `claude-1` (Agent `agent-a`), that answers
 * recovery reads; every other Agent ID it does not manage. */
function statusBackend(result) {
  const requests = [];
  const run = { agentId: "agent-a", operationId: "operation-a", name: "claude-1", providerId: "claude",
    workspaceId: "workspace-a", projectId: "project-a", launchState: "succeeded", createdAtMs: 1, updatedAtMs: 2 };
  const requestBackend = async (_, request) => {
    requests.push(request);
    if (request.operation === "agent_spawn.list") {
      return { result: { schemaVersion: 1, nextCursor: null, runs: [run].filter((entry) =>
        [entry.name, entry.agentId, entry.operationId].includes(request.body.selector)) } };
    }
    if (request.operation === "agent_runtime.projection.inspect") {
      return { result: { schemaVersion: 1, state: "unmanaged", agentId: request.body.agentId } };
    }
    assert.equal(request.operation, "agent_recovery.read");
    return { result };
  };
  return { requests, requestBackend, reads: () => requests.filter((request) =>
    request.operation === "agent_recovery.read").map((request) => request.body) };
}

const listed = (...agents) => ({ state: "available", agents });

test("status is read only and returns the backend outcome unchanged", async () => {
  const result = { schemaVersion: 1, recovery: { attemptId: "attempt-a", failureItemId: "failure-a",
    target: accounts[0], stopped: null, turnState: "uncertain", createdAtMs: 123 } };
  const backend = statusBackend(result);
  const f = fixture(backend.requestBackend);
  assert.equal(await runRecoveryCommand(["status", "agent-a"], f.options), true);
  assert.deepEqual(backend.reads(), [{ schemaVersion: 1, agentId: "agent-a" }]);
  assert.deepEqual(f.output, [result]);
});

test("status reads the Agent a name selects, as dure runs selects it", async () => {
  const result = { schemaVersion: 1, recovery: null, moves: [{ attemptId: "attempt-a" }, { attemptId: "attempt-b" }] };
  const registry = listed({ id: "agent-a", name: "review bot", project: "project-a" });
  for (const selector of ["agent-a", "claude-1", "review bot", "project-a/review bot"]) {
    const backend = statusBackend(result);
    const f = fixture(backend.requestBackend);
    assert.equal(await runRecoveryCommand(["status", selector, "--backend", "shared"],
      { ...f.options, loadRegistry: () => registry }), true, selector);
    assert.deepEqual(backend.reads(), [{ schemaVersion: 1, agentId: "agent-a" }], selector);
    assert.deepEqual(f.output, [result], selector);
  }
});

test("status refuses a selector no Agent on the backend matches instead of reporting no moves", async () => {
  for (const [selector, registry, message] of [
    ["review bot", listed(), "No Agent on backend shared matches review bot."],
    ["ghost", listed(), "Agent ghost has no managed runtime and no Run record on backend shared."],
    ["review bot", { state: "absent", agents: [] }, "The app's name projection is unavailable to resolve review bot."],
  ]) {
    const backend = statusBackend({ schemaVersion: 1, recovery: null, moves: [] });
    const f = fixture(backend.requestBackend);
    assert.equal(await runRecoveryCommand(["status", selector], { ...f.options, loadRegistry: () => registry }),
      false, selector);
    assert.deepEqual(backend.reads(), [], selector);
    assert.equal(f.output[0].error.code, "run_not_found", selector);
    assert.ok(f.output[0].error.message.startsWith(message), f.output[0].error.message);
  }
});

test("status refuses a name several Agents share with the command that reads each", async () => {
  const backend = statusBackend({ schemaVersion: 1, recovery: null, moves: [] });
  const f = fixture(backend.requestBackend);
  const registry = listed({ id: "agent-a", name: "reviewer", project: "project-a" },
    { id: "agent-b", name: "reviewer", project: "project-b" });
  assert.equal(await runRecoveryCommand(["status", "reviewer"], { ...f.options, loadRegistry: () => registry }), false);
  assert.deepEqual(backend.reads(), []);
  assert.equal(f.output[0].error.code, "run_selector_ambiguous");
  assert.deepEqual(f.output[0].error.candidates.map((candidate) => candidate.retry), [
    ["recovery", "status", "agent-a", "--backend", "shared"],
    ["recovery", "status", "agent-b", "--backend", "shared"],
  ]);
});

test("waits lists the backend's reset waits read only and requires its capability", async () => {
  const result = { schemaVersion: 1, waits: [
    { agentId: "agent-a", attemptId: "attempt-a", resumeAtMs: 456 }] };
  const f = fixture(async (_, request) => {
    assert.deepEqual(request, { operation: "agent_recovery.waits",
      requiredCapabilities: ["account_recovery.waits.v1"], body: { schemaVersion: 1 } });
    return { result };
  });
  assert.equal(await runRecoveryCommand(["waits", "--backend", "shared"], f.options), true);
  assert.deepEqual(f.routes, [{ backend: "shared", backendSpecified: true }]);
  assert.deepEqual(f.output, [result]);
  assert.throws(() => parseRecoveryCommand(["waits", "agent-a"]));
});

test("optional unknown telemetry reaches the backend without a credential availability probe", async () => {
  const observations = [{ profile, usedPercent: null, observedAtMs: 123 }];
  const f = fixture(async (_, request) => {
    assert.equal(request.operation, "provider_recovery.observe_usage");
    assert.deepEqual(request.body, { schemaVersion: 1, observations });
    return { result: { schemaVersion: 1 } };
  });
  assert.equal(await runRecoveryCommand(["observe", "--observations", JSON.stringify(observations)], f.options), true);
});

test("policy edits require an explicit revision, setting and account pool", () => {
  for (const args of [
    ["put", "codex"],
    ["put", "codex", "--enabled", "true", "--accounts", "[]"],
    ["put", "codex", "--enabled", "true", "--expected-revision", "0"],
    ["get", "codex", "--accounts", "[]"],
  ]) assert.throws(() => parseRecoveryCommand(args));
});

const NOW = Date.UTC(2026, 9, 29, 12, 0, 0);
function signedOutClock(sinceMs, nowMs = NOW) {
  const at = new Date(sinceMs);
  const now = new Date(nowMs);
  const sameDay = at.getFullYear() === now.getFullYear() &&
    at.getMonth() === now.getMonth() && at.getDate() === now.getDate();
  return new Intl.DateTimeFormat("en-US", sameDay
    ? { hour: "numeric", minute: "2-digit" }
    : { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" }).format(at);
}
const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

function claudeProfile(referenceId, credentialGeneration) {
  return { schemaVersion: 1, providerId: "claude", referenceId, credentialGeneration };
}

function codexProfile(referenceId, credentialGeneration) {
  return { schemaVersion: 1, providerId: "codex", referenceId, credentialGeneration };
}

/** One disposable HOME with the default Dure home and provider profile
 * directories, each carrying its generation marker. */
function localAccountsFixture({ profiles = {}, extraDirectories = [] } = {}) {
  const home = mkdtempSync(join(tmpdir(), "dure-recovery-accounts-"));
  const dureHome = join(home, ".dure");
  for (const [directory, generation] of Object.entries(profiles)) {
    mkdirSync(join(dureHome, "accounts", directory), { recursive: true, mode: 0o700 });
    writeFileSync(join(dureHome, "accounts", directory, ".dure-profile-generation-v1"),
      `${generation}\n`, { mode: 0o600 });
  }
  for (const directory of extraDirectories) {
    mkdirSync(join(dureHome, "accounts", directory), { recursive: true, mode: 0o700 });
  }
  return { home, environment: { HOME: home } };
}

/** A limit window as the backend serves it: with the capture time of the
 * reading that reported it. */
const served = (usedPercent, resetsAtMs, capturedAtMs) => ({ usedPercent, resetsAtMs, capturedAtMs });

/** One login's usage as the backend serves it. */
function servedUsage({ capturedAtMs = null, fiveHour = null, weekly = null, modelWeekly = [],
  otherWindows = [], resetWindows = [], credits = null, usageResetsAvailable = null, lastCheck = null,
  lastRenewal = null }) {
  return { capturedAtMs, fiveHour, weekly, modelWeekly, otherWindows, resetWindows, credits,
    usageResetsAvailable, lastCheck, lastRenewal };
}

function accountsCommand({ result, kind = "local", home, environment, args = [], provider = "claude",
  capabilities = ["account_recovery.v1", LOGIN_OBSERVATION_CAPABILITY, SIGN_IN_CAPABILITY] }) {
  const output = [];
  const requests = [];
  return { output, requests, run: () => runRecoveryCommand(["get", provider, ...args], {
    resolveBackend: async () => ({ profile: { id: kind === "local" ? "local" : "shared",
      transport: { kind }, expected: { capabilities } }, transportOptions: {} }),
    requestBackend: async (_, request) => { requests.push(request); return { result }; },
    output: (text) => output.push(text),
    environment, homeDirectory: home, now: () => NOW,
  }) };
}

test("get lists each login once with its local profile name, usage windows and reset times", async () => {
  const { home, environment } = localAccountsFixture({
    profiles: { "claude-work": "credential-v2-work", "claude-personal": "credential-v2-personal",
      "claude-retired": "credential-v2-retired" },
    extraDirectories: ["claude-work.lock"],
  });
  const result = { schemaVersion: 1, policy: null, profiles: [
    claudeProfile("acc-personal", "credential-v2-personal"),
    claudeProfile("acc-work-a", "credential-v2-work"),
    claudeProfile("acc-work-b", "credential-v2-work"),
    claudeProfile("acc-unmatched", "credential-v2-elsewhere"),
  ], logins: [
    // Its windows all reset after the capture: the backend knows nothing current.
    { credentialGeneration: "credential-v2-personal", signedIn: true, usage: null },
    { credentialGeneration: "credential-v2-work", signedIn: true, usage: servedUsage({
      capturedAtMs: NOW - 12 * MINUTE,
      fiveHour: served(42, NOW + 2 * HOUR + 10 * MINUTE, NOW - 12 * MINUTE),
      weekly: served(61.4, NOW + 99 * HOUR, NOW - 12 * MINUTE) }) },
  ] };
  const human = accountsCommand({ result, home, environment });
  assert.equal(await human.run(), true);
  assert.deepEqual(human.requests, [{ operation: "provider_recovery.get",
    requiredCapabilities: ["account_recovery.v1"],
    body: { schemaVersion: 1, providerId: "claude", observeLogins: true } }]);
  assert.equal(human.output.join("\n"), [
    "claude accounts on backend local (automatic recovery: not configured)",
    "  acc-personal   claude-personal  usage unknown",
    "  acc-work-a     claude-work      5h 42% (resets in 2h 10m, 16%/h) · weekly 61% (resets in 4d 3h, 21%/day, " +
      "full in 1d 19h) · observed 12m ago",
    "                 same login, also registered as acc-work-b",
    "  acc-unmatched  name unknown     usage unknown",
    "Switch with: dure runs switch-account RUN --account NAME, or an account ID. Any ID of one login selects the same credential.",
    "Use the provider's default login, which needs no registration: dure runs switch-account RUN --account default --confirm-restart",
    "Sign claude in on this backend's host: dure accounts add claude --backend local (see dure accounts help)",
  ].join("\n"));

  const json = accountsCommand({ result, home, environment, args: ["--json"] });
  assert.equal(await json.run(), true);
  const report = JSON.parse(json.output[0]);
  assert.deepEqual({ ...report, registeredAccounts: undefined }, { ...result, registeredAccounts: undefined });
  assert.deepEqual(report.registeredAccounts, [
    { referenceId: "acc-personal", aliasReferenceIds: [], credentialGeneration: "credential-v2-personal",
      name: null, profileName: "claude-personal", signedIn: true, usage: null, organization: null, agentRan: null, recoveryListed: null },
    { referenceId: "acc-work-a", aliasReferenceIds: ["acc-work-b"], credentialGeneration: "credential-v2-work",
      name: null, profileName: "claude-work", signedIn: true, usage: {
        fiveHour: { usedPercent: 42, resetsAtMs: NOW + 2 * HOUR + 10 * MINUTE,
          // 2h 38m of the 5h window had passed at the reading 12 minutes ago.
          pace: { percentPerHour: (42 * HOUR) / (158 * MINUTE), fillsAtMs: null } },
        weekly: { usedPercent: 61.4, resetsAtMs: NOW + 99 * HOUR,
          pace: { percentPerHour: (61.4 * HOUR) / (4128 * MINUTE),
            fillsAtMs: NOW - 12 * MINUTE + Math.round((38.6 / ((61.4 * HOUR) / (4128 * MINUTE))) * HOUR) } },
        modelWeekly: [], otherWindows: [], groupWindows: [], resetWindows: [],
        observedAtMs: NOW - 12 * MINUTE, credits: null, usageResetsAvailable: null, lastCheck: null,
        lastRenewal: null },
      organization: null, agentRan: null, recoveryListed: null },
    { referenceId: "acc-unmatched", aliasReferenceIds: [], credentialGeneration: "credential-v2-elsewhere",
      name: null, profileName: null, signedIn: null, usage: null, organization: null, agentRan: null, recoveryListed: null },
  ]);
});

test("get marks each login no agent has run on through Dure yet", async () => {
  const result = { schemaVersion: 1, policy: null, profiles: [
    claudeProfile("acc-new", "credential-v2-new"),
    claudeProfile("acc-work-a", "credential-v2-work"),
    claudeProfile("acc-work-b", "credential-v2-work"),
  ],
  // An agent ran on the login under one of its IDs: the login is one.
  agentRan: [claudeProfile("acc-work-b", "credential-v2-work")],
  logins: [] };
  const human = accountsCommand({ result, kind: "ssh" });
  assert.equal(await human.run(), true);
  assert.deepEqual(human.output.join("\n").split("\n").slice(1, 5), [
    "  acc-new     name unknown  usage unknown",
    "              No agent has run on this account through Dure yet",
    "  acc-work-a  name unknown  usage unknown",
    "              same login, also registered as acc-work-b",
  ]);

  const json = accountsCommand({ result, kind: "ssh", args: ["--json"] });
  assert.equal(await json.run(), true);
  assert.deepEqual(JSON.parse(json.output[0]).registeredAccounts.map(({ referenceId, agentRan }) =>
    ({ referenceId, agentRan })), [
    { referenceId: "acc-new", agentRan: false },
    { referenceId: "acc-work-a", agentRan: true },
  ]);
});

test("each window's pace is measured from the reading that reported it", async () => {
  const { home, environment } = localAccountsFixture({
    profiles: { "claude-fable": "credential-v2-fable", "claude-busy": "credential-v2-busy",
      "claude-line": "credential-v2-line" },
  });
  const checked = NOW - 20 * MINUTE;
  const busyCheck = NOW - 10 * MINUTE;
  const result = { schemaVersion: 1, policy: null, profiles: [
    claudeProfile("acc-fable", "credential-v2-fable"),
    claudeProfile("acc-busy", "credential-v2-busy"),
    claudeProfile("acc-line", "credential-v2-line"),
  ], logins: [
    { credentialGeneration: "credential-v2-fable", signedIn: true, usage: servedUsage({
      capturedAtMs: checked, weekly: served(41, NOW + 50 * HOUR, checked),
      modelWeekly: [{ model: "Fable 5.1", ...served(100, NOW + 26 * HOUR, checked) },
        { model: "Opus", ...served(7, null, checked) }],
      otherWindows: [{ name: "seven_day_lantern", ...served(3, NOW + 2 * HOUR, checked) }],
      lastCheck: { checkedAtMs: NOW - 5 * MINUTE, error: "claude_usage_login_expired" } }) },
    // An active session's newer statusLine reading gave the 5h and weekly
    // windows; Fable's own window comes from the check ten minutes ago.
    { credentialGeneration: "credential-v2-busy", signedIn: true, usage: servedUsage({
      capturedAtMs: NOW - MINUTE, fiveHour: served(64, NOW + HOUR, NOW - MINUTE),
      weekly: served(33, NOW + 99 * HOUR, NOW - MINUTE),
      modelWeekly: [{ model: "Fable", ...served(80, NOW + 99 * HOUR, busyCheck) }],
      lastCheck: { checkedAtMs: busyCheck, error: null } }) },
    { credentialGeneration: "credential-v2-line", signedIn: true, usage: servedUsage({
      capturedAtMs: NOW - 2 * MINUTE, weekly: served(12, NOW + 30 * HOUR, NOW - 2 * MINUTE) }) },
  ] };
  const human = accountsCommand({ result, home, environment });
  assert.equal(await human.run(), true);
  assert.deepEqual(human.output.join("\n").split("\n").slice(1, 4), [
    "  acc-fable  claude-fable  weekly 41% (resets in 2d 2h, 8.4%/day) · weekly Fable 5.1 100% (resets in 1d 2h) · " +
      "weekly Opus 7% (reset time unknown) · another limit 3% (resets in 2h) · " +
      "not checked for 20m (login expired; updates once Claude Code renews it on this backend's host)",
    "  acc-busy   claude-busy   5h 64% (resets in 1h, 16%/h) · weekly 33% (resets in 4d 3h, 11%/day) · " +
      "weekly Fable 80% (resets in 4d 3h, 28%/day, full in 17h 2m) · observed 1m ago",
    "  acc-line   claude-line   weekly 12% (resets in 1d 6h, 2.1%/day) · observed 2m ago",
  ]);
  const json = accountsCommand({ result, home, environment, args: ["--json"] });
  assert.equal(await json.run(), true);
  assert.deepEqual(JSON.parse(json.output[0]).registeredAccounts[0].usage, {
    fiveHour: null,
    weekly: { usedPercent: 41, resetsAtMs: NOW + 50 * HOUR,
      pace: { percentPerHour: (41 * HOUR) / (7060 * MINUTE), fillsAtMs: null } },
    modelWeekly: [
      { model: "Fable 5.1", usedPercent: 100, resetsAtMs: NOW + 26 * HOUR, pace: null },
      { model: "Opus", usedPercent: 7, resetsAtMs: null, pace: null },
    ],
    otherWindows: [{ name: "seven_day_lantern", usedPercent: 3, resetsAtMs: NOW + 2 * HOUR, pace: null }],
    groupWindows: [], resetWindows: [],
    observedAtMs: checked, credits: null, usageResetsAvailable: null,
    lastCheck: { checkedAtMs: NOW - 5 * MINUTE, error: "claude_usage_login_expired" }, lastRenewal: null,
  });
});

test("an expired login says when its windows reset and how long its usage has not been checked", async () => {
  const { home, environment } = localAccountsFixture({
    profiles: { "claude-idle": "credential-v2-idle", "claude-new": "credential-v2-new",
      "claude-used": "credential-v2-used" },
  });
  const read = NOW - 4 * DAY;
  const expired = { checkedAtMs: NOW - 5 * MINUTE, error: "claude_usage_login_expired" };
  const reset = (kind, resetAtMs, name) => ({ kind, ...(name ? { name } : {}), resetAtMs, capturedAtMs: read });
  const result = { schemaVersion: 1, policy: null, profiles: [
    claudeProfile("acc-idle", "credential-v2-idle"), claudeProfile("acc-new", "credential-v2-new"),
    claudeProfile("acc-used", "credential-v2-used"),
  ], logins: [
    // Every window reset since the reading; the weekly one stands for both.
    { credentialGeneration: "credential-v2-idle", signedIn: true, usage: servedUsage({
      capturedAtMs: read, lastCheck: expired,
      lastRenewal: { requestedAtMs: NOW - 5 * MINUTE, outcome: "stillExpired", exitCode: 0, error: null },
      resetWindows: [
        reset("fiveHour", read + 5 * HOUR), reset("weekly", NOW - 2 * HOUR),
        reset("modelWeekly", NOW - 2 * HOUR, "Fable 5.1"), reset("other", NOW - 3 * HOUR, "seven_day_lantern"),
        // Malformed entries are left out.
        reset("modelWeekly", NOW - HOUR), reset("hourly", NOW - HOUR), { kind: "weekly" },
      ] }) },
    // The check never read this login.
    { credentialGeneration: "credential-v2-new", signedIn: true, usage: servedUsage({ lastCheck: expired,
      lastRenewal: { requestedAtMs: NOW - MINUTE, outcome: "not an outcome" } }) },
    // A reading after the failed attempt shows the account was used since.
    { credentialGeneration: "credential-v2-used", signedIn: true, usage: servedUsage({
      capturedAtMs: NOW - MINUTE, weekly: served(12, NOW + 3 * DAY, NOW - MINUTE), lastCheck: expired }) },
  ] };
  const human = accountsCommand({ result, home, environment });
  assert.equal(await human.run(), true);
  assert.deepEqual(human.output.join("\n").split("\n").slice(1, 4), [
    "  acc-idle  claude-idle  weekly limits reset 2h ago · another limit reset 3h ago · " +
      "not checked for 4d (login expired; updates once Claude Code renews it on this backend's host)",
    "  acc-new   claude-new   usage unknown · not checked yet (login expired; updates once Claude Code renews it on this backend's host)",
    "  acc-used  claude-used  weekly 12% (resets in 3d, 3%/day) · observed 1m ago · check failed 5m ago (login expired)",
  ]);
  const json = accountsCommand({ result, home, environment, args: ["--json"] });
  assert.equal(await json.run(), true);
  const listed = JSON.parse(json.output[0]).registeredAccounts;
  // How the app's renewal of the login went; a malformed one is left out.
  assert.deepEqual(listed.map(({ usage }) => usage.lastRenewal), [
    { requestedAtMs: NOW - 5 * MINUTE, outcome: "stillExpired", exitCode: 0, error: null }, null, null,
  ]);
  assert.deepEqual(JSON.parse(json.output[0]).registeredAccounts[0].usage.resetWindows, [
    { kind: "fiveHour", name: null, resetAtMs: read + 5 * HOUR },
    { kind: "weekly", name: null, resetAtMs: NOW - 2 * HOUR },
    { kind: "modelWeekly", name: "Fable 5.1", resetAtMs: NOW - 2 * HOUR },
    { kind: "other", name: "seven_day_lantern", resetAtMs: NOW - 3 * HOUR },
  ]);
});

test("a backend that predates the server's meter kinds never shows them as raw names", async () => {
  const { home, environment } = localAccountsFixture({
    profiles: { "claude-old": "credential-v2-old", "claude-rows": "credential-v2-rows" },
  });
  const result = { schemaVersion: 1, policy: null, profiles: [
    claudeProfile("acc-old", "credential-v2-old"), claudeProfile("acc-rows", "credential-v2-rows"),
  ], logins: [
    // The response's own 5h report wins over the session row repeating it.
    { credentialGeneration: "credential-v2-old", signedIn: true, usage: servedUsage({
      capturedAtMs: NOW, fiveHour: served(21, NOW + HOUR, NOW),
      otherWindows: [{ name: "session", ...served(22, NOW + HOUR, NOW) },
        { name: "weekly_all", ...served(41, NOW + 2 * DAY, NOW) },
        { name: "seven_day_lantern", ...served(3, NOW + 2 * HOUR, NOW) }] }) },
    // Alone, the rows are the windows over every model.
    { credentialGeneration: "credential-v2-rows", signedIn: true, usage: servedUsage({
      capturedAtMs: NOW, otherWindows: [{ name: "weekly_all", ...served(41, NOW + 2 * DAY, NOW) }] }) },
  ] };
  const human = accountsCommand({ result, home, environment });
  assert.equal(await human.run(), true);
  const rows = human.output.join("\n").split("\n").slice(1, 3);
  assert.equal(rows[0], "  acc-old   claude-old   5h 21% (resets in 1h, 5.3%/h) · weekly 41% (resets in 2d, 8.2%/day) · " +
    "another limit 3% (resets in 2h) · observed <1m ago");
  assert.equal(rows[1], "  acc-rows  claude-rows  weekly 41% (resets in 2d, 8.2%/day) · observed <1m ago");
  assert.ok(!rows.join("").includes("weekly_all") && !rows.join("").includes("session"));
});

test("get shows how fast each window fills and when it fills before it resets", async () => {
  const { home, environment } = localAccountsFixture({
    profiles: { "claude-busy": "credential-v2-busy", "claude-stale": "credential-v2-stale" },
  });
  const result = { schemaVersion: 1, policy: null, profiles: [
    claudeProfile("acc-busy", "credential-v2-busy"), claudeProfile("acc-stale", "credential-v2-stale"),
  ], logins: [
    // 43% one day into the week: at that rate the week fills in about a day and a third.
    { credentialGeneration: "credential-v2-busy", signedIn: true, usage: servedUsage({
      capturedAtMs: NOW, fiveHour: served(10, NOW + 4 * HOUR, NOW), weekly: served(43, NOW + 6 * DAY, NOW),
      modelWeekly: [{ model: "Fable", ...served(90, NOW + 5 * DAY, NOW) }],
      otherWindows: [{ name: "seven_day_lantern", ...served(3, NOW + 2 * HOUR, NOW) }],
      lastCheck: { checkedAtMs: NOW, error: null } }) },
    // Three days ago this login was on pace to fill within the hour.
    { credentialGeneration: "credential-v2-stale", signedIn: true, usage: servedUsage({
      capturedAtMs: NOW - 3 * DAY, weekly: served(99, NOW + DAY, NOW - 3 * DAY),
      lastCheck: { checkedAtMs: NOW - 3 * DAY, error: null } }) },
  ] };
  const human = accountsCommand({ result, home, environment });
  assert.equal(await human.run(), true);
  assert.deepEqual(human.output.join("\n").split("\n").slice(1, 3), [
    "  acc-busy   claude-busy   5h 10% (resets in 4h, 10%/h) · weekly 43% (resets in 6d, 43%/day, full in 1d 7h) · " +
      "weekly Fable 90% (resets in 5d, 45%/day, full in 5h 20m) · another limit 3% (resets in 2h) · " +
      "observed <1m ago",
    "  acc-stale  claude-stale  weekly 99% (resets in 1d, 33%/day, full by now) · observed 3d ago",
  ]);
  const json = accountsCommand({ result, home, environment, args: ["--json"] });
  assert.equal(await json.run(), true);
  const usage = JSON.parse(json.output[0]).registeredAccounts[0].usage;
  assert.deepEqual(usage.weekly, { usedPercent: 43, resetsAtMs: NOW + 6 * DAY,
    pace: { percentPerHour: 43 / 24, fillsAtMs: NOW + Math.round((57 / 43) * DAY) } });
  assert.deepEqual(usage.fiveHour.pace, { percentPerHour: 10, fillsAtMs: null });
  assert.deepEqual(usage.otherWindows, [{ name: "seven_day_lantern", usedPercent: 3, resetsAtMs: NOW + 2 * HOUR,
    pace: null }]);
});

test("a policy name labels its login and its ID is offered first", async () => {
  const { home, environment } = localAccountsFixture({ profiles: { "claude-work": "credential-v2-work" } });
  const named = claudeProfile("acc-work-b", "credential-v2-work");
  const result = { schemaVersion: 1, profiles: [claudeProfile("acc-work-a", "credential-v2-work"), named],
    policy: { schemaVersion: 1, providerId: "claude", revision: 3, enabled: true,
      accounts: [{ profile: named, name: "Work" }], activatedAtMs: 1, updatedAtMs: 2 }, logins: [] };
  const command = accountsCommand({ result, home, environment });
  assert.equal(await command.run(), true);
  assert.deepEqual(command.output.join("\n").split("\n").slice(0, 3), [
    "claude accounts on backend local (automatic recovery: on, revision 3)",
    "  acc-work-b  Work (claude-work)  usage unknown",
    "              same login, also registered as acc-work-a",
  ]);
});

test("get marks each account the recovery list leaves out while recovery switches accounts (#3155)", async () => {
  const { home, environment } = localAccountsFixture({ profiles: { "claude-work": "credential-v2-work",
    "claude-spare": "credential-v2-spare", "claude-team": "credential-v2-team", "claude-pair": "credential-v2-pair" } });
  const result = { schemaVersion: 1, logins: [], profiles: [
    claudeProfile("acc-work-a", "credential-v2-work"), claudeProfile("acc-work-b", "credential-v2-work"),
    claudeProfile("acc-spare", "credential-v2-spare"), claudeProfile("acc-team", "credential-v2-team"),
    claudeProfile("acc-pair-a", "credential-v2-pair"), claudeProfile("acc-pair-b", "credential-v2-pair"),
  ], policy: { schemaVersion: 1, providerId: "claude", revision: 4, enabled: true, accounts: [
    // The list names one login by an alias's credential, and one by its ID
    // under a credential since replaced, as the backend matches either.
    { profile: claudeProfile("acc-work-b", "credential-v2-work"), name: "Work" },
    { profile: claudeProfile("acc-team", "credential-v2-team-old"), name: "Team" },
    // One ID of this login under a replaced credential: an agent on the
    // other ID is held as unlisted.
    { profile: claudeProfile("acc-pair-b", "credential-v2-pair-old"), name: "Pair" },
  ], activatedAtMs: 1, updatedAtMs: 2 } };
  const human = accountsCommand({ result, home, environment });
  assert.equal(await human.run(), true);
  const lines = human.output.join("\n").split("\n");
  assert.deepEqual(lines.slice(0, 7), [
    "claude accounts on backend local (automatic recovery: on, revision 4)",
    "  acc-work-b  Work (claude-work)  usage unknown",
    "              same login, also registered as acc-work-a",
    "  acc-spare   claude-spare        not on the recovery list · usage unknown",
    "  acc-team    Team (claude-team)  usage unknown",
    "  acc-pair-b  Pair (claude-pair)  not on the recovery list · usage unknown",
    "              same login, also registered as acc-pair-a",
  ]);
  assert.equal(lines[7], "An account not on the recovery list is one automatic recovery never moves an agent to, " +
    "and an agent on it stays there at its limit unless dure runs recovery NAME on turned recovery on for that " +
    "agent. dure recovery put changes the list; copy its accounts from get --json.");
  const json = accountsCommand({ result, home, environment, args: ["--json"] });
  assert.equal(await json.run(), true);
  assert.deepEqual(JSON.parse(json.output[0]).registeredAccounts.map(({ referenceId, recoveryListed }) =>
    ({ referenceId, recoveryListed })), [
    { referenceId: "acc-work-b", recoveryListed: true },
    { referenceId: "acc-spare", recoveryListed: false },
    { referenceId: "acc-team", recoveryListed: true },
    { referenceId: "acc-pair-b", recoveryListed: false },
  ]);

  // With switching off, or no policy, the list decides nothing.
  for (const policy of [{ ...result.policy, enabled: false, continueAfterReset: true }, null]) {
    const off = accountsCommand({ result: { ...result, policy }, home, environment });
    assert.equal(await off.run(), true);
    assert.ok(!off.output.join("\n").includes("not on the recovery list"));
    const offJson = accountsCommand({ result: { ...result, policy }, home, environment, args: ["--json"] });
    assert.equal(await offJson.run(), true);
    assert.ok(JSON.parse(offJson.output[0]).registeredAccounts.every(({ recoveryListed }) => recoveryListed === null));
  }
});

test("a remote backend's usage and sign-in come from its host without this computer's profile names", async () => {
  const { home, environment } = localAccountsFixture({ profiles: { "claude-work": "credential-v2-work" } });
  const result = { schemaVersion: 1, policy: null, profiles: [claudeProfile("acc-work-a", "credential-v2-work")],
    logins: [{ credentialGeneration: "credential-v2-work", signedIn: false, usage: servedUsage({
      capturedAtMs: NOW, fiveHour: served(5, NOW + 5 * HOUR - 10 * MINUTE, NOW) }) }] };
  const command = accountsCommand({ result, kind: "ssh", home, environment, args: ["--json"] });
  assert.equal(await command.run(), true);
  assert.deepEqual(JSON.parse(command.output[0]).registeredAccounts, [
    { referenceId: "acc-work-a", aliasReferenceIds: [], credentialGeneration: "credential-v2-work",
      name: null, profileName: null, signedIn: false, usage: {
        fiveHour: { usedPercent: 5, resetsAtMs: NOW + 5 * HOUR - 10 * MINUTE, pace: null }, weekly: null,
        modelWeekly: [],
        otherWindows: [], groupWindows: [], resetWindows: [], observedAtMs: NOW, credits: null, usageResetsAvailable: null, lastCheck: null,
        lastRenewal: null },
      organization: null, agentRan: null, recoveryListed: null },
  ]);
  const human = accountsCommand({ result, kind: "ssh", home, environment });
  assert.equal(await human.run(), true);
  const lines = human.output.join("\n").split("\n");
  assert.equal(lines[1], "  acc-work-a  name unknown  signed out · 5h 5% (resets in 4h 50m) · observed <1m ago");
  // A remote profile directory is not on this computer, so no sign-in command is offered.
  assert.equal(lines[2],
    "Profile directory names are read from this computer, so they are unknown for remote backend shared.");
  assert.ok(!lines.some((line) => line.includes("Sign it in")));
});

test("a backend that does not observe logins is not asked to and reports neither usage nor sign-in", async () => {
  const { home, environment } = localAccountsFixture({ profiles: { "claude-work": "credential-v2-work" } });
  const result = { schemaVersion: 1, policy: null, profiles: [claudeProfile("acc-work-a", "credential-v2-work")] };
  const command = accountsCommand({ result, kind: "ssh", home, environment,
    capabilities: ["account_recovery.v1"] });
  assert.equal(await command.run(), true);
  assert.deepEqual(command.requests.map(({ body }) => body), [{ schemaVersion: 1, providerId: "claude" }]);
  assert.deepEqual(command.output.join("\n").split("\n").slice(1, 4), [
    "  acc-work-a  name unknown  usage unknown",
    "Usage and sign-in checks are unknown because backend shared does not report them; update Dure on its host.",
    "Profile directory names are read from this computer, so they are unknown for remote backend shared.",
  ]);
});

test("a login an agent found signed out reads as signed out on any backend", async () => {
  const { home, environment } = localAccountsFixture({ profiles: { "claude-work": "credential-v2-work" } });
  const result = { schemaVersion: 1, policy: null,
    profiles: [claudeProfile("acc-work-a", "credential-v2-work"), claudeProfile("acc-other", "credential-v2-other")],
    signedOut: [{ profile: claudeProfile("acc-work-a", "credential-v2-work"), signedOutAtMs: NOW - HOUR },
      { profile: { providerId: "codex", credentialGeneration: "credential-v2-other" }, signedOutAtMs: NOW }],
    // The backend's host still holds a login that looks valid.
    logins: [{ credentialGeneration: "credential-v2-work", signedIn: true, usage: null }] };
  for (const kind of ["local", "ssh"]) {
    for (const capabilities of [["account_recovery.v1", LOGIN_OBSERVATION_CAPABILITY], ["account_recovery.v1"]]) {
      const command = accountsCommand({ result: capabilities.length === 2 ? result
        : { ...result, logins: undefined }, kind, home, environment, args: ["--json"], capabilities });
      assert.equal(await command.run(), true);
      assert.deepEqual(JSON.parse(command.output[0]).registeredAccounts.map(({ referenceId, signedIn }) =>
        ({ referenceId, signedIn })), [
        { referenceId: "acc-work-a", signedIn: false },
        { referenceId: "acc-other", signedIn: null },
      ], kind);
    }
  }
  const human = accountsCommand({ result, kind: "ssh", home, environment });
  assert.equal(await human.run(), true);
  const signedOutTime = signedOutClock(NOW - HOUR);
  assert.match(
    human.output.join("\n"),
    new RegExp(
      `acc-work-a {2}name unknown {2}signed out since ${signedOutTime.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}\\n {14}Claude Code refused the sign-in`,
    ),
  );
  const jsonAccount = JSON.parse(
    (await (async () => {
      const cmd = accountsCommand({ result, kind: "ssh", home, environment, args: ["--json"] });
      assert.equal(await cmd.run(), true);
      return cmd.output[0];
    })()),
  ).registeredAccounts[0];
  assert.deepEqual(jsonAccount.signedOut, { sinceMs: NOW - HOUR, lastSeen: "login_refused" });
});

test("accounts list says when a sign-in ends once within a week and exposes loginExpiresAtMs in json", async () => {
  const soon = NOW + 3 * DAY;
  const far = NOW + 10 * DAY;
  const soonDate = new Intl.DateTimeFormat("en-US", { month: "long", day: "numeric" }).format(new Date(soon));
  const { home, environment } = localAccountsFixture({
    profiles: { "claude-soon": "credential-v2-soon", "claude-far": "credential-v2-far" },
  });
  const result = {
    schemaVersion: 1,
    policy: null,
    signedOut: [],
    profiles: [
      claudeProfile("acc-soon", "credential-v2-soon"),
      claudeProfile("acc-far", "credential-v2-far"),
    ],
    logins: [
      { credentialGeneration: "credential-v2-soon", signedIn: true, loginExpiresAtMs: soon, usage: null },
      { credentialGeneration: "credential-v2-far", signedIn: true, loginExpiresAtMs: far, usage: null },
    ],
  };
  const human = accountsCommand({ result, kind: "local", home, environment });
  assert.equal(await human.run(), true);
  const text = human.output.join("\n");
  assert.match(text, new RegExp(`acc-soon\\s+claude-soon\\s+sign-in ends ${soonDate} · usage unknown`));
  assert.match(text, /acc-far\s+claude-far\s+usage unknown/);
  assert.doesNotMatch(text, /acc-far.*sign-in ends/);

  const jsonCmd = accountsCommand({ result, kind: "local", home, environment, args: ["--json"] });
  assert.equal(await jsonCmd.run(), true);
  assert.deepEqual(
    JSON.parse(jsonCmd.output[0]).registeredAccounts.map(({ referenceId, loginExpiresAtMs }) => ({
      referenceId,
      loginExpiresAtMs,
    })),
    [
      { referenceId: "acc-soon", loginExpiresAtMs: soon },
      { referenceId: "acc-far", loginExpiresAtMs: far },
    ],
  );
});

test("accounts list discloses blocked account folders in text and json (#5218)", async () => {
  const { home, environment } = localAccountsFixture();
  const result = {
    schemaVersion: 1,
    policy: null,
    signedOut: [],
    profiles: [
      claudeProfile("acc-blocked", "credential-v2-blocked"),
      claudeProfile("acc-wrong-target", "credential-v2-target"),
      claudeProfile("acc-clean", "credential-v2-clean"),
    ],
    blockedProfiles: [
      {
        providerId: "claude",
        referenceId: "acc-blocked",
        credentialGeneration: "credential-v2-blocked",
        check: "credential_overlay_wrong_type",
        entries: ["plugins", "sessions"],
      },
      {
        providerId: "claude",
        referenceId: "acc-wrong-target",
        credentialGeneration: "credential-v2-target",
        check: "credential_overlay_wrong_target",
        entries: ["plugins", "sessions"],
        more: 2,
      },
      // Malformed entry names are ignored so arbitrary backend strings never surface.
      {
        providerId: "claude",
        referenceId: "acc-clean",
        credentialGeneration: "credential-v2-clean",
        check: "credential_overlay_wrong_type",
        entries: ["../escape"],
      },
    ],
    logins: [
      { credentialGeneration: "credential-v2-blocked", signedIn: true, usage: null },
      { credentialGeneration: "credential-v2-target", signedIn: true, usage: null },
      { credentialGeneration: "credential-v2-clean", signedIn: true, usage: null },
    ],
  };
  const human = accountsCommand({ result, kind: "ssh", home, environment });
  assert.equal(await human.run(), true);
  const text = human.output.join("\n");
  assert.match(text, /acc-blocked\s+name unknown\s+folder conflict · usage unknown/);
  assert.ok(text.includes("The account folder has its own plugins and sessions where Dure links the shared ones from the provider's home; leave them intact; use another account or add a new one."));
  assert.ok(text.includes("The account folder has its own plugins, sessions and 2 more where Dure links the shared ones from the provider's home; leave them intact; use another account or add a new one."));
  assert.ok(text.includes("Sign in separately: dure accounts add claude --backend shared --name <new-name>."));
  assert.ok(text.includes("Forget this ID: dure accounts forget claude --account acc-blocked --backend shared."));
  assert.doesNotMatch(text, /acc-clean.*folder conflict/);
  assert.ok(!text.includes("../escape"));

  const jsonCmd = accountsCommand({ result, kind: "ssh", home, environment, args: ["--json"] });
  assert.equal(await jsonCmd.run(), true);
  const accounts = JSON.parse(jsonCmd.output[0]).registeredAccounts;
  assert.deepEqual(accounts[0].blockedFolder, {
    check: "credential_overlay_wrong_type",
    names: ["plugins", "sessions"],
    more: 0,
  });
  assert.deepEqual(accounts[1].blockedFolder, {
    check: "credential_overlay_wrong_target",
    names: ["plugins", "sessions"],
    more: 2,
  });
  assert.equal(accounts[2].blockedFolder, undefined);
});

test("unreadable or ambiguous markers and malformed observations leave the name or usage unknown", async () => {
  const { home, environment } = localAccountsFixture({
    profiles: { "claude-work": "credential-v2-work", "claude-copy": "credential-v2-work" },
  });
  mkdirSync(join(home, ".dure", "accounts", "claude-solo"), { mode: 0o700 });
  writeFileSync(join(home, ".dure", "accounts", "claude-solo", ".dure-profile-generation-v1"),
    "credential-v2-solo");
  const result = { schemaVersion: 1, policy: null, profiles: [
    claudeProfile("acc-solo", "credential-v2-solo"), claudeProfile("acc-work", "credential-v2-work")],
  logins: [
    { credentialGeneration: "credential-v2-solo", signedIn: "yes", usage: "full" },
    { credentialGeneration: "credential-v2-work", signedIn: true, usage: servedUsage({
      capturedAtMs: "now", fiveHour: { usedPercent: "42" }, weekly: served(30, "soon", NOW),
      modelWeekly: [{ model: 7, ...served(100, NOW + HOUR, NOW) }, null],
      otherWindows: "none", credits: "lots", usageResetsAvailable: -1.5,
      lastCheck: { checkedAtMs: null, error: "x" } }) },
  ] };
  const command = accountsCommand({ result, home, environment, args: ["--json"] });
  assert.equal(await command.run(), true);
  assert.deepEqual(JSON.parse(command.output[0]).registeredAccounts.map(({ referenceId, profileName, signedIn,
    usage }) => ({ referenceId, profileName, signedIn, usage })), [
    // A marker without its terminating newline is incomplete.
    { referenceId: "acc-solo", profileName: null, signedIn: null, usage: null },
    // Two directories claiming one generation are ambiguous.
    { referenceId: "acc-work", profileName: null, signedIn: true, usage: { fiveHour: null,
      weekly: { usedPercent: 30, resetsAtMs: null, pace: null }, modelWeekly: [], otherWindows: [],
      groupWindows: [], resetWindows: [], observedAtMs: null, credits: null, usageResetsAvailable: null, lastCheck: null,
      lastRenewal: null } },
  ]);
});

test("get on a backend that predates accounts add points only to registering a login", async () => {
  const command = accountsCommand({ result: { schemaVersion: 1, policy: null, signedOut: [], profiles: [],
    logins: [] }, capabilities: ["account_recovery.v1", LOGIN_OBSERVATION_CAPABILITY] });
  assert.equal(await command.run(), true);
  assert.equal(command.output.join("\n").split("\n").at(-1), "Add a login signed in on this backend's host: " +
    "dure accounts register claude --dir NAME --backend local (see dure accounts help)");
});

test("a signed-out local login is shown with how to sign its profile directory in again", async () => {
  const { home, environment } = localAccountsFixture({
    profiles: { "claude-file": "credential-v2-file", "claude-keychain": "credential-v2-keychain",
      "claude-out": "credential-v2-out", "claude-locked": "credential-v2-locked" },
  });
  const result = { schemaVersion: 1, policy: null, profiles: [
    claudeProfile("acc-file", "credential-v2-file"), claudeProfile("acc-keychain", "credential-v2-keychain"),
    claudeProfile("acc-out", "credential-v2-out"), claudeProfile("acc-locked", "credential-v2-locked"),
    claudeProfile("acc-unmatched", "credential-v2-elsewhere"),
  ], logins: [
    { credentialGeneration: "credential-v2-file", signedIn: true, usage: null },
    { credentialGeneration: "credential-v2-keychain", signedIn: true, usage: null },
    // The cache outlives the sign-out; it must not read as quota to spend.
    { credentialGeneration: "credential-v2-out", signedIn: false, usage: servedUsage({
      capturedAtMs: NOW - 3 * HOUR, weekly: served(12, NOW + 30 * HOUR, NOW - 3 * HOUR) }) },
    // Only a confirmed absence is signed out.
    { credentialGeneration: "credential-v2-locked", signedIn: null, usage: null },
  ] };
  const human = accountsCommand({ result, home, environment });
  assert.equal(await human.run(), true);
  assert.equal(human.output.join("\n"), [
    "claude accounts on backend local (automatic recovery: not configured)",
    "  acc-file       claude-file      usage unknown",
    "  acc-keychain   claude-keychain  usage unknown",
    "  acc-out        claude-out       signed out · weekly 12% (resets in 1d 6h, 2.1%/day) · observed 3h ago",
    "  acc-locked     claude-locked    usage unknown",
    "  acc-unmatched  name unknown     usage unknown",
    "A signed-out login stops at the provider's sign-in screen. Sign it in on this computer first:",
    "  CLAUDE_CONFIG_DIR=~/.dure/accounts/claude-out claude auth login",
    "Switch with: dure runs switch-account RUN --account NAME, or an account ID. Any ID of one login selects the same credential.",
    "Use the provider's default login, which needs no registration: dure runs switch-account RUN --account default --confirm-restart",
    "Sign claude in on this backend's host: dure accounts add claude --backend local (see dure accounts help)",
  ].join("\n"));
  const json = accountsCommand({ result, home, environment, args: ["--json"] });
  assert.equal(await json.run(), true);
  assert.deepEqual(JSON.parse(json.output[0]).registeredAccounts.map(({ referenceId, signedIn }) =>
    ({ referenceId, signedIn })), [
    { referenceId: "acc-file", signedIn: true },
    { referenceId: "acc-keychain", signedIn: true },
    { referenceId: "acc-out", signedIn: false },
    { referenceId: "acc-locked", signedIn: null },
    { referenceId: "acc-unmatched", signedIn: null },
  ]);
  // A Dure home outside HOME is named by its full path.
  const moved = localAccountsFixture({ profiles: { "claude-out": "credential-v2-out" } });
  const outside = accountsCommand({ result, home: join(moved.home, "user"),
    environment: { DURE_HOME: join(moved.home, ".dure") } });
  assert.equal(await outside.run(), true);
  assert.ok(outside.output.join("\n").includes(
    `  CLAUDE_CONFIG_DIR=${join(moved.home, ".dure", "accounts", "claude-out")} claude auth login`));
});

test("the login the backend serves is presented as the control plane's test table pins it", async () => {
  const login = JSON.parse(readFileSync(new URL(
    "../crates/dure-app/control-plane/testdata/registered-login-observation-v1.json", import.meta.url), "utf8"));
  const result = { schemaVersion: 1, policy: null, profiles: [claudeProfile("acc-work", login.credentialGeneration)],
    logins: [login] };
  const now = 2_000_000_000_000;
  const run = async (args, capabilities = [LOGIN_OBSERVATION_CAPABILITY]) => {
    const output = [];
    assert.equal(await runRecoveryCommand(["get", "claude", ...args], {
      resolveBackend: async () => ({ profile: { id: "shared", transport: { kind: "ssh" },
        expected: { capabilities } }, transportOptions: {} }),
      requestBackend: async () => ({ result }), output: (text) => output.push(text),
      environment: {}, homeDirectory: "/nonexistent", now: () => now,
    }), true);
    return output.join("\n");
  };
  const usage = "weekly 40% " +
    "(reset time unknown) · weekly Fable 100% (resets in 1m) · another limit 3% (resets in 1m) · " +
    "weekly Opus reset <1m ago · " +
    "unlimited credits · usage resets 1 · observed 1m ago · check failed <1m ago (rate limited)";
  // A backend that predates the organization boundary reports no organization.
  assert.equal((await run([])).split("\n")[1], `  acc-work  name unknown  signed out · ${usage}`);
  const bounded = (await run([], [LOGIN_OBSERVATION_CAPABILITY, RECOVERY_BOUNDARY_CAPABILITY])).split("\n");
  assert.equal(bounded[1], `  acc-work  name unknown  signed out · organization Example Team (claude_team) · ${usage}`);
  assert.ok(bounded.some((line) => line.startsWith("Automatic recovery moves an agent only within a recovery group")));
  assert.deepEqual(JSON.parse(await run(["--json"])).registeredAccounts[0].organization,
    { id: "org-work", name: "Example Team", plan: "claude_team", kind: "company" });
  assert.deepEqual(JSON.parse(await run(["--json"])).registeredAccounts[0].usage, {
    fiveHour: null, weekly: { usedPercent: 40, resetsAtMs: null, pace: null },
    modelWeekly: [{ model: "Fable", usedPercent: 100, resetsAtMs: now + MINUTE, pace: null }],
    otherWindows: [{ name: "seven_day_lantern", usedPercent: 3, resetsAtMs: now + MINUTE, pace: null }],
    groupWindows: [], resetWindows: [{ kind: "modelWeekly", name: "Opus", resetAtMs: now - 30_000 }],
    observedAtMs: now - MINUTE, credits: { unlimited: true, balance: null }, usageResetsAvailable: 1,
    lastCheck: { checkedAtMs: now, error: "claude_usage_rate_limited" },
    lastRenewal: { requestedAtMs: now - 30_000, outcome: "stillExpired", exitCode: 0, error: null } });
});

test("an invalid backend result is printed unchanged instead of summarized", async () => {
  const result = { schemaVersion: 1, policy: null, profiles: "unavailable" };
  const command = accountsCommand({ result, home: "/nonexistent", environment: {} });
  assert.equal(await command.run(), true);
  assert.deepEqual(command.output.map((text) => JSON.parse(text)), [result]);
});

test("codex usage is the backend's reading for any of the login's account IDs", async () => {
  const { home, environment } = localAccountsFixture({ profiles: { "codex-work": "credential-v2-codex" } });
  // The latest successful snapshot is retained when a later probe fails.
  const captured = NOW - 5 * MINUTE;
  const result = { schemaVersion: 1, policy: null, profiles: [
    codexProfile("acc-codex-new", "credential-v2-codex"), codexProfile("acc-codex-old", "credential-v2-codex"),
  ], logins: [{ credentialGeneration: "credential-v2-codex", signedIn: null, usage: servedUsage({
    capturedAtMs: captured, weekly: served(27.5, NOW + 26 * HOUR, captured),
    lastCheck: { checkedAtMs: NOW, error: "codex_usage_probe_failed" } }) }] };
  const command = accountsCommand({ result, home, environment, provider: "codex" });
  assert.equal(await command.run(), true);
  assert.equal(command.output.join("\n").split("\n")[1],
    "  acc-codex-new  codex-work  weekly 28% (resets in 1d 2h, 4.7%/day) · observed 5m ago · " +
    "check failed <1m ago (codex_usage_probe_failed)");
});

test("codex usage explains a full weekly window that keeps working and a failed account check", async () => {
  const { home, environment } = localAccountsFixture({ profiles: {
    "codex-full": "credential-v2-full", "codex-fresh": "credential-v2-fresh",
    "codex-signed-out": "credential-v2-signed-out", "codex-failing": "credential-v2-failing",
    "codex-expired": "credential-v2-expired" } });
  const read = NOW - 3 * MINUTE;
  const old = NOW - 3 * DAY;
  const result = { schemaVersion: 1, policy: null, profiles: [
    codexProfile("acc-full", "credential-v2-full"), codexProfile("acc-fresh", "credential-v2-fresh"),
    codexProfile("acc-signed-out", "credential-v2-signed-out"), codexProfile("acc-failing", "credential-v2-failing"),
    codexProfile("acc-expired", "credential-v2-expired"),
  ], logins: [
    // Codex reports only a weekly window; purchased credits continue past it.
    { credentialGeneration: "credential-v2-full", signedIn: null, usage: servedUsage({
      capturedAtMs: read, weekly: served(100, NOW + 110 * HOUR, read),
      credits: { unlimited: false, balance: 40147.943681 }, usageResetsAvailable: 2,
      lastCheck: { checkedAtMs: read, error: null } }) },
    { credentialGeneration: "credential-v2-fresh", signedIn: null, usage: servedUsage({
      capturedAtMs: read, weekly: served(1, NOW + 167 * HOUR, read),
      credits: { unlimited: false, balance: 0 }, usageResetsAvailable: 0,
      lastCheck: { checkedAtMs: read, error: null } }) },
    // A profile that never produced a reading still reports why, and the
    // backend reads that check as signed out.
    { credentialGeneration: "credential-v2-signed-out", signedIn: false, usage: servedUsage({
      lastCheck: { checkedAtMs: NOW - 2 * MINUTE, error: "codex_usage_not_signed_in" } }) },
    // A later failure keeps the last reading and says the check failed.
    { credentialGeneration: "credential-v2-failing", signedIn: null, usage: servedUsage({
      capturedAtMs: old, weekly: served(0, NOW + 4 * DAY, old), credits: { unlimited: true, balance: null },
      usageResetsAvailable: 1, lastCheck: { checkedAtMs: NOW - 2 * MINUTE, error: "codex_usage_unavailable" } }) },
    // A stored login Codex can no longer refresh (#2379): the backend reads
    // that check as signed out, and serves no window of a reading older
    // than the window.
    { credentialGeneration: "credential-v2-expired", signedIn: false, usage: servedUsage({
      capturedAtMs: NOW - 9 * DAY, lastCheck: { checkedAtMs: NOW - 6 * MINUTE, error: "codex_usage_login_expired" } }) },
  ] };
  const run = async (args) => {
    const command = accountsCommand({ result, home, environment, args, provider: "codex" });
    assert.equal(await command.run(), true);
    return command.output.join("\n");
  };
  assert.deepEqual((await run([])).split("\n").slice(1, 11), [
    "  acc-full        codex-full        weekly 100% (resets in 4d 14h) · credits 40,147.94 · usage resets 2 · observed 3m ago",
    "  acc-fresh       codex-fresh       weekly 1% (resets in 6d 23h) · observed 3m ago",
    `  acc-signed-out  codex-signed-out  signed out since ${signedOutClock(NOW - 2 * MINUTE)}`,
    "                  No sign-in is stored for it",
    "  acc-failing     codex-failing     weekly 0% (resets in 4d) · unlimited credits · usage resets 1 · observed 3d ago · " +
      "check failed 2m ago (codex_usage_unavailable)",
    `  acc-expired     codex-expired     signed out since ${signedOutClock(NOW - 6 * MINUTE)} · observed 9d ago`,
    "                  The sign-in expired",
    "A signed-out login stops at the provider's sign-in screen. Sign it in on this computer first:",
    "  CODEX_HOME=~/.dure/accounts/codex-signed-out dure accounts login codex",
    "  CODEX_HOME=~/.dure/accounts/codex-expired dure accounts login codex",
  ]);
  const accounts = JSON.parse(await run(["--json"])).registeredAccounts;
  assert.deepEqual(accounts.map(({ signedIn }) => signedIn), [null, null, false, null, false]);
  const usage = accounts.map((account) => account.usage);
  assert.deepEqual(usage[0], { fiveHour: null,
    weekly: { usedPercent: 100, resetsAtMs: NOW + 110 * HOUR, pace: null },
    modelWeekly: [], otherWindows: [], groupWindows: [], resetWindows: [],
    observedAtMs: read, credits: { unlimited: false, balance: 40147.943681 },
    usageResetsAvailable: 2, lastCheck: { checkedAtMs: read, error: null }, lastRenewal: null });
  assert.deepEqual(usage[2], { fiveHour: null, weekly: null, modelWeekly: [], otherWindows: [],
    groupWindows: [], resetWindows: [], observedAtMs: null, credits: null,
    usageResetsAvailable: null, lastCheck: { checkedAtMs: NOW - 2 * MINUTE, error: "codex_usage_not_signed_in" },
    lastRenewal: null });
  assert.equal(usage[4].weekly, null);
});

test("an Antigravity account lists each quota by its group of models and window", async () => {
  const { home, environment } = localAccountsFixture({ profiles: { "antigravity-gem": "credential-v2-gem" } });
  const read = NOW - 3 * MINUTE;
  const result = { schemaVersion: 1, policy: null, profiles: [
    { schemaVersion: 1, providerId: "antigravity", referenceId: "acc-gem", credentialGeneration: "credential-v2-gem" },
  ], logins: [
    { credentialGeneration: "credential-v2-gem", signedIn: null, usage: {
      ...servedUsage({ capturedAtMs: read, lastCheck: { checkedAtMs: read, error: null } }),
      groupWindows: [
        { group: "Gemini Models", window: "5h", ...served(30, NOW + HOUR, read) },
        { group: "Claude and GPT models", window: "weekly", ...served(0, null, read) },
        { group: 7, window: "5h", ...served(1, null, read) },
      ] } },
  ] };
  const run = async (args) => {
    const command = accountsCommand({ result, home, environment, args, provider: "antigravity" });
    assert.equal(await command.run(), true);
    return command.output.join("\n");
  };
  // Only names a backend serves fit to show reach the line; a malformed
  // window is left out.
  assert.deepEqual((await run([])).split("\n").slice(1, 2), [
    "  acc-gem  antigravity-gem  Gemini Models 5h 30% (resets in 1h, 7.6%/h) · Claude and GPT models weekly 0% " +
      "(reset time unknown) · observed 3m ago",
  ]);
  assert.deepEqual(JSON.parse(await run(["--json"])).registeredAccounts[0].usage.groupWindows, [
    // A known window is paced like the 5h one: 30% over the 3h 57m it had run when read.
    { group: "Gemini Models", window: "5h", usedPercent: 30, resetsAtMs: NOW + HOUR,
      pace: { percentPerHour: (30 * HOUR) / (237 * MINUTE), fillsAtMs: null } },
    { group: "Claude and GPT models", window: "weekly", usedPercent: 0, resetsAtMs: null, pace: null },
  ]);
});
