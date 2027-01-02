import { describe, expect, it, vi } from "vitest";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import {
  RESERVATION_BLOCKED_EXIT_CODE,
  RESERVATION_CAPABILITY,
  runReserveCommand,
} from "../cli/lib/reserve-command.mjs";
import {
  formatBlackoutSchedule,
  formatHolderLabel,
  formatReservationList,
  formatReservationReceipt,
  formatUtcTime,
} from "../cli/lib/reserve-format.mjs";
import {
  parseDurationMs,
  parseReserveCommand,
  parseUtcWindow,
  parseWeekdays,
} from "../cli/lib/reserve-parse.mjs";

const SAT_14_00_UTC = Date.UTC(2027, 0, 2, 14, 0, 0);
const MIN = 60_000;

function harness(result, { environment = {}, now = SAT_14_00_UTC } = {}) {
  const requestBackend = vi.fn(async (_profile, { operation, body }) => ({
    result: typeof result === "function" ? result(operation, body) : result,
  }));
  const resolveBackend = vi.fn(async ({ backend = "local" }) => ({
    profile: { id: backend, expected: { capabilities: [RESERVATION_CAPABILITY] } },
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
      runReserveCommand(command, args, {
        resolveBackend,
        requestBackend,
        environment,
        now: () => now,
        output,
        errorOutput,
      }),
    text: () => output.mock.calls.map(([line]) => line).join("\n"),
    err: () => errorOutput.mock.calls.map(([line]) => line).join("\n"),
    req: () => requestBackend.mock.calls[0][1],
  };
}

describe("dure reserve parsing", () => {
  it("parses durations, UTC windows, and weekday selectors", () => {
    expect(parseDurationMs("15m")).toBe(15 * MIN);
    expect(parseDurationMs("1h30m")).toBe(90 * MIN);
    expect(parseDurationMs("45s")).toBe(45_000);
    expect(parseDurationMs("1d2h")).toBe(26 * 60 * MIN);
    expect(() => parseDurationMs("15")).toThrow(/Invalid duration/u);
    expect(() => parseDurationMs("0m")).toThrow(/Invalid duration/u);

    expect(parseUtcWindow("14:20-15:04")).toEqual({ startMinuteUtc: 860, endMinuteUtc: 904 });
    expect(parseUtcWindow("23:00-02:00 UTC")).toEqual({ startMinuteUtc: 1380, endMinuteUtc: 120 });
    expect(parseUtcWindow("22:00-00:00")).toEqual({ startMinuteUtc: 1320, endMinuteUtc: 1440 });
    expect(parseUtcWindow("00:00-24:00")).toEqual({ startMinuteUtc: 0, endMinuteUtc: 1440 });
    expect(() => parseUtcWindow("14:20-14:20")).toThrow(/distinct/u);
    expect(() => parseUtcWindow("25:00-26:00")).toThrow(/Invalid start time/u);

    expect(parseWeekdays(undefined)).toEqual([]);
    expect(parseWeekdays("daily")).toEqual([]);
    expect(parseWeekdays("weekdays")).toEqual(["mon", "tue", "wed", "thu", "fri"]);
    expect(parseWeekdays("weekends")).toEqual(["sat", "sun"]);
    expect(parseWeekdays("fri-mon")).toEqual(["mon", "fri", "sat", "sun"]);
    expect(parseWeekdays("mon-sun")).toEqual([]);
    expect(() => parseWeekdays("funday")).toThrow(/Unknown weekday/u);
  });

  it("parses reserve, check, release, list, blackout, and precedence commands", () => {
    expect(
      parseReserveCommand("reserve", [
        "staging-db",
        "--for",
        "15m",
        "--check",
        "--no-preempt",
        "--note",
        "check slot",
      ]),
    ).toMatchObject({
      action: "check",
      resource: "staging-db",
      durationMs: 15 * MIN,
      preempt: false,
      note: "check slot",
    });

    expect(parseReserveCommand("reserve", ["release", "res-0123456789abcdef"])).toMatchObject({
      action: "release",
      reservationId: "res-0123456789abcdef",
      resource: undefined,
      all: false,
    });
    expect(
      parseReserveCommand("reserve", ["--release", "staging-db", "--holder", "worker-1"]),
    ).toMatchObject({
      action: "release",
      reservationId: undefined,
      resource: "staging-db",
      holder: "worker-1",
      all: false,
    });
    expect(parseReserveCommand("reserve", ["release", "staging-db", "--all"])).toMatchObject({
      action: "release",
      resource: "staging-db",
      all: true,
    });
    expect(() =>
      parseReserveCommand("reserve", ["release", "staging-db", "--all", "--holder", "worker-1"]),
    ).toThrow(/either --holder or --all/u);
    expect(() =>
      parseReserveCommand("reserve", ["staging-db", "--for", "15m", "--note", "--json"]),
    ).toThrow(/--note needs a value/u);

    expect(parseReserveCommand("reservations", ["staging-db", "--json"])).toMatchObject({
      action: "list",
      section: "all",
      resource: "staging-db",
      json: true,
    });
    expect(
      parseReserveCommand("reserve", [
        "blackout",
        "add",
        "billing-svc",
        "14:20-15:04",
        "--days",
        "mon-fri",
        "--override-precedence",
        "-50",
        "--label",
        "quiet",
      ]),
    ).toMatchObject({
      action: "blackout_put",
      resource: "billing-svc",
      daysOfWeek: ["mon", "tue", "wed", "thu", "fri"],
      startMinuteUtc: 860,
      endMinuteUtc: 904,
      overrideMinPrecedence: -50,
      label: "quiet",
    });
    expect(
      parseReserveCommand("reserve", ["precedence", "set", "agent-1", "100", "--resource", "staging-db"]),
    ).toMatchObject({
      action: "precedence_set",
      resource: "staging-db",
      holder: "agent-1",
      precedence: 100,
    });
    expect(
      parseReserveCommand("reserve", ["precedence", "remove", "agent-1"]),
    ).toMatchObject({
      action: "precedence_remove",
      resource: "*",
      holder: "agent-1",
    });
  });
});

describe("dure reserve execution", () => {
  it("reserves a resource and prefers DURE_AGENT_ID over HMUX_SESSION_ID for Chat agents", async () => {
    const receipt = {
      schemaVersion: 1,
      allowed: true,
      recorded: true,
      resource: "staging-db",
      holder: "agent-chat-1",
      precedence: 0,
      window: { startsAtMs: SAT_14_00_UTC, endsAtMs: SAT_14_00_UTC + 15 * MIN },
      reservation: {
        schemaVersion: 1,
        reservationId: "res-0123456789abcdef",
        resource: "staging-db",
        holder: "agent-chat-1",
        startsAtMs: SAT_14_00_UTC,
        endsAtMs: SAT_14_00_UTC + 15 * MIN,
        precedence: 0,
        createdAtMs: SAT_14_00_UTC,
        updatedAtMs: SAT_14_00_UTC,
      },
      conflicts: [],
      blackouts: [],
      preempted: [],
    };
    const h = harness(receipt, {
      environment: {
        DURE_AGENT_ID: "agent-chat-1",
        HMUX_SESSION_ID: "sess-managed-runtime",
        HMUX_WORKSPACE_ID: "ws-1",
      },
    });
    expect(await h.run("reserve", ["staging-db", "--for", "15m"])).toBe(0);
    expect(h.req()).toEqual({
      operation: "resource_reservation.reserve",
      requiredCapabilities: [RESERVATION_CAPABILITY],
      body: {
        schemaVersion: 1,
        resource: "staging-db",
        holder: "agent-chat-1",
        caller: { agentId: "agent-chat-1" },
        durationMs: 15 * MIN,
        dryRun: false,
        preempt: true,
      },
    });
    expect(h.text()).toContain(
      "Reserved staging-db for agent-chat-1 until 14:15 UTC (15 min, precedence 0) [res-0123456789abcdef].",
    );
  });

  it("exits 3 when blocked by a holder and standing blackout and preserves seconds", async () => {
    const receipt = {
      schemaVersion: 1,
      allowed: false,
      recorded: false,
      resource: "billing-svc",
      holder: "worker-2",
      precedence: 0,
      window: { startsAtMs: SAT_14_00_UTC + 10 * MIN + 30_000, endsAtMs: SAT_14_00_UTC + 25 * MIN + 30_000 },
      conflicts: [
        {
          reservationId: "res-aaaaaaaaaaaaaaaa",
          resource: "billing-svc",
          holder: "worker-1",
          startsAtMs: SAT_14_00_UTC,
          endsAtMs: SAT_14_00_UTC + 20 * MIN + 15_000,
          precedence: 0,
          note: "smoke test",
        },
      ],
      blackouts: [
        {
          blackout: {
            blackoutId: "blk-1",
            resource: "billing-svc",
            daysOfWeek: [],
            startMinuteUtc: 14 * 60 + 20,
            endMinuteUtc: 15 * 60 + 4,
            label: "daily quiet window",
          },
          startsAtMs: SAT_14_00_UTC + 20 * MIN,
          endsAtMs: SAT_14_00_UTC + 64 * MIN,
        },
      ],
      preempted: [],
      nextAvailableAtMs: SAT_14_00_UTC + 64 * MIN + 500,
    };
    const h = harness(receipt, { now: SAT_14_00_UTC + 10 * MIN });
    expect(
      await h.run("reserve", ["billing-svc", "--for", "15m", "--holder", "worker-2", "--check"]),
    ).toBe(RESERVATION_BLOCKED_EXIT_CODE);
    expect(h.text()).toContain("Blocked: billing-svc is unavailable for 15 min (14:10:30 UTC to 14:25:30 UTC).");
    expect(h.text()).toContain(
      "Held by worker-1 until 14:20:15 UTC (precedence 0) [res-aaaaaaaaaaaaaaaa] — smoke test",
    );
    expect(h.text()).toContain("Blackout: daily 14:20-15:04 UTC (daily quiet window)");
    expect(h.text()).toContain("Next 15 min window available at 15:04:01 UTC.");
    expect(formatUtcTime(SAT_14_00_UTC + 45_000, SAT_14_00_UTC)).toBe("14:00:45 UTC");
  });

  it("formats reservations, blackouts, and precedence lists cleanly", async () => {
    const listed = {
      schemaVersion: 1,
      nowMs: SAT_14_00_UTC,
      reservations: [
        {
          reservationId: "res-1111111111111111",
          resource: "staging-db",
          holder: "release-bot",
          startsAtMs: SAT_14_00_UTC,
          endsAtMs: SAT_14_00_UTC + 15 * MIN,
          precedence: 100,
          note: "release",
        },
      ],
      reservationsComplete: true,
      blackouts: [
        {
          blackoutId: "blk-1",
          resource: "billing-svc",
          daysOfWeek: ["mon", "fri"],
          startMinuteUtc: 23 * 60,
          endMinuteUtc: 2 * 60,
          overrideMinPrecedence: 50,
          label: "overnight",
        },
      ],
      blackoutsComplete: true,
      precedenceRules: [
        { resource: "staging-db", holder: "release-bot", precedence: 100, note: "priority" },
      ],
      precedenceComplete: true,
    };
    const formatted = formatReservationList(listed, "all");
    expect(formatted).toContain("Reservations:");
    expect(formatted).toContain(
      "staging-db: release-bot (precedence 100) until 14:15 UTC (15 min left)",
    );
    expect(formatted).toContain("Blackouts:");
    expect(formatted).toContain(
      "billing-svc: mon,fri 23:00-02:00 UTC (override >= 50) [blk-1] — overnight",
    );
    expect(formatted).toContain("Precedence:");
    expect(formatted).toContain("staging-db  release-bot  100 — priority");
    expect(formatBlackoutSchedule(listed.blackouts[0])).toBe(
      "mon,fri 23:00-02:00 UTC (override >= 50)",
    );
  });

  it("explains missing capability and backend refusal reason codes clearly", async () => {
    const h = harness({});
    expect(await h.run("reserve", ["staging-db", "--for", "10m"])).toBe(2);
    expect(h.err()).toContain("Name the holder (--holder NAME)");

    const missing = harness(() => {
      throw new BackendTransportError("backend_transport_capability_missing", {
        details: { capability: RESERVATION_CAPABILITY },
      });
    });
    expect(await missing.run("reservations", [])).toBe(2);
    expect(missing.err()).toContain(
      "This backend does not support resource reservations (resource_reservation.v1).",
    );

    const ownerOnly = harness(() => {
      throw new BackendTransportError("backend_transport_remote_error", {
        details: { code: "backend_operation_unavailable", reasonCode: "owner_required" },
      });
    });
    expect(await ownerOnly.run("reserve", ["precedence", "set", "agent-1", "10"])).toBe(2);
    expect(ownerOnly.err()).toContain(
      "Only the local owner (outside an agent session) can change standing blackouts or resource precedence.",
    );

    const sshOnly = harness(() => {
      throw new BackendTransportError("backend_transport_remote_error", {
        details: { code: "backend_operation_unavailable", reasonCode: "local_host_required" },
      });
    });
    expect(await sshOnly.run("reserve", ["blackout", "add", "svc", "14:20-15:04"])).toBe(2);
    expect(sshOnly.err()).toContain("must run locally on the backend host");

    const unverified = harness(() => {
      throw new BackendTransportError("backend_transport_remote_error", {
        details: {
          code: "backend_operation_unavailable",
          reasonCode: "caller_verification_required",
        },
      });
    });
    expect(await unverified.run("reserve", ["svc", "--for", "10m", "--holder", "w1"])).toBe(2);
    expect(unverified.err()).toContain("Could not verify the local calling process");

    const holderOrAll = harness(() => {
      throw new BackendTransportError("backend_transport_remote_error", {
        details: { code: "backend_operation_unavailable", reasonCode: "holder_or_all_required" },
      });
    });
    expect(await holderOrAll.run("reserve", ["release", "staging-db"])).toBe(2);
    expect(holderOrAll.err()).toContain("pass --holder NAME, --all, or a reservation ID");
  });

  it("formats verified agentId alongside holder, emits JSON modes, and passes takesChanges", async () => {
    expect(formatHolderLabel("release-bot", "agent-123")).toBe("release-bot (agent-123)");
    expect(formatHolderLabel("agent-123", "agent-123")).toBe("agent-123");
    expect(formatHolderLabel("worker-1", undefined)).toBe("worker-1");

    const out = formatReservationReceipt(
      {
        allowed: true,
        recorded: true,
        resource: "staging-db",
        holder: "release-bot",
        precedence: 100,
        window: { startsAtMs: SAT_14_00_UTC, endsAtMs: SAT_14_00_UTC + 10 * MIN },
        reservation: { reservationId: "res-bbbbbbbbbbbbbbbb", agentId: "agent-rel" },
        preempted: [
          {
            reservationId: "res-aaaaaaaaaaaaaaaa",
            holder: "worker-1",
            agentId: "agent-w1",
            endsAtMs: SAT_14_00_UTC + 20 * MIN,
            precedence: 0,
          },
        ],
      },
      SAT_14_00_UTC,
    );
    expect(out).toContain("for release-bot (agent-rel) until 14:10 UTC");
    expect(out).toContain(
      "Preempted worker-1 (agent-w1) (until 14:20 UTC, precedence 0) [res-aaaaaaaaaaaaaaaa].",
    );

    // --json mode for allowed (0), blocked (3), and error (2), plus takesChanges flag.
    const allowedReceipt = {
      schemaVersion: 1,
      allowed: true,
      recorded: true,
      resource: "staging-db",
      holder: "worker-1",
      precedence: 0,
      window: { startsAtMs: SAT_14_00_UTC, endsAtMs: SAT_14_00_UTC + 15 * MIN },
      reservation: { reservationId: "res-cccccccccccccccc" },
    };
    const hOk = harness(allowedReceipt);
    expect(
      await hOk.run("reserve", [
        "staging-db",
        "--from",
        "2027-01-02T14:00:00Z",
        "--until",
        "2027-01-02T14:15:00Z",
        "--holder",
        "worker-1",
        "--json",
      ]),
    ).toBe(0);
    expect(JSON.parse(hOk.text())).toEqual(allowedReceipt);
    expect(hOk.resolveBackend).toHaveBeenCalledWith(
      { backend: undefined, backendSpecified: false },
      { takesChanges: true },
    );

    const hCheck = harness({ ...allowedReceipt, allowed: false, recorded: false });
    expect(
      await hCheck.run("reserve", ["staging-db", "--for", "15m", "--holder", "w", "--check", "--json"]),
    ).toBe(RESERVATION_BLOCKED_EXIT_CODE);
    expect(JSON.parse(hCheck.text()).allowed).toBe(false);
    expect(hCheck.resolveBackend).toHaveBeenCalledWith(
      { backend: undefined, backendSpecified: false },
      { takesChanges: true },
    );

    const hList = harness({
      schemaVersion: 1,
      nowMs: SAT_14_00_UTC,
      reservations: [],
      reservationsComplete: true,
      blackouts: [],
      blackoutsComplete: true,
      precedenceRules: [],
      precedenceComplete: true,
    });
    expect(await hList.run("reservations", [])).toBe(0);
    expect(hList.resolveBackend).toHaveBeenCalledWith(
      { backend: undefined, backendSpecified: false },
      { takesChanges: false },
    );

    const hErr = harness(() => {
      throw new BackendTransportError("backend_transport_remote_error", {
        details: { code: "backend_operation_unavailable", reasonCode: "owner_required" },
      });
    });
    expect(await hErr.run("reserve", ["precedence", "remove", "agent-1", "--json"])).toBe(2);
    expect(JSON.parse(hErr.text()).error.reasonCode).toBe("owner_required");

    // release, blackout remove, precedence remove execution paths.
    const hRel = harness({
      schemaVersion: 1,
      released: [
        {
          reservationId: "res-dddddddddddddddd",
          resource: "staging-db",
          holder: "release-bot",
          agentId: "agent-rel",
        },
      ],
    });
    expect(await hRel.run("reserve", ["release", "staging-db", "--all"])).toBe(0);
    expect(hRel.text()).toContain(
      "Released staging-db held by release-bot (agent-rel) [res-dddddddddddddddd].",
    );

    const hBlkRm = harness({
      schemaVersion: 1,
      removed: { blackoutId: "blk-1", resource: "staging-db" },
    });
    expect(await hBlkRm.run("reserve", ["blackout", "remove", "blk-1"])).toBe(0);
    expect(hBlkRm.text()).toContain("Removed blackout blk-1 on staging-db.");

    const hPrecRm = harness({
      schemaVersion: 1,
      removed: { resource: "*", holder: "agent-1" },
    });
    expect(await hPrecRm.run("reserve", ["precedence", "remove", "agent-1"])).toBe(0);
    expect(hPrecRm.text()).toContain("Removed precedence rule for agent-1 on *");
  });

  it("warns when renewing own reservation leaves out part of the earlier window", () => {
    const at1600 = SAT_14_00_UTC + 120 * MIN;
    const at1800 = SAT_14_00_UTC + 240 * MIN;
    const shortened = formatReservationReceipt(
      {
        allowed: true,
        recorded: true,
        resource: "staging-db",
        holder: "worker-1",
        precedence: 0,
        window: { startsAtMs: at1600, endsAtMs: at1600 + 15 * MIN },
        reservation: { reservationId: "res-2222222222222222" },
        preempted: [],
        replaced: [
          {
            reservationId: "res-1111111111111111",
            holder: "worker-1",
            startsAtMs: SAT_14_00_UTC,
            endsAtMs: at1800,
            precedence: 0,
          },
        ],
      },
      at1600,
    );
    expect(shortened).toContain(
      "Replaced your earlier window (14:00 UTC to 18:00 UTC) [res-1111111111111111]; time outside the new window is no longer reserved.",
    );

    // Extending an existing window (new window covers all of the old window) does not warn.
    const extended = formatReservationReceipt(
      {
        allowed: true,
        recorded: true,
        resource: "staging-db",
        holder: "worker-1",
        precedence: 0,
        window: { startsAtMs: SAT_14_00_UTC, endsAtMs: at1800 },
        reservation: { reservationId: "res-3333333333333333" },
        preempted: [],
        replaced: [
          {
            reservationId: "res-1111111111111111",
            holder: "worker-1",
            startsAtMs: SAT_14_00_UTC,
            endsAtMs: at1600,
            precedence: 0,
          },
        ],
      },
      SAT_14_00_UTC,
    );
    expect(extended).not.toContain("Replaced your earlier window");
  });
});
