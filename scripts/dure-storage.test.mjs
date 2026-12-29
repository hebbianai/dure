import { describe, expect, it, vi } from "vitest";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import {
  formatBytes,
  formatStorage,
  parseStorageCommand,
  runStorageCommand,
} from "../cli/lib/storage-command.mjs";

const GIB = 1024 ** 3;
const volume = { id: "16777230", freeBytes: 40 * GIB, totalBytes: 400 * GIB };

function instance(name) {
  return {
    schemaVersion: 1,
    instanceToken: `dwt1_${name}`,
    canonicalPath: `/work/app/.worktrees/${name}`,
  };
}

/** A checkout as `storage.inspect` reports it (dure-git-checkout's wire shape). */
function linked(name, buildOutputBytes, { hold = null, reason = null, sizeBytes = null, created = true, heldBy } = {}) {
  return {
    path: `/work/app/.worktrees/${name}`,
    branch: name,
    main: false,
    buildOutputBytes,
    reclaim: created ? { instance: instance(name), branch: name, hold, sizeBytes, ...(heldBy ? { heldBy } : {}) } : null,
    reclaimReason: reason,
  };
}

const inspected = {
  schemaVersion: 1,
  repositories: [
    {
      projects: [
        { id: "app", displayName: "App", rootId: "root_a", repositoryId: "repo_a" },
        { id: "app-docs", displayName: "App docs", rootId: "root_b", repositoryId: "repo_b" },
      ],
      storage: {
        repositoryPath: "/work/app",
        volume,
        checkouts: [
          { path: "/work/app", branch: "main", main: true, buildOutputBytes: 8 * GIB, reclaim: null, reclaimReason: null },
          linked("shipped", 30 * GIB, { reason: "merged", sizeBytes: 31 * GIB }),
          linked("running", 12 * GIB, { hold: "in_use" }),
          linked("idle", 0, { reason: "no_session", sizeBytes: 2 * GIB }),
          linked("by-hand", 5 * GIB, { created: false }),
        ],
      },
    },
    {
      projects: [{ id: "notes", displayName: "Notes", rootId: "root_c", repositoryId: "repo_c" }],
      error: { code: "worktree_git_failed", message: "not a git repository" },
    },
  ],
};

/** What a backend answers when the time ran out: the first project measured but
 * for two worktrees, the second not reached. */
function cutOff() {
  const result = structuredClone(inspected);
  const [app] = result.repositories;
  app.storage.checkouts.splice(3);
  app.storage.unmeasured = [
    { path: "/work/app/.worktrees/large", branch: "large", main: false, buildOutputAtLeastBytes: 118 * GIB },
    { path: "/work/app/.worktrees/waiting", branch: "waiting", main: false, buildOutputAtLeastBytes: 0 },
  ];
  result.repositories[1] = {
    projects: [{ id: "tools", displayName: "Tools", rootId: "root_c", repositoryId: "repo_c" }],
    storage: {
      repositoryPath: "/work/tools",
      volume,
      checkouts: [],
      unmeasured: [
        { path: "/work/tools", branch: "main", main: true, buildOutputAtLeastBytes: 0 },
        { path: "/work/tools/.worktrees/fix", branch: "fix", main: false, buildOutputAtLeastBytes: 0 },
      ],
    },
  };
  return result;
}

function backend(result = inspected, { capabilities = ["storage.v1", "storage.time_limit.v1", "projects.list"], deadlineMs = 185_000 } = {}) {
  const profile = { id: "local", transport: { kind: "local" }, deadlineMs, expected: { capabilities } };
  const transportOptions = { resolveSshReferences: () => [] };
  const requests = [];
  // Projects as projects.list gives them, for a --project given by name.
  const projects = result.repositories.flatMap((repository) => repository.projects)
    .map((project) => ({ ...project, rootId: `root_${"0".repeat(32)}`, repositoryId: `repo_${"0".repeat(32)}` }))
    .sort((one, other) => one.id.localeCompare(other.id));
  const requestBackend = vi.fn(async (_profile, request) => {
    requests.push(request);
    if (request.operation === "storage.inspect") return { result };
    if (request.operation === "projects.list") return { result: { schemaVersion: 1, complete: true, projects } };
    return {
      result: {
        schemaVersion: 1,
        outcomes: request.body.instances.map((candidate) =>
          candidate.instanceToken === "dwt1_idle"
            ? { outcome: "kept", hold: "in_use" }
            : { outcome: "removed", freedBytes: 31 * GIB },
        ),
      },
    };
  });
  return {
    profile,
    transportOptions,
    requests,
    requestBackend,
    resolveBackend: vi.fn(async () => ({ profile, transportOptions })),
  };
}

async function run(args, fake = backend()) {
  const output = vi.fn();
  const errorOutput = vi.fn();
  const status = await runStorageCommand(args, { ...fake, output, errorOutput });
  return {
    status,
    text: output.mock.calls.map(([line]) => line).join("\n"),
    errors: errorOutput.mock.calls.map(([line]) => line).join("\n"),
  };
}

describe("dure storage", () => {
  it("parses inspection and reclaim options and refuses the other's flags", () => {
    expect(parseStorageCommand([])).toEqual({ action: "inspect" });
    expect(parseStorageCommand(["--project", "app", "--all", "--json"])).toEqual({
      action: "inspect",
      project: "app",
      all: true,
      json: true,
    });
    expect(parseStorageCommand(["reclaim", "--yes", "--backend", "team"])).toEqual({
      action: "reclaim",
      yes: true,
      backend: "team",
    });
    expect(parseStorageCommand(["reclaim", "--help"])).toEqual({ action: "help" });
    expect(() => parseStorageCommand(["--yes"])).toThrow(/Unknown option --yes for dure storage\./u);
    expect(() => parseStorageCommand(["reclaim", "--all"])).toThrow(/dure storage reclaim/u);
    expect(() => parseStorageCommand(["--project"])).toThrow(/^--project needs a project name or ID\.$/u);
    expect(() => parseStorageCommand(["--project", "a", "--project", "b"])).toThrow(/twice/u);
    expect(() => parseStorageCommand(["prune"])).toThrow(/Unknown argument prune/u);
  });

  it("measures once on the selected backend, within the long storage deadline", async () => {
    const fake = backend();
    const { status } = await run(["--project", "app", "--backend", "local"], fake);
    expect(status).toBe(0);
    expect(fake.resolveBackend).toHaveBeenCalledWith({ backend: "local", backendSpecified: true });
    // The projects are read first, for a project given by name (project-selector.mjs).
    expect(fake.requests.map(({ operation }) => operation)).toEqual(["projects.list", "storage.inspect"]);
    expect(fake.requestBackend).toHaveBeenLastCalledWith(
      fake.profile,
      {
        operation: "storage.inspect",
        body: { schemaVersion: 1, projectId: "app", timeLimitMs: 150_000 },
        requiredCapabilities: ["storage.v1", "storage.time_limit.v1"],
      },
      { ...fake.transportOptions, deadlineMs: 185_000, maxResponseBytes: 2 * 1024 * 1024 },
    );
  });

  it("negotiates reclaim-only inspection and keeps both sized and unsized offers when time runs out", async () => {
    const result = cutOff();
    result.repositories[0].storage.checkouts.push({
      ...linked("unsized", 0, { reason: "merged" }),
      buildOutputIncomplete: true,
    });
    const previous = ["storage.v1", "storage.time_limit.v1", "storage.partial_build_output.v1"];
    const capabilities = [...previous, "storage.reclaim_only.v1"];
    const fake = backend(result, { capabilities: [...capabilities, "projects.list"] });
    const { status, text } = await run(["reclaim", "--project", "App"], fake);
    expect(status).toBe(0);
    const body = { schemaVersion: 1, projectId: "app", timeLimitMs: 150_000, partialBuildOutput: true };
    expect(fake.requestBackend).toHaveBeenLastCalledWith(
      fake.profile,
      {
        operation: "storage.inspect",
        body: { ...body, reclaimOnly: true },
        requiredCapabilities: capabilities,
      },
      { ...fake.transportOptions, deadlineMs: 185_000, maxResponseBytes: 2 * 1024 * 1024 },
    );
    expect(text).toMatch(/31\.0 GiB +\.worktrees\/shipped/u);
    expect(text).toMatch(/— +\.worktrees\/unsized/u);
    expect(text).toContain("Not checked, because time ran out:");
    const legacy = backend(result, { capabilities: [...previous, "projects.list"] });
    await run(["reclaim", "--project", "App"], legacy);
    await run(["--project", "App"], fake);
    for (const client of [legacy, fake]) {
      expect(client.requests.at(-1)).toEqual({
        operation: "storage.inspect", body, requiredCapabilities: previous,
      });
    }
  });

  it("asks an older backend for everything and leaves a short profile time to answer", async () => {
    const older = backend(inspected, { capabilities: ["storage.v1"] });
    await run([], older);
    expect(older.requests).toEqual([
      { operation: "storage.inspect", body: { schemaVersion: 1 }, requiredCapabilities: ["storage.v1"] },
    ]);
    const short = backend(inspected, { deadlineMs: 10_000 });
    await run([], short);
    expect(short.requests[0].body.timeLimitMs).toBe(5_000);
  });

  it("shows what was measured when the time ran out, and how to measure the rest", async () => {
    expect((await run([], backend(cutOff()))).text).toBe(
      [
        "Free space   40.0 GiB free of 400.0 GiB (10%)",
        "Not complete: time ran out after 150 seconds. A size with ≥ is what was read by then.",
        "",
        "App, App docs",
        "  /work/app",
        "  Build output at least 168.0 GiB; 2 of 5 checkouts not measured in time",
        "    ≥118.0 GiB  .worktrees/large    not measured in full",
        "      30.0 GiB  .worktrees/shipped  reclaimable · merged",
        "      12.0 GiB  .worktrees/running  in use",
        "       8.0 GiB  (main checkout)",
        "  Reclaimable 1 worktree, 31.0 GiB",
        "  Measure it alone: dure storage --project App --backend local",
        "",
        "Tools",
        "  /work/tools",
        "  Build output unknown; 2 of 2 checkouts not measured in time",
        "  Measure it alone: dure storage --project Tools --backend local",
        "",
        "See what can go: dure storage reclaim. Add --yes to remove them, --project PROJECT for one project (branches are kept).",
      ].join("\n"),
    );
    const all = (await run(["--all"], backend(cutOff()))).text;
    expect(all).toContain("\n                .worktrees/waiting  not measured\n");
  });

  it("offers no narrower command when one project was measured alone", async () => {
    const one = cutOff();
    one.repositories.pop();
    const { text } = await run(["--project", "app"], backend(one));
    expect(text).toContain("2 of 5 checkouts not measured in time");
    expect(text).not.toContain("Measure it alone");
  });

  it("says how long a slow measurement may take, on stderr and not with --json", async () => {
    vi.useFakeTimers();
    try {
      for (const [args, errors] of [
        [[], "Measuring build output. This can take up to 150 seconds on a large host."],
        [["--json"], ""],
      ]) {
        const fake = backend();
        fake.requestBackend.mockImplementation(
          () => new Promise((resolve) => setTimeout(() => resolve({ result: inspected }), 20_000)),
        );
        const running = run(args, fake);
        await vi.advanceTimersByTimeAsync(20_000);
        expect((await running).errors).toBe(errors);
      }
      expect((await run([])).errors).toBe("");
      expect(vi.getTimerCount()).toBe(0);
    } finally {
      vi.useRealTimers();
    }
  });

  it("shows free space and the largest build output first, with each worktree's state", async () => {
    const { text } = await run([]);
    expect(text).toBe(
      [
        "Free space   40.0 GiB free of 400.0 GiB (10%)",
        "",
        "App, App docs",
        "  /work/app",
        "  Build output 55.0 GiB in 4 of 5 checkouts",
        "     30.0 GiB  .worktrees/shipped  reclaimable · merged",
        "     12.0 GiB  .worktrees/running  in use",
        "      8.0 GiB  (main checkout)",
        "      5.0 GiB  .worktrees/by-hand  not created by Dure",
        "  Reclaimable 2 worktrees, 33.0 GiB",
        "",
        "Notes",
        "  Not measured: not a git repository (worktree_git_failed)",
        "",
        "See what can go: dure storage reclaim. Add --yes to remove them, --project PROJECT for one project (branches are kept).",
      ].join("\n"),
    );
  });

  it("lists every worktree with --all and names each volume when there are several", () => {
    const twoVolumes = structuredClone(inspected);
    twoVolumes.repositories[1] = {
      projects: [{ id: "tools", displayName: "Tools", rootId: "r", repositoryId: "q" }],
      storage: {
        repositoryPath: "/data/tools",
        volume: { id: "2", freeBytes: 512 * 1024 ** 2, totalBytes: 2 * GIB },
        checkouts: [{ path: "/data/tools", branch: null, main: true, buildOutputBytes: 0, reclaim: null, reclaimReason: null }],
      },
    };
    const text = formatStorage(twoVolumes, { all: true });
    expect(text).toContain("Free space\n  40.0 GiB free of 400.0 GiB (10%) · App, App docs\n  512 MiB free of 2.0 GiB (25%) · Tools");
    expect(text).toContain("        0 KiB  .worktrees/idle     reclaimable · no session");
    expect(text).toContain("Build output 0 KiB in 0 of 1 checkouts\n        0 KiB  (main checkout)");
  });

  it("says when nothing more fits and when no project is registered", () => {
    const many = structuredClone(inspected);
    many.repositories[0].storage.checkouts.push(
      ...Array.from({ length: 12 }, (_, index) => linked(`extra-${index}`, GIB, { created: false })),
    );
    expect(formatStorage(many)).toContain("    … 6 more with build output (--all lists every worktree)");
    expect(formatStorage({ schemaVersion: 1, repositories: [] })).toBe(
      "No projects are registered on this backend.",
    );
  });

  it("names a worktree kept because something lies inside it", () => {
    const nested = structuredClone(inspected);
    nested.repositories[0].storage.checkouts[2] = linked("running", 12 * GIB, { hold: "contains_checkout" });
    expect(formatStorage(nested)).toContain("     12.0 GiB  .worktrees/running  holds another checkout");
  });

  it.each([
    [[["lead", true]], 0, "in use by lead (stopped); remove it with dure remove agent-lead --backend build"],
    [[["lead", false]], 0, "in use by lead"],
    [[["lead", true], ["worker", true]], 0, "in use by lead (stopped), worker (stopped); " +
      "remove them with dure remove agent-lead --backend build, dure remove agent-worker --backend build"],
    [[["lead", true], ["worker", false]], 0, "in use by lead (stopped), worker"],
    // Another holder, such as a shell, would keep it in use.
    [[["lead", true]], 3, "in use by lead (stopped), 3 more"],
  ])("says who holds a worktree in use: %j and %i more", (agents, more, label) => {
    const held = structuredClone(inspected);
    held.repositories[0].storage.checkouts[2] = linked("running", 12 * GIB, { hold: "in_use",
      heldBy: { agents: agents.map(([name, stopped]) => ({ agentId: `agent-${name}`, name, stopped })), more } });
    const line = formatStorage(held, { backendId: "build" }).split("\n").find((one) => one.includes(".worktrees/running"));
    expect(line.slice(line.indexOf("in use"))).toBe(label);
  });

  it("names the backend that answered in the command", async () => {
    const held = structuredClone(inspected);
    held.repositories[0].storage.checkouts[2] = linked("running", 12 * GIB, { hold: "in_use",
      heldBy: { agents: [{ agentId: "agent-lead", name: "lead", stopped: true }], more: 0 } });
    expect((await run([], backend(held))).text).toContain("remove it with dure remove agent-lead --backend local");
    // A backend chosen another way than --backend, such as DURE_BACKEND_PROFILE.
    const build = backend(held);
    build.resolveBackend = vi.fn(async () => ({ profile: { ...build.profile, id: "build" }, transportOptions: build.transportOptions }));
    expect((await run([], build)).text).toContain("remove it with dure remove agent-lead --backend build");
  });

  // A hint must work when the person runs it (#2924, lead-agents).
  it("names a stopped holder by 8 characters only where dure remove resolves them as here", async () => {
    const part = "970661a0".repeat(4);
    const id = `agent-${part}`;
    const held = structuredClone(inspected);
    held.repositories[0].storage.checkouts[2] = linked("running", 12 * GIB, { hold: "in_use",
      heldBy: { agents: [{ agentId: id, name: "lead", stopped: true }], more: 0 } });
    const record = { agentId: id, operationId: `spawn-${part}`, name: "lead", providerId: "codex",
      workspaceId: "workspace-1", projectId: "app", launchState: "succeeded", createdAtMs: 1, updatedAtMs: 1 };
    const hint = async ({ state = "available", runs = [record] } = {}) => {
      const fake = backend(held);
      const answer = fake.requestBackend.getMockImplementation();
      fake.requestBackend.mockImplementation(async (profile, request) => {
        if (request.operation !== "agent_spawn.list") return answer(profile, request);
        fake.requests.push(request);
        return { result: { schemaVersion: 1, nextCursor: null,
          runs: runs.filter(({ agentId }) => agentId === request.body.selector) } };
      });
      const { text } = await run([], { ...fake, loadRegistry: () => ({ state, agents: [] }) });
      return { said: text.match(/remove it with (.+)$/mu)?.[1], asked: fake.requests.map(({ operation }) => operation) };
    };
    expect(await hint()).toEqual({ said: "dure remove 970661a0 --backend local",
      asked: ["storage.inspect", "agent_spawn.list"] });
    // No Run record, or the app's list read in part or not at all: the whole
    // ID, which always works; the list is not asked for a record.
    expect((await hint({ runs: [] })).said).toBe(`dure remove ${id} --backend local`);
    for (const state of ["partial", "absent", "invalid"]) {
      expect(await hint({ state })).toEqual({ said: `dure remove ${id} --backend local`, asked: ["storage.inspect"] });
    }
  });

  it("prints the backend's answer unchanged with --json", async () => {
    const { text } = await run(["--json"]);
    expect(JSON.parse(text)).toEqual(inspected);
  });

  it("formats sizes in KiB, MiB and GiB", () => {
    expect(formatBytes(0)).toBe("0 KiB");
    expect(formatBytes(1536)).toBe("2 KiB");
    expect(formatBytes(5 * 1024 ** 2)).toBe("5 MiB");
    expect(formatBytes(1.25 * GIB)).toBe("1.3 GiB");
  });
});

describe("dure storage reclaim", () => {
  it("lists the reclaimable worktrees and removes nothing without --yes", async () => {
    const fake = backend();
    const { status, text } = await run(["reclaim"], fake);
    expect(status).toBe(0);
    expect(fake.requests.map((request) => request.operation)).toEqual(["storage.inspect"]);
    expect(text).toBe(
      [
        "Reclaimable 2 worktrees, 33.0 GiB",
        "   31.0 GiB  .worktrees/shipped  merged",
        "    2.0 GiB  .worktrees/idle     no session",
        "",
        "Remove them with dure storage reclaim --backend local --yes. Branches and commits are kept.",
        "",
        "Not checked:",
        "  Notes: not a git repository (worktree_git_failed)",
      ].join("\n"),
    );
  });

  it.each([
    [["--project", "app", "--backend", "build"], "--project App --backend build"],
    [["--project", "app docs"], "--project 'app docs' --backend build"],
    [["--backend", "build"], "--backend build"],
  ])("keeps the preview scope in the removal command for %j", async (args, scope) => {
    const fake = backend();
    fake.profile.id = "build";
    const { text } = await run(["reclaim", ...args], fake);
    expect(text).toContain(`Remove them with dure storage reclaim ${scope} --yes.`);
  });

  it("names the worktrees the time ran out for, since more may be reclaimable", async () => {
    const unchecked = [
      "",
      "Not checked, because time ran out:",
      "  2 worktrees of App, App docs: dure storage reclaim --project App --backend local",
      "  1 worktree of Tools: dure storage reclaim --project Tools --backend local",
    ];
    expect((await run(["reclaim"], backend(cutOff()))).text.split("\n").slice(-4)).toEqual(unchecked);
    expect((await run(["reclaim", "--yes"], backend(cutOff()))).text).toBe(
      [
        "Removing 1 worktree, one at a time:",
        "  removed .worktrees/shipped (31.0 GiB)",
        "Removed 1 worktree, freed 31.0 GiB",
        ...unchecked,
      ].join("\n"),
    );
    const failing = backend(cutOff());
    failing.requestBackend.mockImplementation(async (_profile, request) => {
      if (request.operation === "storage.reclaim") throw new BackendTransportError("backend_transport_timeout");
      return { result: cutOff() };
    });
    const failed = await run(["reclaim", "--yes"], failing);
    expect(failed.status).toBe(1);
    expect(failed.text.split("\n").slice(-4)).toEqual(unchecked);
    const left = [
      { projectId: "app", path: "/work/app/.worktrees/large", branch: "large" },
      { projectId: "app", path: "/work/app/.worktrees/waiting", branch: "waiting" },
      { projectId: "tools", path: "/work/tools/.worktrees/fix", branch: "fix" },
    ];
    for (const args of [["reclaim", "--json"], ["reclaim", "--yes", "--json"]]) {
      expect(JSON.parse((await run(args, backend(cutOff()))).text).unchecked).toEqual(left);
      expect(JSON.parse((await run(args)).text)).not.toHaveProperty("unchecked");
    }
  });

  it("removes them one request at a time and reports each as it returns", async () => {
    const fake = backend();
    const { status, text } = await run(["reclaim", "--yes"], fake);
    expect(status).toBe(0);
    expect(fake.requests.slice(1)).toEqual(
      ["shipped", "idle"].map((name) => ({
        operation: "storage.reclaim",
        body: { schemaVersion: 1, projectId: "app", instances: [instance(name)] },
        requiredCapabilities: ["storage.v1"],
      })),
    );
    expect(text).toBe(
      [
        "Removing 2 worktrees, one at a time:",
        "  removed .worktrees/shipped (31.0 GiB)",
        "  kept .worktrees/idle: in use",
        "Removed 1 worktree, freed 31.0 GiB",
        "",
        "Not checked:",
        "  Notes: not a git repository (worktree_git_failed)",
      ].join("\n"),
    );
  });

  it("keeps what returned and names the worktree in flight when a request is cut off", async () => {
    const fake = backend();
    const answer = fake.requestBackend.getMockImplementation();
    fake.requestBackend.mockImplementation(async (profile, request, options) => {
      if (request.body.instances?.[0].instanceToken === "dwt1_idle") {
        throw new BackendTransportError("backend_transport_timeout");
      }
      return answer(profile, request, options);
    });
    const { status, text, errors } = await run(["reclaim", "--yes"], fake);
    expect(status).toBe(1);
    expect(text).toBe(
      [
        "Removing 2 worktrees, one at a time:",
        "  removed .worktrees/shipped (31.0 GiB)",
        "  unknown .worktrees/idle: it may have been removed; check with dure storage",
        "Removed 1 worktree, freed 31.0 GiB",
        "",
        "Not checked:",
        "  Notes: not a git repository (worktree_git_failed)",
      ].join("\n"),
    );
    expect(errors).toMatch(/^Could not remove worktrees: /u);
    const json = await run(["reclaim", "--yes", "--json"], fake);
    expect(json.status).toBe(1);
    expect(JSON.parse(json.text)).toMatchObject({
      results: [{ path: "/work/app/.worktrees/shipped", outcome: "removed" }],
      unknown: { projectId: "app", path: "/work/app/.worktrees/idle" },
      error: { code: "backend_transport_timeout" },
    });
  });

  it("treats the backend's own deadline and an unreadable answer as unknown, not refused", async () => {
    for (const failure of [
      () => {
        throw new BackendTransportError("backend_transport_remote_error", {
          details: { code: "backend_request_deadline_exceeded", disposition: "retry_same" },
        });
      },
      () => ({ result: { schemaVersion: 1, outcomes: [] } }),
    ]) {
      const fake = backend();
      const answer = fake.requestBackend.getMockImplementation();
      fake.requestBackend.mockImplementation(async (profile, request, options) =>
        request.body.instances?.[0].instanceToken === "dwt1_idle"
          ? failure()
          : answer(profile, request, options),
      );
      const { status, text } = await run(["reclaim", "--yes"], fake);
      expect(status).toBe(1);
      expect(text).toContain("  unknown .worktrees/idle: it may have been removed; check with dure storage");
      expect(text).toContain("Removed 1 worktree, freed 31.0 GiB");
    }
  });

  it("exits 2 when the backend refuses before anything was removed", async () => {
    const fake = backend();
    const answer = fake.requestBackend.getMockImplementation();
    fake.requestBackend.mockImplementation(async (profile, request, options) => {
      if (request.operation === "storage.reclaim") {
        throw new BackendTransportError("backend_transport_remote_error", {
          details: { code: "storage_request_invalid", disposition: "terminal" },
        });
      }
      return answer(profile, request, options);
    });
    const { status, text } = await run(["reclaim", "--yes"], fake);
    expect(status).toBe(2);
    expect(text).toBe(
      [
        "Removing 2 worktrees, one at a time:",
        "Removed 0 worktrees, freed 0 KiB",
        "",
        "Not checked:",
        "  Notes: not a git repository (worktree_git_failed)",
      ].join("\n"),
    );
  });

  it("exits 1 when a removal fails and reports it in JSON", async () => {
    const fake = backend();
    fake.requestBackend.mockImplementation(async (_profile, request) =>
      request.operation === "storage.inspect"
        ? { result: inspected }
        : {
            result: {
              schemaVersion: 1,
              outcomes: [
                request.body.instances[0].instanceToken === "dwt1_shipped"
                  ? { outcome: "removed", freedBytes: 31 * GIB }
                  : { outcome: "failed", code: "worktree_git_failed", message: "git worktree remove failed" },
              ],
            },
          },
    );
    const { status, text } = await run(["reclaim", "--yes", "--json"], fake);
    expect(status).toBe(1);
    expect(JSON.parse(text).results).toEqual([
      { projectId: "app", path: "/work/app/.worktrees/shipped", outcome: "removed", freedBytes: 31 * GIB },
      {
        projectId: "app",
        path: "/work/app/.worktrees/idle",
        outcome: "failed",
        code: "worktree_git_failed",
        message: "git worktree remove failed",
      },
    ]);
  });

  it("says nothing is reclaimable without asking to remove", async () => {
    const quiet = structuredClone(inspected);
    quiet.repositories.pop();
    quiet.repositories[0].storage.checkouts = quiet.repositories[0].storage.checkouts.filter(
      (checkout) => !checkout.reclaim || checkout.reclaim.hold,
    );
    const fake = backend(quiet);
    const { text } = await run(["reclaim", "--yes"], fake);
    expect(text).toBe("Nothing to reclaim.");
    expect(fake.requests).toHaveLength(1);
    const json = JSON.parse((await run(["reclaim", "--json"], fake)).text);
    expect(json).not.toHaveProperty("unchecked");
    expect(json).not.toHaveProperty("uncheckedProjects");
  });

  it("names projects that could not be listed or checked in text and JSON", async () => {
    const stopError = {
      code: "worktree_scan_stopped",
      message: "the storage scan stopped before checking this checkout",
    };
    const claimsError = {
      code: "checkout_use_state_invalid",
      message: "directory retention state unavailable",
    };
    // One checked project with nothing to reclaim plus a second project whose
    // listing ran out of time and a third whose claims read failed.
    const mixed = {
      schemaVersion: 1,
      repositories: [
        {
          projects: [{ id: "app", displayName: "App", rootId: "root_a", repositoryId: "repo_a" }],
          storage: {
            repositoryPath: "/work/app",
            volume,
            checkouts: [
              { path: "/work/app", branch: "main", main: true, buildOutputBytes: 0, reclaim: null, reclaimReason: null },
            ],
          },
        },
        {
          projects: [{ id: "tools", displayName: "Tools", rootId: "root_b", repositoryId: "repo_b" }],
          error: stopError,
        },
        {
          projects: [{ id: "broken", displayName: "Broken", rootId: "root_c", repositoryId: "repo_c" }],
          error: claimsError,
        },
      ],
    };
    expect((await run(["reclaim"], backend(mixed))).text).toBe(
      [
        "Nothing to reclaim.",
        "",
        "Not checked, because time ran out:",
        "  Tools: dure storage reclaim --project Tools --backend local",
        "",
        "Not checked:",
        "  Broken: directory retention state unavailable (checkout_use_state_invalid)",
      ].join("\n"),
    );
    expect((await run([], backend(mixed))).text).toContain(
      "  Measure it alone: dure storage --project Tools --backend local",
    );
    for (const args of [["reclaim", "--json"], ["reclaim", "--yes", "--json"]]) {
      expect(JSON.parse((await run(args, backend(mixed))).text).uncheckedProjects).toEqual([
        { projectId: "tools", error: stopError },
        { projectId: "broken", error: claimsError },
      ]);
    }
    // When nothing at all could be listed, reclaim never prints "Nothing to reclaim.".
    const onlyTimedOut = {
      schemaVersion: 1,
      repositories: [mixed.repositories[1]],
    };
    expect((await run(["reclaim"], backend(onlyTimedOut))).text).toBe(
      ["Not checked, because time ran out:", "  Tools"].join("\n"),
    );
    const onlyFailed = {
      schemaVersion: 1,
      repositories: [mixed.repositories[2]],
    };
    const failedText = (await run(["reclaim"], backend(onlyFailed))).text;
    expect(failedText).toBe(
      [
        "Not checked:",
        "  Broken: directory retention state unavailable (checkout_use_state_invalid)",
      ].join("\n"),
    );
    expect(failedText).not.toContain("time ran out");
    expect(failedText).not.toContain("Nothing to reclaim.");
  });
});

describe("dure storage refusals", () => {
  it("says another scan is running when the backend is busy", async () => {
    const fake = backend();
    fake.requestBackend.mockRejectedValue(
      new BackendTransportError("backend_transport_remote_error", {
        details: { code: "storage_busy", disposition: "retry_same" },
      }),
    );
    const { status, errors } = await run([], fake);
    expect(status).toBe(2);
    expect(errors).toBe("Another storage scan is running on this backend; try again shortly.");
  });

  it("suggests --project when the report is larger than the CLI reads", async () => {
    const fake = backend();
    fake.requestBackend.mockRejectedValue(new BackendTransportError("backend_transport_output_limit"));
    const { status, errors } = await run([], fake);
    expect(status).toBe(2);
    expect(errors).toBe(
      "The storage report is larger than the CLI reads at once (2 MiB). Narrow it with --project PROJECT; dure projects list shows them.",
    );
  });

  it("suggests one project when measuring them all outlasts the deadline", async () => {
    for (const failure of [
      new BackendTransportError("backend_transport_timeout"),
      new BackendTransportError("backend_transport_remote_error", {
        details: { code: "backend_request_deadline_exceeded", disposition: "retry_same" },
      }),
    ]) {
      const fake = backend();
      fake.requestBackend.mockRejectedValue(failure);
      expect((await run([], fake)).errors).toBe(
        "Measuring every project on this host took too long. Measure one with --project PROJECT; dure projects list shows them.",
      );
      expect((await run(["--project", "app"], fake)).errors).toMatch(/^Could not measure storage: /u);
    }
    // A backend that never answered has measured nothing.
    const silent = backend();
    silent.resolveBackend = vi.fn(async () => ({
      profile: silent.profile,
      error: new BackendTransportError("backend_transport_timeout"),
    }));
    expect((await run([], silent)).errors).toMatch(/^Could not measure storage: /u);
    expect(silent.requestBackend).not.toHaveBeenCalled();
  });

  it("tells an older backend to update and activate", async () => {
    const fake = backend();
    fake.requestBackend.mockRejectedValue(
      new BackendTransportError("backend_transport_capability_missing", {
        details: { capability: "storage.v1" },
      }),
    );
    const { status, errors } = await run([], fake);
    expect(status).toBe(2);
    expect(errors).toBe(
      "This backend is too old for this dure storage (storage.v1). Update Dure on that host, then run `dure backend activate` there (its agents keep running, and Chats keep their turn and the commands they started).",
    );
  });

  it("names an unknown project and reports the transport error in JSON", async () => {
    const fake = backend();
    fake.requestBackend.mockRejectedValue(
      new BackendTransportError("backend_transport_remote_error", {
        details: { code: "backend_project_not_found", disposition: "terminal" },
      }),
    );
    expect((await run(["--project", "gone"], fake)).errors).toMatch(/^No project with that name or ID/u);
    const { status, text } = await run(["--project", "gone", "--json"], fake);
    expect(status).toBe(2);
    expect(JSON.parse(text).error.remoteCode).toBe("backend_project_not_found");
  });

  it("reports store migration backup space when present (#1997)", () => {
    const withBackups = {
      ...inspected,
      storeBackups: { count: 2, bytes: 4.5 * GIB },
    };
    const text = formatStorage(withBackups, { backendId: "local" });
    expect(text).toContain("Store backups 4.5 GiB in 2 migration backups");

    const emptyProjectsWithBackup = {
      schemaVersion: 1,
      repositories: [],
      storeBackups: { count: 1, bytes: 512 * 1024 * 1024 },
    };
    expect(formatStorage(emptyProjectsWithBackup, { backendId: "local" })).toBe(
      "Store backups 512 MiB in 1 migration backup\nNo projects are registered on this backend.",
    );
  });

  it("offers and reclaims ignored CACHEDIR.TAG build outputs of merged unused worktrees (#2685)", async () => {
    const withBuildOutput = structuredClone(inspected);
    const byHand = withBuildOutput.repositories[0].storage.checkouts.find((c) => c.branch === "by-hand");
    byHand.reclaimableBuildOutputs = [
      { checkoutPath: "/work/app/.worktrees/by-hand", relativePath: "target", sizeBytes: 24 * GIB },
    ];
    const fake = backend(withBuildOutput);
    fake.requestBackend = vi.fn(async (_profile, request) => {
      fake.requests.push(request);
      if (request.operation === "storage.inspect") return { result: withBuildOutput };
      if (request.operation === "storage.reclaim" && request.body.buildOutputs) {
        return { result: { schemaVersion: 1, outcomes: [{ outcome: "removed", freedBytes: 24 * GIB }] } };
      }
      return { result: { schemaVersion: 1, outcomes: [{ outcome: "removed", freedBytes: 31 * GIB }] } };
    });

    expect(formatStorage(withBuildOutput, { backendId: "local" })).toContain(
      "Reclaimable build output 1 folder, 24.0 GiB (merged, unused; code stays)",
    );

    const preview = await run(["reclaim"], fake);
    expect(preview.status).toBe(0);
    expect(preview.text).toContain("Reclaimable build output 1 folder, 24.0 GiB");
    expect(preview.text).toContain(".worktrees/by-hand/target");
    expect(preview.text).toContain("build output only · merged (code and commits stay)");

    const previewJson = await run(["reclaim", "--json"], fake);
    expect(previewJson.status).toBe(0);
    expect(JSON.parse(previewJson.text).reclaimableBuildOutputs).toEqual([
      {
        projectId: "app",
        checkoutPath: "/work/app/.worktrees/by-hand",
        relativePath: "target",
        branch: "by-hand",
        sizeBytes: 24 * GIB,
      },
    ]);

    const applied = await run(["reclaim", "--yes"], fake);
    expect(applied.status).toBe(0);
    expect(applied.text).toContain("removed .worktrees/by-hand/target (24.0 GiB)");
    expect(applied.text).toContain("Removed 2 worktrees and 1 build output folder");
    expect(fake.requests.some((request) => request.operation === "storage.reclaim" && request.body.buildOutputs?.length === 1)).toBe(true);
  });

  it("measures and prints agent conversations when the backend advertises storage.conversations.v1 (#4898)", async () => {
    const conversations = {
      schemaVersion: 1,
      oldCutoffDays: 14,
      retention: {
        claude: { present: true, cleanupPeriodDays: 30, isDefault: true, settingsPath: "/home/u/.claude/settings.json" },
        gemini: { present: false, enabled: true, maxAge: "30d" },
      },
      snapshot: {
        schemaVersion: 1,
        measuredAtMs: 1_798_432_618_000,
        stoppedEarly: false,
        elapsedMs: 1_200,
        totalBytes: 45 * GIB,
        fileCount: 320,
        oldBytes: 32 * GIB,
        oldConversationCount: 18,
        helperBytes: 12 * GIB,
        projects: [
          {
            projectId: "app",
            displayName: "App",
            totalBytes: 41 * GIB,
            fileCount: 300,
            oldBytes: 30 * GIB,
            oldConversationCount: 16,
            helperBytes: 12 * GIB,
            providers: [
              { provider: "claude", totalBytes: 38 * GIB, fileCount: 280, oldBytes: 28 * GIB, oldConversationCount: 15, helperBytes: 12 * GIB },
              { provider: "codex", totalBytes: 3 * GIB, fileCount: 20, oldBytes: 2 * GIB, oldConversationCount: 1 },
            ],
          },
        ],
        other: {
          totalBytes: 4 * GIB,
          fileCount: 20,
          oldBytes: 2 * GIB,
          oldConversationCount: 2,
          providers: [
            { provider: "antigravity", totalBytes: 4 * GIB, fileCount: 20, oldBytes: 2 * GIB, oldConversationCount: 2 },
          ],
        },
        providersWithoutCleanup: ["codex", "antigravity"],
      },
    };
    const fake = backend(inspected, {
      capabilities: ["storage.v1", "storage.time_limit.v1", "storage.conversations.v1", "projects.list"],
    });
    const baseRequest = fake.requestBackend;
    fake.requestBackend = vi.fn(async (profile, request, options) => {
      if (request.operation === "storage.conversations.inspect") {
        fake.requests.push(request);
        return { result: conversations };
      }
      return baseRequest(profile, request, options);
    });

    const plain = await run([], fake);
    expect(plain.status).toBe(0);
    expect(plain.text).toContain("Agent conversations");
    expect(plain.text).toContain("45.0 GiB in 320 files · 32.0 GiB from agents that ended more than 14 days ago · 12.0 GiB in helpers");
    expect(plain.text).toContain("App · 41.0 GiB · 30.0 GiB old · Claude Code 38.0 GiB, Codex 3.0 GiB");
    expect(plain.text).toContain("Other folders · 4.0 GiB · 2.0 GiB old (outside your projects, or started outside Dure)");
    expect(plain.text).toContain("Claude Code removes its conversations after 30 days by itself.");
    expect(plain.text).toContain("Codex and Antigravity keep conversations until they're removed.");

    const asJson = await run(["--json"], fake);
    expect(asJson.status).toBe(0);
    expect(JSON.parse(asJson.text).conversations).toEqual(conversations);

    // Reclaim never touches conversations.
    fake.requests.length = 0;
    const reclaim = await run(["reclaim"], fake);
    expect(reclaim.status).toBe(0);
    expect(fake.requests.some((request) => request.operation === "storage.conversations.inspect")).toBe(false);
  });

  it("formats stopped-early conversation measurements and disabled Claude persistence", () => {
    const partial = {
      ...inspected,
      conversations: {
        schemaVersion: 1,
        oldCutoffDays: 14,
        retention: {
          claude: { present: true, cleanupPeriodDays: 0, isDefault: false },
          gemini: { present: true, enabled: true, maxAge: "7d" },
        },
        snapshot: {
          schemaVersion: 1,
          measuredAtMs: 1_798_432_618_000,
          stoppedEarly: true,
          elapsedMs: 30_000,
          totalBytes: 18 * GIB,
          fileCount: 90,
          oldBytes: 0,
          oldConversationCount: 0,
          projects: [
            {
              projectId: "app",
              displayName: "App",
              totalBytes: 18 * GIB,
              fileCount: 90,
              oldBytes: 0,
              oldConversationCount: 0,
              providers: [{ provider: "claude", totalBytes: 18 * GIB, fileCount: 90, oldBytes: 0, oldConversationCount: 0 }],
            },
          ],
          providersWithoutCleanup: [],
        },
      },
    };
    const text = formatStorage(partial, { backendId: "local" });
    expect(text).toContain("At least 18.0 GiB in 90 files · stopped after 30 seconds");
    // Single provider: omits provider breakdown.
    expect(text).toContain("  App · 18.0 GiB\n");
    expect(text).toContain("Claude Code is set not to keep conversations.");
    expect(text).toContain("Gemini CLI removes its conversations after 7 days by itself.");

    const subSecond = formatStorage(
      {
        ...partial,
        conversations: {
          ...partial.conversations,
          snapshot: { ...partial.conversations.snapshot, elapsedMs: 200 },
        },
      },
      { backendId: "local" },
    );
    expect(subSecond).toContain("At least 18.0 GiB in 90 files · stopped after 1 second");
    expect(subSecond).not.toContain("1 seconds");
  });

  it("still prints worktrees when conversations inspection is refused (e.g. storage_busy) (#4898)", async () => {
    const fake = backend(inspected, {
      capabilities: ["storage.v1", "storage.time_limit.v1", "storage.conversations.v1", "projects.list"],
    });
    const baseRequest = fake.requestBackend;
    fake.requestBackend = vi.fn(async (profile, request, options) => {
      if (request.operation === "storage.conversations.inspect") {
        throw new BackendTransportError("backend_transport_remote_error", {
          details: { code: "storage_busy", disposition: "retry_same" },
        });
      }
      return baseRequest(profile, request, options);
    });

    const plain = await run([], fake);
    expect(plain.status).toBe(0);
    expect(plain.text).toContain("App");
    expect(plain.text).toContain("Build output");
    expect(plain.text).toContain("Agent conversations");
    expect(plain.text).toContain("Another storage scan is running on this backend; try again shortly.");

    const asJson = await run(["--json"], fake);
    expect(asJson.status).toBe(0);
    const body = JSON.parse(asJson.text);
    expect(body.repositories).toHaveLength(inspected.repositories.length);
    expect(body.conversations).toBeUndefined();
  });

  it("keeps worktrees with non-regenerable ignored files on --yes alone and removes them only with --include-ignored (#4806)", async () => {
    expect(parseStorageCommand(["reclaim", "--include-ignored", "--yes"])).toEqual({
      action: "reclaim",
      includeIgnored: true,
      yes: true,
    });
    expect(() => parseStorageCommand(["--include-ignored"])).toThrow(/Unknown option/);

    const withIgnored = structuredClone(inspected);
    const digest = "a".repeat(64);
    const hasEnv = {
      path: "/work/app/.worktrees/has-env",
      branch: "has-env",
      main: false,
      buildOutputBytes: 4 * GIB,
      reclaim: {
        instance: instance("has-env"),
        branch: "has-env",
        hold: "ignored_files",
        sizeBytes: 5 * GIB,
        ignoredFiles: { entries: [".env", "output/"], more: 2, digest },
      },
      reclaimReason: null,
      reclaimableBuildOutputs: [
        { checkoutPath: "/work/app/.worktrees/has-env", relativePath: "target", sizeBytes: 4 * GIB },
      ],
    };
    const unknownHold = linked("future", 1 * GIB, { hold: "future_reason" });
    withIgnored.repositories[0].storage.checkouts.push(hasEnv, unknownHold);

    const inspectedText = formatStorage(withIgnored, { all: true, backendId: "local" });
    expect(inspectedText).toContain(".worktrees/has-env");
    expect(inspectedText).toContain("ignored files: .env, output/ and 2 more");
    expect(inspectedText).toContain("Kept for ignored files 1 worktree, 5.0 GiB");
    expect(inspectedText).toContain("future_reason");

    const fake = backend(withIgnored);
    fake.requestBackend = vi.fn(async (_profile, request) => {
      fake.requests.push(request);
      if (request.operation === "storage.inspect") return { result: withIgnored };
      if (request.operation === "storage.reclaim" && request.body.buildOutputs) {
        return { result: { schemaVersion: 1, outcomes: [{ outcome: "removed", freedBytes: 4 * GIB }] } };
      }
      return { result: { schemaVersion: 1, outcomes: [{ outcome: "removed", freedBytes: 5 * GIB }] } };
    });

    const preview = await run(["reclaim"], fake);
    expect(preview.status).toBe(0);
    expect(preview.text).toContain("Kept for ignored files 1 worktree, 5.0 GiB");
    expect(preview.text).toContain("ignored files: .env, output/ and 2 more");
    expect(preview.text).toContain("--include-ignored");

    const previewJson = await run(["reclaim", "--json"], fake);
    expect(JSON.parse(previewJson.text).keptForIgnoredFiles).toEqual([
      {
        projectId: "app",
        path: "/work/app/.worktrees/has-env",
        branch: "has-env",
        sizeBytes: 5 * GIB,
        ignoredFiles: { entries: [".env", "output/"], more: 2, digest },
      },
    ]);

    // --yes alone never removes the ignored-files worktree.
    fake.requests.length = 0;
    const yesOnly = await run(["reclaim", "--yes"], fake);
    expect(yesOnly.status).toBe(0);
    expect(
      fake.requests.filter(
        (request) =>
          request.operation === "storage.reclaim" &&
          request.body.instances?.some((item) => item.instanceToken === "dwt1_has-env"),
      ),
    ).toEqual([]);
    expect(yesOnly.text).toContain("Kept 1 worktree with ignored files");

    // --include-ignored without --yes is still a dry run.
    fake.requests.length = 0;
    const dryIgnored = await run(["reclaim", "--include-ignored"], fake);
    expect(dryIgnored.status).toBe(0);
    expect(fake.requests.every((request) => request.operation === "storage.inspect")).toBe(true);

    // --include-ignored --yes sends the shown digest in includeIgnored only for
    // the ignored-files worktree and skips reclaiming its build output separately.
    fake.requests.length = 0;
    const withFlag = await run(["reclaim", "--include-ignored", "--yes"], fake);
    expect(withFlag.status).toBe(0);
    const reclaimCalls = fake.requests.filter((request) => request.operation === "storage.reclaim");
    expect(reclaimCalls).toHaveLength(3);
    const hasEnvCall = reclaimCalls.find((call) => call.body.instances?.[0]?.instanceToken === "dwt1_has-env");
    expect(hasEnvCall?.body.includeIgnored).toEqual([digest]);
    const cleanCalls = reclaimCalls.filter((call) => call.body.instances?.[0]?.instanceToken !== "dwt1_has-env");
    expect(cleanCalls.every((call) => call.body.includeIgnored === undefined)).toBe(true);
    expect(reclaimCalls.some((call) => call.body.buildOutputs)).toBe(false);

    // If the backend reports a changed digest, the CLI prints the new ignored file names.
    const changed = backend(withIgnored);
    changed.requestBackend = vi.fn(async (_profile, request) => {
      if (request.operation === "storage.inspect") return { result: withIgnored };
      if (request.body.instances?.[0]?.instanceToken === "dwt1_has-env") {
        return {
          result: {
            schemaVersion: 1,
            outcomes: [
              {
                outcome: "kept",
                hold: "ignored_files",
                ignoredFiles: { entries: [".env", ".env.local"], more: 3, digest: "b".repeat(64) },
              },
            ],
          },
        };
      }
      return { result: { schemaVersion: 1, outcomes: [{ outcome: "removed", freedBytes: 31 * GIB }] } };
    });
    const stale = await run(["reclaim", "--include-ignored", "--yes"], changed);
    expect(stale.status).toBe(0);
    expect(stale.text).toContain("kept .worktrees/has-env: ignored files: .env, .env.local and 3 more");
  });

  it("offers and removes worktrees whose size was not measured in time without printing 0 KiB", async () => {
    const partial = structuredClone(inspected);
    partial.repositories[0].storage.checkouts = [
      { path: "/work/app", branch: "main", main: true, buildOutputBytes: 0, reclaim: null, reclaimReason: null },
      linked("sized", 0, { reason: "merged", sizeBytes: 12 * GIB }),
      linked("unsized", 0, { reason: "no_session", sizeBytes: null }),
    ];
    partial.repositories.pop();
    const { text: plan } = await run(["reclaim"], backend(partial));
    expect(plan).toContain("Reclaimable 2 worktrees, at least 12.0 GiB");
    expect(plan).toContain("   12.0 GiB  .worktrees/sized    merged");
    expect(plan).toContain("          —  .worktrees/unsized  no session");
    expect(plan).not.toContain("0 KiB");

    const allUnsized = structuredClone(partial);
    allUnsized.repositories[0].storage.checkouts = [
      { path: "/work/app", branch: "main", main: true, buildOutputBytes: 0, reclaim: null, reclaimReason: null },
      linked("unsized", 0, { reason: "merged", sizeBytes: null }),
    ];
    const { text: storageText } = await run([], backend(allUnsized));
    expect(storageText).toContain("  Reclaimable 1 worktree\n");
    expect(storageText).not.toContain("Reclaimable 1 worktree, 0 KiB");

    const { text: unsizedPlan } = await run(["reclaim"], backend(allUnsized));
    expect(unsizedPlan).toContain("Reclaimable 1 worktree\n          —  .worktrees/unsized  merged");

    const { text: jsonPlan } = await run(["reclaim", "--json"], backend(allUnsized));
    expect(JSON.parse(jsonPlan).reclaimable[0].sizeBytes).toBeNull();

    const fake = backend(allUnsized);
    const { status, text: removed } = await run(["reclaim", "--yes"], fake);
    expect(status).toBe(0);
    expect(removed).toContain("removed .worktrees/unsized (31.0 GiB)");
    expect(fake.requests[1].operation).toBe("storage.reclaim");
  });

  it("negotiates partialBuildOutput and uses neutral incomplete wording without blaming a timeout", async () => {
    const unknownOnly = structuredClone(inspected);
    unknownOnly.repositories.pop();
    unknownOnly.repositories[0].storage.unmeasured = [];
    unknownOnly.repositories[0].storage.checkouts = [
      {
        path: "/work/app",
        branch: "main",
        main: true,
        buildOutputBytes: 0,
        buildOutputIncomplete: true,
        reclaim: null,
        reclaimReason: null,
      },
      {
        ...linked("unsized", 0, { reason: "merged", sizeBytes: null }),
        buildOutputIncomplete: true,
      },
    ];
    // Backend advertising `storage.partial_build_output.v1` receives `partialBuildOutput: true`.
    const capable = backend(unknownOnly, {
      capabilities: ["storage.v1", "storage.time_limit.v1", "storage.partial_build_output.v1", "projects.list"],
    });
    const { text: unknownText } = await run(["--all"], capable);
    expect(capable.requests[0]).toEqual({
      operation: "storage.inspect",
      body: { schemaVersion: 1, timeLimitMs: 150_000, partialBuildOutput: true },
      requiredCapabilities: ["storage.v1", "storage.time_limit.v1", "storage.partial_build_output.v1"],
    });
    expect(unknownText).toContain(
      "Not complete: some build output could not be measured in full. A size with ≥ is what was read.",
    );
    expect(unknownText).not.toContain("time ran out");
    expect(unknownText).not.toContain("NaN");
    expect(unknownText).toContain("Build output unknown; 2 of 2 checkouts not measured in full");
    expect(unknownText).toMatch(/—  \(main checkout\)\s+not measured/u);
    expect(unknownText).toMatch(/—  \.worktrees\/unsized\s+reclaimable · merged/u);
    expect(unknownText).not.toContain("0 KiB in 0 of 2 checkouts");

    // Without `timeLimitMs` (e.g. a read error on a backend without time limits),
    // `formatStorage` never prints `NaN seconds` or claims the deadline expired.
    const withoutLimit = formatStorage(unknownOnly, { all: true, backendId: "local" });
    expect(withoutLimit).toContain(
      "Not complete: some build output could not be measured in full. A size with ≥ is what was read.",
    );
    expect(withoutLimit).not.toContain("NaN");
    expect(withoutLimit).not.toContain("time ran out");

    const partial = structuredClone(inspected);
    partial.repositories.pop();
    partial.repositories[0].storage.unmeasured = [];
    partial.repositories[0].storage.checkouts = [
      {
        path: "/work/app",
        branch: "main",
        main: true,
        buildOutputBytes: 12 * GIB,
        buildOutputIncomplete: true,
        reclaim: null,
        reclaimReason: null,
      },
      {
        ...linked("unsized", 0, { reason: "merged", sizeBytes: null }),
        buildOutputIncomplete: true,
      },
    ];
    // Older backend without `storage.partial_build_output.v1` is never sent `partialBuildOutput`.
    const legacy = backend(partial);
    const { text: partialText } = await run(["--all"], legacy);
    expect(legacy.requests[0].body.partialBuildOutput).toBeUndefined();
    expect(legacy.requests[0].requiredCapabilities).toEqual(["storage.v1", "storage.time_limit.v1"]);
    expect(partialText).toContain("Build output at least 12.0 GiB; 2 of 2 checkouts not measured in full");
    expect(partialText).toMatch(/≥12\.0 GiB  \(main checkout\)\s+not measured in full/u);
    expect(partialText).toMatch(/—  \.worktrees\/unsized\s+reclaimable · merged/u);
    expect(partialText).toContain("Reclaimable 1 worktree");
  });
});
