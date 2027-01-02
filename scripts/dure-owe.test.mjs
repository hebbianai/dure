import { describe, expect, it, vi } from "vitest";
import { backendModuleCommand } from "../cli/lib/backend-module-commands.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { parseCommitmentDue } from "../cli/lib/due-time.mjs";
import {
  formatCommitmentList,
  formatCommitmentShow,
  parseOweCommand,
  runOweCommand,
} from "../cli/lib/owe-command.mjs";

const NOW = Date.UTC(2027, 0, 2, 10, 0, 0); // 2027-01-02T10:00:00Z
const HOUR = 3_600_000;

function makeHarness({ capabilities = ["commitments.v1"], handler } = {}) {
  const requests = [];
  const resolveCalls = [];
  const stdout = [];
  const stderr = [];
  const run = (args, { command = "owe", environment = {}, now = () => NOW } = {}) =>
    runOweCommand(command, args, {
      resolveBackend: async (selector, opts) => {
        resolveCalls.push({ selector, opts });
        return {
          profile: { id: selector?.backend ?? "local", expected: { capabilities } },
          transportOptions: {},
        };
      },
      requestBackend: async (_profile, request) => {
        requests.push(request);
        if (handler) return { result: handler(request) };
        return { result: { schemaVersion: 1 } };
      },
      environment,
      now,
      output: (line) => stdout.push(line),
      errorOutput: (line) => stderr.push(line),
    });
  return { requests, resolveCalls, stdout, stderr, run };
}

describe("parseCommitmentDue", () => {
  it("parses ISO timestamps with zones, durations, and +duration shorthand", () => {
    expect(parseCommitmentDue({ due: "2027-01-03T12:00:00Z" }, NOW)).toEqual({
      dueAtMs: Date.UTC(2027, 0, 3, 12, 0, 0),
    });
    expect(parseCommitmentDue({ due: "2027-01-03T12:00+09:00" }, NOW)).toEqual({
      dueAtMs: Date.UTC(2027, 0, 3, 3, 0, 0),
    });
    expect(parseCommitmentDue({ due: "2027-01-03T12:00:00.123456Z" }, NOW)).toEqual({
      dueAtMs: Date.UTC(2027, 0, 3, 12, 0, 0, 123),
    });
    expect(parseCommitmentDue({ in: "30m" }, NOW)).toEqual({
      dueAtMs: NOW + 30 * 60_000,
    });
    expect(parseCommitmentDue({ in: "1h30m" }, NOW)).toEqual({
      dueAtMs: NOW + 90 * 60_000,
    });
    expect(parseCommitmentDue({ due: "+2h" }, NOW)).toEqual({
      dueAtMs: NOW + 2 * HOUR,
    });
  });

  it("parses local clock times, month-day times, YYYY-MM-DD HH:MM, and tomorrow", () => {
    const localNow = new Date(NOW);
    const localHour = localNow.getHours();
    const localMin = localNow.getMinutes();
    const sameClock = `${String(localHour).padStart(2, "0")}:${String(localMin).padStart(2, "0")}`;
    const resolvedClock = parseCommitmentDue({ due: sameClock }, NOW);
    expect(resolvedClock.dueAtMs).toBeGreaterThan(NOW);
    expect(resolvedClock.dueAtMs).toBeLessThanOrEqual(NOW + 24 * HOUR);
    const clockDate = new Date(resolvedClock.dueAtMs);
    expect([clockDate.getHours(), clockDate.getMinutes()]).toEqual([localHour, localMin]);

    const monthDay = parseCommitmentDue({ due: "Jan 3 12:00" }, NOW);
    expect(monthDay.usage).toBeUndefined();
    const mdDate = new Date(monthDay.dueAtMs);
    expect([mdDate.getFullYear(), mdDate.getMonth(), mdDate.getDate(), mdDate.getHours(), mdDate.getMinutes()])
      .toEqual([2027, 0, 3, 12, 0]);

    // A month-day earlier than now rolls forward to next year.
    const nextYear = parseCommitmentDue({ due: "Jan 1 09:00" }, NOW);
    expect(nextYear.usage).toBeUndefined();
    expect(new Date(nextYear.dueAtMs).getFullYear()).toBe(2028);

    const localIso = parseCommitmentDue({ due: "2027-01-04 15:30" }, NOW);
    expect(localIso.usage).toBeUndefined();
    const isoDate = new Date(localIso.dueAtMs);
    expect([isoDate.getFullYear(), isoDate.getMonth(), isoDate.getDate(), isoDate.getHours(), isoDate.getMinutes()])
      .toEqual([2027, 0, 4, 15, 30]);

    const tomorrow = parseCommitmentDue({ due: "tomorrow 09:00" }, NOW);
    expect(tomorrow.usage).toBeUndefined();
    expect(tomorrow.dueAtMs).toBeGreaterThan(NOW);
    expect(new Date(tomorrow.dueAtMs).getHours()).toBe(9);
  });

  it("handles DST repeated hours and nonexistent spring-forward times accurately", () => {
    vi.stubEnv("TZ", "America/New_York");
    try {
      const dstNow = Date.parse("2026-11-01T01:45:00-04:00");
      const expectedSecond = Date.parse("2026-11-01T01:30:00-05:00");
      expect(parseCommitmentDue({ due: "01:30" }, dstNow)).toEqual({ dueAtMs: expectedSecond });
      expect(parseCommitmentDue({ due: "today 01:30" }, dstNow)).toEqual({ dueAtMs: expectedSecond });
      expect(parseCommitmentDue({ due: "2026-11-01 01:30" }, dstNow)).toEqual({ dueAtMs: expectedSecond });
      expect(parseCommitmentDue({ due: "Nov 1 01:30" }, dstNow)).toEqual({ dueAtMs: expectedSecond });

      const springNow = Date.parse("2026-03-08T00:30:00-05:00");
      expect(parseCommitmentDue({ due: "2026-03-08 02:30" }, springNow).usage).toContain("--due");
      expect(parseCommitmentDue({ due: "Mar 8 02:30" }, springNow).usage).toContain("--due");
    } finally {
      vi.unstubAllEnvs();
    }
  });

  it("rejects invalid dates, past times, conflicting flags, and excessive horizons", () => {
    expect(parseCommitmentDue({}, NOW).usage).toContain("--due");
    expect(parseCommitmentDue({ due: "09:00", in: "1h" }, NOW).usage).toContain("not both");
    expect(parseCommitmentDue({ due: "2026-12-01T00:00Z" }, NOW).usage).toContain("future");
    expect(parseCommitmentDue({ due: "2027-02-30T12:00Z" }, NOW).usage).toContain("--due");
    expect(parseCommitmentDue({ due: "2027-04-31T12:00+09:00" }, NOW).usage).toContain("--due");
    expect(parseCommitmentDue({ due: "Feb 30 2027 12:00" }, NOW).usage).toContain("--due");
    expect(parseCommitmentDue({ due: "2035-01-01T00:00Z" }, NOW).usage).toContain("5 years");
    expect(parseCommitmentDue({ in: "1h1h" }, NOW).usage).toContain("--in");
  });
});

describe("parseOweCommand and module wiring", () => {
  it("dispatches dure owe and dure owes through backendModuleCommand", () => {
    expect(backendModuleCommand("owe", ["list"])).toEqual({ name: "owe", args: ["list"] });
    expect(backendModuleCommand("owes", ["--all"])).toEqual({ name: "owes", args: ["--all"] });
    expect(backendModuleCommand("help", ["owe"])).toEqual({ name: "owe", args: ["--help"] });
  });

  it("parses add, list, default list, show, move, done, cancel, and -- separator", () => {
    expect(parseOweCommand("owe", [])).toEqual({ action: "list", positional: [] });
    expect(parseOweCommand("owes", ["--all", "--status", "done"])).toMatchObject({
      action: "list",
      all: true,
      status: "done",
    });
    expect(
      parseOweCommand("owe", ["add", "--to", "lead", "--due", "09:00", "--", "--flag-like", "text"]),
    ).toMatchObject({
      action: "add",
      to: "lead",
      due: "09:00",
      text: "--flag-like text",
    });
    expect(parseOweCommand("owe", ["move", "owe-1234", "--in", "2h", "Waiting", "on", "CI"])).toMatchObject({
      action: "move",
      commitmentId: "owe-1234",
      in: "2h",
      note: "Waiting on CI",
    });
    expect(parseOweCommand("owe", ["done", "owe-1234", "--note", "Merged"])).toMatchObject({
      action: "done",
      commitmentId: "owe-1234",
      note: "Merged",
    });
    expect(parseOweCommand("owe", ["done", "owe-1234", "--note", "--flag-like"])).toMatchObject({
      action: "done",
      commitmentId: "owe-1234",
      note: "--flag-like",
    });
    expect(() => parseOweCommand("owe", ["add", "--due", "09:00", "missing to"])).toThrow(/--to/);
    expect(() => parseOweCommand("owe", ["list", "--by", "--json"])).toThrow(/--by needs a value/);
    expect(() => parseOweCommand("owe", ["show", "   "])).toThrow(/commitment ID/);
    expect(() => parseOweCommand("owe", ["unknown"])).toThrow(/Unknown subcommand/);
    expect(() => parseOweCommand("owe", ["list", "--status", "bogus"])).toThrow(/--status/);
  });
});

describe("runOweCommand", () => {
  it("adds, lists, shows, moves, completes, and cancels commitments", async () => {
    const sample = {
      schemaVersion: 1,
      commitmentId: "owe-a1b2c3d4e5",
      owner: "scout",
      ownerAgentId: "agent-scout",
      counterpart: "lead",
      counterpartKind: "agent",
      counterpartAgentId: "agent-lead",
      text: "Decision on rollout",
      dueAtMs: NOW + 2 * HOUR,
      status: "open",
      createdAtMs: NOW,
      updatedAtMs: NOW,
    };

    const h = makeHarness({
      handler: (req) => {
        if (req.operation === "commitment.add") {
          return { schemaVersion: 1, commitment: sample, created: true };
        }
        if (req.operation === "commitment.list") {
          return {
            schemaVersion: 1,
            commitments: [sample],
            complete: true,
            callerAgentId: "agent-lead",
          };
        }
        if (req.operation === "commitment.show") {
          return { schemaVersion: 1, commitment: { ...sample, wokenAtMs: NOW + 2 * HOUR, wakeOutcome: "sent" } };
        }
        if (req.operation === "commitment.move") {
          return { schemaVersion: 1, commitment: { ...sample, dueAtMs: req.body.dueAtMs, note: req.body.note }, changed: true };
        }
        if (req.operation === "commitment.done") {
          return { schemaVersion: 1, commitment: { ...sample, status: "done", note: req.body.note }, changed: true };
        }
        if (req.operation === "commitment.cancel") {
          return { schemaVersion: 1, commitment: { ...sample, status: "cancelled" }, changed: true };
        }
        throw new Error(`unexpected operation ${req.operation}`);
      },
    });

    expect(
      await h.run(["add", "--to", "lead", "--in", "2h", "Decision on rollout"], {
        environment: { DURE_AGENT_ID: "agent-scout" },
      }),
    ).toBe(0);
    expect(h.requests[0]).toEqual({
      operation: "commitment.add",
      requiredCapabilities: ["commitments.v1"],
      body: {
        schemaVersion: 1,
        to: "lead",
        dueAtMs: NOW + 2 * HOUR,
        text: "Decision on rollout",
        caller: { agentId: "agent-scout" },
      },
    });
    expect(h.stdout[0]).toContain("Recorded owe-a1b2c3d4e5");

    expect(
      await h.run(["list"], { environment: { DURE_AGENT_ID: "agent-lead" } }),
    ).toBe(0);
    expect(h.stdout[1]).toContain("scout -> lead (you)");
    expect(h.stdout[1]).toContain("in 2h");

    expect(await h.run(["show", "owe-a1b2c3d4e5"])).toBe(0);
    expect(h.stdout[2]).toContain("Wake:        sent");

    expect(
      await h.run(["move", "owe-a1b2c3d4e5", "--in", "4h", "Blocked on CI"], {
        environment: { DURE_AGENT_ID: "agent-scout" },
      }),
    ).toBe(0);
    expect(h.stdout[3]).toContain("Moved owe-a1b2c3d4e5");
    expect(h.requests[3].body.caller).toEqual({ agentId: "agent-scout" });

    expect(
      await h.run(["done", "owe-a1b2c3d4e5", "Shipped"], {
        environment: { DURE_AGENT_ID: "agent-scout" },
      }),
    ).toBe(0);
    expect(h.stdout[4]).toContain("Done owe-a1b2c3d4e5");
    expect(h.requests[4].body.caller).toEqual({ agentId: "agent-scout" });

    expect(
      await h.run(["cancel", "owe-a1b2c3d4e5", "--json"], {
        environment: { DURE_AGENT_ID: "agent-scout" },
      }),
    ).toBe(0);
    expect(JSON.parse(h.stdout[5]).commitment.status).toBe("cancelled");
    expect(h.requests[5].body.caller).toEqual({ agentId: "agent-scout" });

    // Mutations ask resolveBackend for takesChanges: true; reads do not.
    expect(h.resolveCalls.map((call) => call.opts?.takesChanges ?? false)).toEqual([
      true,  // add
      false, // list
      false, // show
      true,  // move
      true,  // done
      true,  // cancel
    ]);
  });

  it("explains clearly when an older backend lacks commitments.v1", async () => {
    const h = makeHarness({
      handler: () => {
        throw new BackendTransportError("backend_transport_capability_missing", {
          details: { capability: "commitments.v1" },
        });
      },
    });
    expect(await h.run(["list"])).toBe(2);
    expect(h.stderr[0]).toContain("does not support commitments (commitments.v1)");
  });

  it("formats overdue commitments and detailed show output clearly", () => {
    const overdue = {
      commitmentId: "owe-1111111111",
      owner: "scout",
      ownerAgentId: "agent-1",
      counterpart: "person",
      counterpartKind: "person",
      text: "Send update",
      dueAtMs: NOW - 15 * 60_000,
      status: "open",
      note: "Checking metrics",
      createdAtMs: NOW - HOUR,
    };
    const listed = formatCommitmentList(
      { commitments: [overdue], complete: false, callerAgentId: "agent-1" },
      NOW,
    );
    expect(listed).toContain("OVERDUE 15m");
    expect(listed).toContain("scout (you) -> person");
    expect(listed).toContain("note: Checking metrics");
    expect(listed).toContain("Showing the first 1 commitments");

    const shown = formatCommitmentShow(overdue, NOW);
    expect(shown).toContain("ID:          owe-1111111111");
    expect(shown).toContain("OVERDUE 15m");
  });
});
