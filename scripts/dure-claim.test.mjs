import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import {
  CLAIM_OVERLAP_EXIT_CODE,
  formatClaimList,
  inspectRepository,
  normalizeClaimPaths,
  parseClaimCommand,
  runClaimCommand,
} from "../cli/lib/claim-command.mjs";

function git(cwd, ...args) {
  return execFileSync(
    "git",
    ["-c", "user.name=Dure Test", "-c", "user.email=test@example.invalid", ...args],
    { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] },
  );
}

let root;
let main;
let worktree;
let repository;

beforeAll(() => {
  root = realpathSync(mkdtempSync(join(tmpdir(), "dure-claim-")));
  main = join(root, "repo");
  worktree = join(root, "repo-engine");
  mkdirSync(join(main, "Sources", "Engine"), { recursive: true });
  git(main, "init", "--quiet", "--initial-branch=main");
  git(main, "commit", "--quiet", "--allow-empty", "-m", "init");
  git(main, "worktree", "add", "--quiet", "-b", "agent/engine-2", worktree);
  mkdirSync(join(worktree, "Sources", "Engine"), { recursive: true });
  repository = join(main, ".git");
});

afterAll(() => {
  rmSync(root, { recursive: true, force: true });
});

const record = (claim, updatedAtMs = 1_000) => ({
  schemaVersion: 1,
  claim: { repository, paths: [], ...claim },
  claimedAtMs: updatedAtMs,
  updatedAtMs,
});

const perIssue = "work_claim.per_issue.v1";

/** `result` is the backend's answer, or a function of the operation and body. */
function harness(result, { environment = {}, cwd = worktree, now = 61_000, legacy = false } = {}) {
  const requestBackend = vi.fn(async (_profile, { operation, body }) => ({
    result: typeof result === "function" ? result(operation, body) : result,
  }));
  const resolveBackend = vi.fn(async ({ backend = "local" }) => ({
    profile: { id: backend, expected: { capabilities: legacy ? ["work_claim.v1"] : ["work_claim.v1", perIssue] } },
    transportOptions: { deadlineMs: 2_500 },
  }));
  const output = vi.fn();
  const errorOutput = vi.fn();
  return {
    requestBackend,
    resolveBackend,
    output,
    errorOutput,
    run: (command, args) =>
      runClaimCommand(command, args, {
        resolveBackend,
        requestBackend,
        environment,
        cwd,
        now: () => now,
        output,
        errorOutput,
      }),
    text: () => output.mock.calls.map(([line]) => line).join("\n"),
    body: () => requestBackend.mock.calls[0][1],
    requests: () => requestBackend.mock.calls.map(([, { operation, body }]) => [operation, body]),
  };
}

describe("dure claim parsing", () => {
  it("collects a holder and several patterns until the next option", () => {
    expect(
      parseClaimCommand("claim", [
        "engine-2",
        "--paths",
        "Sources/Engine/**",
        "Docs/engine.md",
        "--issue",
        "#2",
        "--check",
      ]),
    ).toMatchObject({
      action: "check",
      holder: "engine-2",
      issue: "#2",
      paths: ["Sources/Engine/**", "Docs/engine.md"],
    });
    expect(parseClaimCommand("claim", ["--release"])).toMatchObject({
      action: "release",
      holder: undefined,
    });
    expect(parseClaimCommand("claims", ["--all", "--json"])).toMatchObject({
      action: "list",
      all: true,
      json: true,
    });
    expect(parseClaimCommand("claims", ["--help"])).toEqual({ action: "help" });
  });

  it("names the value missing from a claim", () => {
    expect(() => parseClaimCommand("claim", ["--paths"])).toThrow(/^--paths needs at least one pattern\.$/u);
    expect(() => parseClaimCommand("claim", ["--issue"])).toThrow(/^--issue needs an issue number\.$/u);
  });

  it.each([
    ["claim", ["--issue", "1", "--issue", "2"]],
    ["claim", ["a", "b", "--issue", "1"]],
    ["claim", ["", "--issue", "1"]],
    ["claim", ["--release", " "]],
    ["claim", ["--release", "--issue", "#"]],
    ["claim", ["--release", "--paths", "src"]],
    ["claim", ["--all"]],
    ["claim", ["--frobnicate"]],
    ["claims", ["--paths", "src"]],
    ["claims", ["engine-2"]],
    ["claims", ["--all", "--repo", "."]],
  ])("refuses %s %j", (command, args) => {
    expect(() => parseClaimCommand(command, args)).toThrow(/dure claim/u);
  });
});

describe("repository identity and patterns", () => {
  it("gives every worktree of one repository the same identity", () => {
    const fromMain = inspectRepository(main);
    const fromWorktree = inspectRepository(join(worktree, "Sources"));
    expect(fromMain).toMatchObject({ repository, root: main, prefix: "", branch: "main" });
    expect(fromWorktree).toMatchObject({
      repository,
      root: worktree,
      prefix: "Sources/",
      branch: "agent/engine-2",
    });
    expect(inspectRepository(root)).toBeNull();
  });

  it("makes patterns relative to the repository root", () => {
    const checkout = { root: worktree, prefix: "Sources/" };
    expect(
      normalizeClaimPaths(
        ["Engine/**", "./Engine/**", "Engine/", "../Docs/*.md", join(worktree, "README.md"), ".."],
        checkout,
        "darwin",
      ),
    ).toEqual(["Sources/Engine/**", "Sources/Engine", "Docs/*.md", "README.md", "**"]);
    expect(normalizeClaimPaths(["Engine\\Core"], checkout, "win32")).toEqual([
      "Sources/Engine/Core",
    ]);
    expect(() => normalizeClaimPaths(["../../outside"], checkout, "darwin")).toThrow(
      /outside the repository/u,
    );
    expect(() => normalizeClaimPaths([join(root, "elsewhere")], checkout, "darwin")).toThrow(
      /outside the checkout/u,
    );
  });
});

describe("dure claim", () => {
  it("releases only the requested issue and names every claim when releasing all", async () => {
    const first = record({ holder: "lead", issue: "1" });
    const second = record({ holder: "lead", issue: "2" });
    const one = harness({ released: first });
    expect(await one.run("claim", ["lead", "--release", "--issue", "#1"])).toBe(0);
    expect(one.body()).toEqual({
      operation: "work_claim.release", requiredCapabilities: ["work_claim.v1", perIssue],
      body: { schemaVersion: 1, repository, holder: "lead", issue: "1" },
    });
    expect(one.text()).toContain("lead (#1)");
    const all = harness({ released: second, releasedClaims: [second, first] });
    expect(await all.run("claim", ["lead", "--release"])).toBe(0);
    expect(all.text()).toContain("lead (#1)");
    expect(all.text()).toContain("lead (#2)");
    expect(all.body().body).toEqual({ schemaVersion: 1, repository, holder: "lead" });
  });

  it("never falls back to someone else's checkout claim on a missing issue", async () => {
    const run = harness({ released: null }, { environment: { HMUX_SESSION_ID: "lead" } });
    expect(await run.run("claim", ["--release", "--issue", "2"])).toBe(0);
    expect(run.text()).toMatch(/no claim.*#2/iu);
    expect(run.requestBackend).toHaveBeenCalledOnce();
  });

  it("warns of replacement and checks the exact issue before an old backend releases", async () => {
    const previous = record({ holder: "lead", issue: "1" });
    const legacy = () => harness((operation, body) => {
      if (operation === "work_claim.list") return { claims: [previous], complete: true };
      if (operation === "work_claim.release") return { released: previous };
      return { recorded: true, claim: record(body.claim), overlaps: [] };
    }, { legacy: true });
    const put = legacy();
    expect(await put.run("claim", ["lead", "--issue", "2"])).toBe(0);
    expect(put.errorOutput).toHaveBeenCalledWith(expect.stringMatching(/only one claim.*replaced.*#1/iu));
    expect(put.requests()[1]).toEqual(["work_claim.put", {
      schemaVersion: 1, dryRun: false, claim: { repository, holder: "lead", issue: "2", paths: [] },
    }]);
    const miss = legacy();
    expect(await miss.run("claim", ["lead", "--release", "--issue", "2"])).toBe(0);
    expect(miss.text()).toMatch(/no claim.*#2/iu);
    expect(miss.requests()).toEqual([["work_claim.list", { schemaVersion: 1, repository }]]);
    const hit = legacy();
    expect(await hit.run("claim", ["lead", "--release", "--issue", "1"])).toBe(0);
    expect(hit.requests()[1]).toEqual(["work_claim.release", { schemaVersion: 1, repository, holder: "lead" }]);
    expect(hit.text()).toContain("lead (#1)");
    const same = legacy();
    expect(await same.run("claim", ["lead", "--issue", "#1", "--json"])).toBe(0);
    expect(same.errorOutput).not.toHaveBeenCalled();
    expect(JSON.parse(same.text()).claim.claim.issue).toBe("1");
  });

  it("declines a legacy release when a partial list cannot confirm the issue", async () => {
    const run = harness({ claims: [], complete: false }, { legacy: true });
    expect(await run.run("claim", ["lead", "--release", "--issue", "42"])).toBe(0);
    expect(run.text()).toMatch(/incomplete.*nothing was released/iu);
    expect(run.requestBackend).toHaveBeenCalledOnce();
  });

  it("accepts a backend agent ID beside the claim in put and list answers", async () => {
    const claim = { ...record({ holder: "1290", branch: "topic" }), agentId: "agent-chat" };
    const put = harness({ schemaVersion: 1, claim, recorded: true, overlaps: [] });
    expect(await put.run("claim", ["1290", "--branch", "topic"])).toBe(0);
    expect(put.text()).toContain("Claimed for 1290");
    const list = harness({ schemaVersion: 1, claims: [claim], complete: true });
    expect(await list.run("claims", [])).toBe(0);
    expect(list.text()).toContain("1290 (branch topic)");
  });

  it("uses a Chat's agent ID only as a default holder without inventing a terminal session", async () => {
    const environment = { DURE_AGENT_ID: "agent-chat" };
    const run = harness({ claim: record({ holder: "agent-chat" }), recorded: true, overlaps: [] }, { environment });
    expect(await run.run("claim", ["--issue", "1290", "--branch", "topic"])).toBe(0);
    expect(run.body().body).toEqual({
      schemaVersion: 1, dryRun: false, keepOtherIssues: true,
      claim: { repository, holder: "agent-chat", issue: "1290", branch: "topic", worktree, paths: [] },
    });
    const release = harness({ released: record({ holder: "agent-chat" }) }, { environment });
    expect(await release.run("claim", ["--release"])).toBe(0);
    expect(release.body().body).toEqual({ schemaVersion: 1, repository, holder: "agent-chat" });
  });

  it("keeps the named holder and v1 wire shape inside a managed Chat", async () => {
    const run = harness({ claim: record({ holder: "1290" }), recorded: true, overlaps: [] }, {
      environment: { DURE_AGENT_ID: "agent-chat", HMUX_SESSION_ID: "relay", HMUX_WORKSPACE_ID: "w" },
    });
    expect(await run.run("claim", ["1290", "--branch", "topic"])).toBe(0);
    expect(run.body().body).toEqual({
      schemaVersion: 1, dryRun: false, claim: { repository, holder: "1290", branch: "topic", paths: [] },
    });
  });

  it("claims for the current session with its branch and worktree and reports overlaps", async () => {
    const held = record({
      holder: "engine-1",
      issue: "2",
      branch: "agent/engine-1",
      paths: ["Sources/Engine/Core"],
    });
    const run = harness(
      {
        schemaVersion: 1,
        claim: record({ holder: "session-a" }),
        recorded: true,
        overlaps: [
          {
            held,
            reasons: ["issue", "paths"],
            paths: [{ mine: "Sources/Engine/**", theirs: "Sources/Engine/Core" }],
          },
        ],
      },
      {
        environment: { HMUX_SESSION_ID: "session-a", HMUX_WORKSPACE_ID: "workspace-a" },
        cwd: join(worktree, "Sources"),
      },
    );
    expect(
      await run.run("claim", ["--issue", "#2", "--paths", "Engine/**", "--note", "parser"]),
    ).toBe(CLAIM_OVERLAP_EXIT_CODE);
    expect(run.resolveBackend).toHaveBeenCalledWith({ backend: undefined, backendSpecified: false });
    expect(run.requestBackend).toHaveBeenCalledExactlyOnceWith(
      { id: "local", expected: { capabilities: ["work_claim.v1", perIssue] } },
      {
        operation: "work_claim.put",
        requiredCapabilities: ["work_claim.v1", perIssue],
        body: {
          schemaVersion: 1,
          dryRun: false,
          keepOtherIssues: true,
          claim: {
            repository,
            holder: "session-a",
            sessionId: "session-a",
            workspaceId: "workspace-a",
            issue: "2",
            branch: "agent/engine-2",
            worktree,
            paths: ["Sources/Engine/**"],
            note: "parser",
          },
        },
      },
      { deadlineMs: 2_500 },
    );
    expect(run.text()).toContain(`Claimed for session-a in ${main}.`);
    expect(run.text()).toContain(
      "engine-1 (#2, branch agent/engine-1): same issue; paths Sources/Engine/** ~ Sources/Engine/Core",
    );
  });

  it("releases a stale overlap in the repository and backend that reported it", async () => {
    const cwd = join(root, "other");
    git(root, "init", "--quiet", cwd);
    const held = record({ holder: "lead", issue: "2" });
    const check = harness((_, body) => ({
      claim: record(body.claim), recorded: false, overlaps: [{ held, reasons: ["issue"], paths: [] }],
    }), { cwd, now: 90_000_000 });
    expect(await check.run("claim", ["worker", "--check", "--issue", "2", "--repo", "../repo", "--backend", "office"]))
      .toBe(CLAIM_OVERLAP_EXIT_CODE);

    // Both repositories have a lead working on #2. Follow the printed command from the same directory.
    const release = harness((_, body) => ({ released: record({ ...held.claim, repository: body.repository }) }), { cwd });
    const command = check.text().split("To release it, run ")[1];
    expect(await release.run("claim", command.split(" ").slice(2))).toBe(0);
    expect(release.requestBackend.mock.calls[0]).toMatchObject([
      { id: "office" },
      { operation: "work_claim.release", body: { repository, holder: "lead", issue: "2" } },
      {},
    ]);
  });

  it("claims for a named holder with only what was given, and checks without recording", async () => {
    const run = harness(
      { schemaVersion: 1, claim: record({ holder: "engine-2" }), recorded: false, overlaps: [] },
      { environment: { HMUX_SESSION_ID: "session-a" }, cwd: main },
    );
    expect(await run.run("claim", ["engine-2", "--paths", "Sources/Engine/**", "--check"])).toBe(0);
    expect(run.body().body).toEqual({
      schemaVersion: 1,
      dryRun: true,
      claim: { repository, holder: "engine-2", paths: ["Sources/Engine/**"] },
    });
    expect(run.text()).toContain("Checked (not recorded) for engine-2");
    expect(run.text()).toContain("No overlap with other claims.");
  });

  it("records a named worktree as Git names its checkout, as the default is", async () => {
    const run = harness(
      { schemaVersion: 1, claim: record({ holder: "engine-2" }), recorded: true, overlaps: [] },
      { cwd: main },
    );
    const absent = join(root, "absent");
    await run.run("claim", ["engine-2", "--worktree", join(worktree, "Sources")]);
    await run.run("claim", ["engine-2", "--worktree", absent]);
    expect(run.requests().map(([, body]) => body.claim.worktree)).toEqual([worktree, absent]);
  });

  it("refuses before contacting the backend when nothing identifies the claim", async () => {
    const outside = harness(null, { cwd: root, environment: { HMUX_SESSION_ID: "session-a" } });
    expect(await outside.run("claim", ["--issue", "2"])).toBe(2);
    expect(outside.errorOutput.mock.calls[0][0]).toMatch(/not inside a Git repository/u);

    const anonymous = harness(null, { cwd: main });
    expect(await anonymous.run("claim", ["--issue", "2"])).toBe(2);
    expect(anonymous.errorOutput.mock.calls[0][0]).toMatch(/Name the holder/u);

    const empty = harness(null, { cwd: main });
    expect(await empty.run("claim", ["engine-2"])).toBe(2);
    expect(empty.errorOutput.mock.calls[0][0]).toMatch(/Say what you claim/u);

    for (const run of [outside, anonymous, empty]) expect(run.requestBackend).not.toHaveBeenCalled();
  });

  it("releases the holder's claim in this repository", async () => {
    const run = harness(
      { schemaVersion: 1, released: record({ holder: "session-a" }) },
      { environment: { HMUX_SESSION_ID: "session-a" } },
    );
    expect(await run.run("claim", ["--release"])).toBe(0);
    expect(run.body()).toEqual({
      operation: "work_claim.release",
      requiredCapabilities: ["work_claim.v1"],
      body: { schemaVersion: 1, repository, holder: "session-a" },
    });
    expect(run.text()).toBe(`Released the claim of session-a in ${main}.`);
    expect(run.requestBackend).toHaveBeenCalledOnce();
  });

  describe("after the agent's session changed", () => {
    // Built in each test: the checkouts exist only once beforeAll has run.
    const held = () => ({
      earlier: record({
        holder: "session-old",
        sessionId: "session-old",
        issue: "2",
        branch: "agent/engine-2",
        worktree,
      }),
      helper: record({ holder: "engine helper", paths: ["Sources/**"], worktree }),
      elsewhere: record({ holder: "engine-1", worktree: main }),
    });
    const backend = (claims) => (operation, body) =>
      operation === "work_claim.list"
        ? { schemaVersion: 1, claims, complete: true }
        : { schemaVersion: 1, released: claims.find((held) => held.claim.holder === body.holder) ?? null };
    const release = (holder) => ["work_claim.release", { schemaVersion: 1, repository, holder }];
    const list = () => ["work_claim.list", { schemaVersion: 1, repository }];

    it("does not release the same previous holder's work in another checkout", async () => {
      const { earlier } = held();
      const other = record({ holder: "session-old", issue: "3", worktree: main });
      const run = harness(backend([earlier, other]));
      expect(await run.run("claim", ["--release"])).toBe(0);
      expect(run.requests()).toEqual([list(), [
        "work_claim.release", { schemaVersion: 1, repository, holder: "session-old", issue: "2" },
      ]]);
    });

    it("releases the one claim recorded for this checkout when the session holds none", async () => {
      const { earlier, elsewhere } = held();
      const run = harness(backend([earlier, elsewhere]), { environment: { HMUX_SESSION_ID: "native-7" } });
      expect(await run.run("claim", ["--release"])).toBe(0);
      expect(run.requests()).toEqual([release("native-7"), list(), release("session-old")]);
      expect(run.text()).toBe(`Released the claim of session-old (#2, branch agent/engine-2) for this checkout in ${main}.`);

      const outside = harness(backend([earlier, elsewhere]), { cwd: join(worktree, "Sources") });
      expect(await outside.run("claim", ["--release", "--json"])).toBe(0);
      expect(outside.requests()).toEqual([list(), release("session-old")]);
      expect(JSON.parse(outside.text())).toEqual({ schemaVersion: 1, released: earlier });
    });

    it("keeps the selected repository and backend in every suggested release command", async () => {
      const { earlier, helper } = held();
      mkdirSync(join(worktree, "Source Files"));
      const run = harness(backend([earlier, helper]), { cwd: main });
      expect(await run.run("claim", ["--release", "--repo", "../repo-engine/Source Files", "--backend", "office"])).toBe(0);
      const scope = "--repo '../repo-engine/Source Files' --backend office";
      expect(run.text()).toContain(`dure claim --release session-old --issue 2 ${scope}`);
      expect(run.text()).toContain(`dure claim --release 'engine helper' ${scope}`);
    });

    it("names the claims for this checkout with their commands instead of choosing one", async () => {
      const { earlier, helper, elsewhere } = held();
      const several = harness(backend([earlier, helper, elsewhere]), {
        environment: { HMUX_SESSION_ID: "native-7" },
      });
      expect(await several.run("claim", ["--release"])).toBe(0);
      expect(several.requests()).toEqual([release("native-7"), list()]);
      expect(several.text()).toBe(
        [
          `native-7 holds no claim in ${main}.`,
          "Claims recorded for this checkout:",
          "  session-old (#2, branch agent/engine-2): dure claim --release session-old --issue 2",
          "  engine helper: dure claim --release 'engine helper'",
        ].join("\n"),
      );

      const outside = harness(backend([earlier, helper]));
      expect(await outside.run("claim", ["--release"])).toBe(0);
      expect(outside.requests()).toEqual([list()]);
      expect(outside.text().split("\n")[0]).toBe(
        `Several claims in ${main} are recorded for this checkout; release one by its holder:`,
      );

      const named = harness(backend([earlier]), { environment: { HMUX_SESSION_ID: "native-7" } });
      expect(await named.run("claim", ["--release", "engine-9", "--json"])).toBe(0);
      expect(named.requests()).toEqual([release("engine-9"), list()]);
      expect(JSON.parse(named.text())).toEqual({ schemaVersion: 1, released: null, checkoutClaims: [earlier] });

      const none = harness(backend([elsewhere]));
      expect(await none.run("claim", ["--release"])).toBe(0);
      expect(none.text()).toBe(`No claim in ${main} is recorded for this checkout.`);
    });
  });

  it("names a backend that predates claims instead of a generic failure", async () => {
    const run = harness(null, { environment: { HMUX_SESSION_ID: "session-a" } });
    run.requestBackend.mockRejectedValueOnce(
      new BackendTransportError("backend_transport_capability_missing", {
        details: { capability: "work_claim.v1" },
      }),
    );
    expect(await run.run("claim", ["--issue", "2"])).toBe(2);
    expect(run.errorOutput.mock.calls[0][0]).toMatch(/does not support work claims \(work_claim\.v1\)/u);

    const json = harness(null, { environment: { HMUX_SESSION_ID: "session-a" } });
    json.requestBackend.mockRejectedValueOnce(
      new BackendTransportError("backend_transport_remote_error", {
        details: { code: "work_claim_request_invalid", disposition: "terminal" },
      }),
    );
    expect(await json.run("claim", ["--issue", "2", "--json"])).toBe(2);
    expect(JSON.parse(json.output.mock.calls[0][0]).error).toMatchObject({
      code: "backend_transport_remote_error",
      remoteCode: "work_claim_request_invalid",
    });
  });
});

describe("dure claims", () => {
  it("keeps one JSON record per issue even for the same holder", async () => {
    const claims = ["1", "2"].map((issue) => record({ holder: "lead", issue }));
    const answer = { schemaVersion: 1, claims, complete: true };
    const run = harness(answer);
    expect(await run.run("claims", ["--json"])).toBe(0);
    expect(JSON.parse(run.text())).toEqual(answer);
  });

  it("lists this repository's claims by default and every repository with --all", async () => {
    const claims = [
      record({ holder: "engine-1", issue: "2", paths: ["Sources/Engine/**"] }, 1_000),
      record({ holder: "session-a", branch: "agent/ui", worktree: "/w/ui", note: "UI pass" }, 0),
    ];
    const run = harness({ schemaVersion: 1, claims, complete: true }, { now: 7_201_000 });
    expect(await run.run("claims", [])).toBe(0);
    expect(run.body().body).toEqual({ schemaVersion: 1, repository });
    expect(run.text()).toBe(
      [
        main,
        "  engine-1 (#2)  2h ago",
        "    paths Sources/Engine/**",
        "  session-a (branch agent/ui)  2h ago",
        "    worktree /w/ui",
        "    note UI pass",
      ].join("\n"),
    );

    const all = harness({ schemaVersion: 1, claims: [], complete: true }, { cwd: root });
    expect(await all.run("claims", ["--all", "--json"])).toBe(0);
    expect(all.body().body).toEqual({ schemaVersion: 1 });
    expect(JSON.parse(all.output.mock.calls[0][0])).toEqual({
      schemaVersion: 1,
      claims: [],
      complete: true,
    });
  });

  it("says when the list was cut short", () => {
    expect(
      formatClaimList({ claims: [record({ holder: "a", issue: "1" })], complete: false }, 1_000),
    ).toMatch(/More claims exist/u);
    expect(formatClaimList({ claims: [], complete: true })).toBe("No claims.");
  });
});
