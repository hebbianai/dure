import { describe, expect, it, vi } from "vitest";
import { askFromValues, notAskedWords } from "../cli/lib/notify-ask.mjs";
import { runNotifyCommand } from "../cli/lib/notify-command.mjs";

const agent = { DURE_AGENT_ID: "agent-1" };
const builder = { id: "agent-1", name: "Builder" };
const asked = { schemaVersion: 1, status: "delivered", alerted: true, notice: "cnv-1:9",
  kept: { organizationId: "org-1", conversation: "cnv-1", seq: 9 }, agent: builder,
  desktop: { status: "shown" }, phone: { status: "queued" } };
const NOW = Date.UTC(2026, 11, 22, 9, 0);
const HOUR = 3_600_000;
const choices = { option: ["Monday", "Tuesday"] };

/** `dure notify` against a backend that keeps every notice. */
function withBackend() {
  const requests = [];
  const output = { stdout: "", stderr: "" };
  const run = (args) => runNotifyCommand(args, {
    loadDescriptor: () => null,
    loadBackend: async () => ({ profile: { id: "local", expected: { capabilities: ["phone_hub.v1", "team.v1"] } },
      transportOptions: {} }),
    environment: agent,
    stdout: (text) => { output.stdout += text; },
    stderr: (text) => { output.stderr += text; },
    request: async () => { throw new Error("no app is asked"); },
    requestBackend: async (_profile, request) => {
      requests.push(request);
      return request.operation === "team.status"
        ? { result: { schemaVersion: 1, personal: { on: true, features: [] } } }
        : { result: asked };
    },
    pause: async () => {},
  });
  const sent = () => requests.find((request) => request.operation === "phone_hub.notify")?.body;
  return { run, output, sent };
}

describe("dure notify says what the agent goes on with, and by when (#2843)", () => {
  it("asks with what it goes on with and the time, in or by", () => {
    const later = (more) => askFromValues({ ...choices, ...more }, NOW).ask;
    expect(later({ otherwise: " I'll take Monday ", in: "30m" })).toMatchObject({
      otherwise: "I'll take Monday", byMs: NOW + HOUR / 2, response: { kind: "select" },
    });
    expect(later({ otherwise: "go on", in: "2h" }).byMs).toBe(NOW + 2 * HOUR);
    expect(later({ otherwise: "go on", in: "7d" }).byMs).toBe(NOW + 7 * 24 * HOUR);
    expect(later({ otherwise: "go on", by: "2026-12-22T12:00Z" }).byMs).toBe(NOW + 3 * HOUR);
    // A time of day is the next one the clock here says: ahead, within a
    // day, at that hour and minute, whatever this computer's zone.
    const now = new Date(NOW);
    const minute = now.getHours() * 60 + now.getMinutes();
    for (const [hours, minutes] of [[18, 0], [0, 5], [23, 59], [now.getHours(), now.getMinutes()]]) {
      const by = `${hours}:${String(minutes).padStart(2, "0")}`;
      const at = new Date(later({ otherwise: "go on", by }).byMs);
      expect([at.getHours(), at.getMinutes(), at.getSeconds()]).toEqual([hours, minutes, 0]);
      expect(at.getTime()).toBeGreaterThan(NOW);
      expect(at.getTime()).toBeLessThanOrEqual(NOW + 24 * HOUR);
      // Today when it is still ahead, tomorrow when it has gone.
      expect(at.getDate() === now.getDate()).toBe(hours * 60 + minutes > minute);
    }
    expect(askFromValues({ ...choices, field: undefined }, NOW).ask.otherwise).toBeUndefined();
    expect(later({ otherwise: "é".repeat(280), in: "5m" }).otherwise).toHaveLength(280);
  });

  it("sends the next --by time when the clock repeats an hour", async () => {
    vi.stubEnv("TZ", "America/New_York");
    const now = vi.spyOn(Date, "now").mockReturnValue(Date.parse("2026-11-01T01:45:00-04:00"));
    try {
      const asking = withBackend();
      expect(await asking.run(["--option", "Start", "--option", "Wait", "--otherwise", "Wait", "--by", "01:30", "Start?"])).toBe(0);
      expect(asking.sent().ask.byMs).toBe(Date.parse("2026-11-01T01:30:00-05:00"));
    } finally {
      now.mockRestore();
      vi.unstubAllEnvs();
    }
  });

  it("refuses what the host would, before it sends anything", () => {
    for (const [more, says] of [
      [{ otherwise: "x" }, "--otherwise goes with --by TIME or --in DURATION."],
      [{ in: "5m" }, "--by and --in go with --otherwise."],
      [{ by: "18:00" }, "--by and --in go with --otherwise."],
      [{ otherwise: "x", in: "5m", by: "18:00" }, "Give --by or --in, not both."],
      [{ otherwise: "x", in: "8d" }, "The time --by or --in gives is ahead, within the next 7 days."],
      [{ otherwise: "x", by: "2026-12-20T10:00Z" }, "The time --by or --in gives is ahead, within the next 7 days."],
      [{ otherwise: "x", in: "5 minutes" }, "--in takes a duration such as 30m, 2h or 1d."],
      [{ otherwise: "x", by: "2026-12-23T18:00" },
        "--by takes a time of day such as 18:00, or a date and time with its zone such as 2026-12-24T18:00+09:00."],
      [{ otherwise: "x", in: "5m", permission: true }, "A question that asks leave says nothing of what happens without it."],
      [{ otherwise: "  ", in: "5m" }, "--otherwise says what you go on with: give it words."],
      [{ otherwise: "Monday\nor Tuesday", in: "5m" }, "--otherwise is one line, without tabs."],
      [{ otherwise: "Monday\tfirst", in: "5m" }, "--otherwise is one line, without tabs."],
      [{ otherwise: "x".repeat(281), in: "5m" }, "--otherwise is at most 280 characters."],
    ]) {
      expect(askFromValues({ ...choices, ...more }, NOW)).toEqual({ usage: says });
    }
    expect(askFromValues({ otherwise: "x", in: "5m" }, NOW)).toEqual({ usage: "--otherwise goes with --option or --field." });
  });

  it("says what to change when the host did not take it", () => {
    const why = (reason) => notAskedWords({ refused: "invalid_ask", why: reason });
    expect(why("otherwise_by")).toBe("--otherwise goes with --by or --in, a time within the next 7 days.");
    expect(why("no_default_yet"))
      .toBe("This host's Dure backend passes no question yet: update Dure on this host, or ask without --otherwise.");
  });

  it("sends them with the question, and --withdraw takes none", async () => {
    const asking = withBackend();
    const args = ["--option", "Monday", "--option", "Tuesday", "--otherwise", "I'll take Monday", "--in", "1h", "Which day?"];
    const before = Date.now();
    expect(await asking.run(args)).toBe(0);
    const { ask } = asking.sent();
    expect(ask.otherwise).toBe("I'll take Monday");
    expect(ask.byMs).toBeGreaterThanOrEqual(before + HOUR);
    expect(ask.byMs).toBeLessThanOrEqual(Date.now() + HOUR);

    const withdrawing = withBackend();
    expect(await withdrawing.run(["--withdraw", "9", "--otherwise", "x"])).toBe(2);
    expect(withdrawing.output.stderr).toBe("--withdraw SEQ takes nothing else: it sends no message.\n");
  });
});
