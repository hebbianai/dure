import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { formatBackendRemovalPlan, planBackendRemoval } from "../cli/lib/backend-remove.mjs";
import { removalToken, removeBackend } from "../cli/lib/backend-remove-run.mjs";
import { runtimeOf, sessionRow } from "./fixtures/send-backend.mjs";
import { CAPABILITIES, computerOf, success } from "./lib/backend-remove-server.mjs";
import { hostGeneration } from "./lib/dure-session-test-fixture.mjs";

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});
const resolve = "agent_runtime.native_session.resolve.v1";
const inspect = "agent_runtime.projection.inspect";
const stop = "agent_runtime.stop";
const current = [...CAPABILITIES, resolve, inspect, stop, "agent_spawn.list", "schedule.show", "schedule.put"];
const schedule = (scheduleId, enabled = true) => ({
  schemaVersion: 1, scheduleId, revision: 3, name: scheduleId, enabled, expression: "0 3 * * *", timezone: "Asia/Seoul",
  runTemplate: { projectId: "shop", providerId: "claude", prompt: "test", permissionMode: "default" }, createdAtMs: 1, updatedAtMs: 1,
});
const row = (id) => sessionRow(id, "shop", id === "chat" ? "agent-chat" : undefined);
const lookup = ({ sessionId, workspaceId }) => ({ schemaVersion: 1, complete: true, sessionId, workspaceId,
  agents: [{ agentId: "agent-" + sessionId, workspaceId, bindingGeneration: 1 }] });
const runtime = ({ agentId }) => {
  if (agentId === "agent-chat") return runtimeOf(agentId, { interactionProfile: "structured_protocol" });
  const sessionId = agentId.slice(6);
  const value = runtimeOf(agentId, { interactionProfile: "native_cli", workspaceId: "shop", sessionId });
  Object.assign(value.receipt.authority.authority, hostGeneration({ sessionId, workspaceId: "shop" }));
  return value;
};

function server({ ids = ["one", "chat"], answers = {}, capabilities = current, registry, schedules = [] } = {}) {
  const root = mkdtempSync(join(tmpdir(), "dure-prepare-removal-"));
  roots.push(root);
  const running = new Set(ids);
  const stopped = [];
  const steps = [];
  const { given, asked } = computerOf(root, {
    capabilities, answers: {
      "sessions.list": () => ({ schemaVersion: 1, complete: true, sessions: [...running].map(row) }),
      "schedule.list": () => ({ schemaVersion: 1, complete: true, schedules }),
      "schedule.show": ({ scheduleId }) => ({ schemaVersion: 1, schedule: schedules.find((s) => s.scheduleId === scheduleId) }),
      "schedule.put": ({ enabled, expectedRevision, scheduleId, runTemplate }) => {
        const entry = schedules.find((s) => s.scheduleId === scheduleId);
        expect({ enabled, expectedRevision, runTemplate }).toEqual({ enabled: false, expectedRevision: 3, runTemplate: entry.runTemplate });
        entry.enabled = false;
        entry.revision++;
        return { schemaVersion: 1, schedule: entry };
      },
      [resolve]: lookup, [inspect]: runtime,
      "agent_spawn.list": ({ selector }) => ({ schemaVersion: 1, runs: [{ agentId: selector, agentNameSupplied: true, name: "Review" }] }),
      [stop]: ({ agentId }) => {
        stopped.push(agentId);
        running.delete(agentId.slice(6));
        return { schemaVersion: 1, stopped: true };
      },
      ...answers,
    },
    run: () => success(JSON.stringify({ kind: "dure.backend.remove_here" }) + "\n"),
  });
  const plan = (stopAgents) => planBackendRemoval({ profileId: "build", stopAgents },
    { ...given, loadRegistry: () => registry, onStep: (step) => steps.push(step) });
  return { plan, asked, stopped, steps, running, given };
}

describe("dure backend remove --stop-agents", () => {
  it("pauses only active schedules, then keeps terminal and Chat agents and issues a usable fresh plan", async () => {
    const f = server({ schedules: [schedule("daily"), schedule("later", false), schedule("nightly")] });
    expect(await f.plan()).toMatchObject({ canStopAgents: true, refusal: { code: "backend_remove_agents_running" } });
    expect(f.asked).not.toContain("schedule.put");
    const plan = await f.plan(true);
    expect(f.steps).toEqual(["schedules", "agents"]);
    expect(f.asked.filter((op) => ["schedule.put", stop].includes(op))).toEqual(["schedule.put", "schedule.put", stop, stop]);
    expect(f.stopped).toEqual(["agent-one", "agent-chat"]);
    expect(plan).toMatchObject({ refusal: null, pausedSchedules: ["daily", "nightly"], stops: { schedules: [], agents: [] } });
    expect(plan.stoppedAgents.map((a) => a.sessionId)).toEqual(["one", "chat"]);
    expect(formatBackendRemovalPlan(plan)).toContain("Review");
    expect(formatBackendRemovalPlan(plan)).not.toContain("nothing was changed");
    expect(f.asked.some((s) => s.startsWith("# dure-backend-remove run"))).toBe(false);
    const token = removalToken(plan);
    expect(token).toBeTruthy();
    expect((await removeBackend({ profileId: "build", token }, f.given)).kind).toBe("dure.backend.remove.done");
  });

  it("retries only an older backend's rejected removal marker with the same revision", async () => {
    const daily = schedule("daily");
    const puts = [];
    const f = server({ schedules: [daily], answers: {
      "schedule.put": (body) => {
        puts.push(body);
        if (body.pausedByRemoval) return { refused: "schedule_request_invalid" };
        daily.enabled = false;
        daily.revision++;
        return { schemaVersion: 1, schedule: daily };
      },
    } });
    expect(await f.plan(true)).toMatchObject({ refusal: null, pausedSchedules: ["daily"] });
    expect(puts).toHaveLength(2);
    expect(puts[0]).toMatchObject({ pausedByRemoval: true, enabled: false, expectedRevision: 3 });
    expect(puts[1]).toMatchObject({ enabled: false, expectedRevision: 3 });
    expect(puts[1]).not.toHaveProperty("pausedByRemoval");
  });

  it("stops before touching an agent when the backend refuses a pause", async () => {
    const f = server({ schedules: [schedule("daily")], answers: { "schedule.put": { refused: "schedule_revision_conflict" } } });
    const plan = await f.plan(true);
    expect(plan.stopError).toContain("schedule_revision_conflict");
    expect(f.asked.filter((op) => op === "schedule.put")).toHaveLength(1);
    expect(f.steps).toEqual(["schedules"]);
    expect(f.stopped).toEqual([]);
    expect(removalToken(plan)).toBeNull();
  });

  it.each([{ refused: "agent_busy" }, { schemaVersion: 1, stopped: true, extra: true }])(
    "reads again after a refusal or unclear receipt %j and continues with the rest", async (failure) => {
      const f = server({ answers: { [stop]: ({ agentId }) => {
        if (agentId === "agent-one") return failure;
        f.running.delete("chat");
        return { schemaVersion: 1, stopped: true };
      } } });
      const plan = await f.plan(true);
      expect(f.asked.filter((op) => op === "sessions.list").length).toBeGreaterThan(1);
      expect(plan.stoppedAgents.map((a) => a.sessionId)).toEqual(["chat"]);
      expect(plan.stops.agents.map((a) => a.sessionId)).toEqual(["one"]);
      expect(plan.refusal.code).toBe("backend_remove_agents_running");
      expect(removalToken(plan)).toBeNull();
    });

  it("never extends the shown list, even to another session of the same provider", async () => {
    const f = server({ ids: ["one", "two"] });
    const plan = await f.plan(["one"]);
    expect(f.stopped).toEqual(["agent-one"]);
    expect(plan.stops.agents.map((a) => a.sessionId)).toEqual(["two"]);
    expect((await f.plan(["two"])).refusal).toBeNull();
  });

  it("leaves SSH-only, unbound, ambiguous, unreadable and replaced sessions in the list", async () => {
    const left = ["ssh", "none", "two", "unknown", "moved", "stale", "incomplete"];
    const f = server({ ids: [...left, "one"], registry: { agents: [{ sessionId: "ssh", runtimeBinding: { source: "ssh", hostId: "build" } }] },
      answers: {
        "sessions.list": () => ({ schemaVersion: 1, complete: true, sessions: [...f.running].map((id) =>
          id === "unknown" ? { ...row(id), health: "stale_transport" } : row(id)) }),
        [resolve]: (body) => {
          const answer = lookup(body);
          if (body.sessionId === "none") answer.agents = [];
          if (body.sessionId === "two") answer.agents.push({ ...answer.agents[0], agentId: "other" });
          if (body.sessionId === "incomplete") answer.complete = false;
          return answer;
        },
        [inspect]: (body) => {
          if (body.agentId === "agent-moved") return runtime({ agentId: "agent-new" });
          const value = runtime(body);
          if (body.agentId === "agent-stale") value.receipt.authority.authority.terminalEpoch = "later";
          return value;
        },
      } });
    const plan = await f.plan(true);
    expect(f.stopped).toEqual(["agent-one"]);
    expect(plan.stops.agents.map((a) => a.sessionId)).toEqual(left);
    expect(plan.stops.agents.every((a) => a.cannotStop)).toBe(true);
    expect(plan.stops.agents.filter((a) => a.overSsh).map((a) => a.sessionId)).toEqual(["ssh"]);
    expect(plan.refusal.code).toBe("backend_remove_agents_running");
  });

  it("does not stop an agent if another schedule becomes active during the pauses", async () => {
    const daily = schedule("daily");
    const f = server({ schedules: [daily], answers: {
      "schedule.list": () => ({ schemaVersion: 1, complete: true,
        schedules: daily.enabled ? [daily] : [daily, schedule("new")] }),
    } });
    const plan = await f.plan(true);
    expect(f.stopped).toEqual([]);
    expect(plan.pausedSchedules).toEqual(["daily"]);
    expect(plan.stops.schedules).toEqual(["new"]);
    expect(plan.stopError).toBeTruthy();
    expect(removalToken(plan)).toBeNull();
  });

  it("cannot select a session ID shared by two workspaces", async () => {
    const f = server({ answers: {
      "sessions.list": { schemaVersion: 1, complete: true, sessions: [row("one"), sessionRow("one", "other")] },
    } });
    const plan = await f.plan(["one"]);
    expect(f.stopped).toEqual([]);
    expect(plan.stops.agents).toHaveLength(2);
    expect(plan.refusal.code).toBe("backend_remove_agents_running");
  });

  it("only reports confirmed stops that the new list no longer names", async () => {
    const f = server({ answers: { [stop]: { schemaVersion: 1, stopped: true } } });
    const plan = await f.plan(true);
    expect(plan.stoppedAgents).toEqual([]);
    expect(plan.stops.agents).toHaveLength(2);
    expect(removalToken(plan)).toBeNull();
  });

  it("keeps other refusals ahead of preparing the plan", async () => {
    const f = server({ schedules: [schedule("daily")], answers: {
      "phone_hub.team_list": { schemaVersion: 1, organizations: [{ name: "Studio" }] },
    } });
    expect((await f.plan(true)).refusal.code).toBe("backend_remove_team_hosted");
    expect(f.steps).toEqual([]);
    expect(f.asked).not.toContain("schedule.put");
    expect(f.stopped).toEqual([]);
  });

  it("returns a plan when there is nothing to stop", async () => {
    const f = server({ ids: [] });
    expect(await f.plan(true)).toMatchObject({ refusal: null, pausedSchedules: [], stoppedAgents: [] });
    expect(f.asked).not.toContain(stop);
  });

  it.each([resolve, inspect, stop, "schedule.show", "schedule.put"])("offers no stop without %s", async (missing) => {
    const f = server({ capabilities: current.filter((name) => name !== missing), schedules: [schedule("daily")] });
    const plan = await f.plan(true);
    expect(plan.canStopAgents).toBe(false);
    expect(plan.refusal.message).toContain("dure stop <AGENT> --keep --backend build");
    expect(f.asked).not.toContain("schedule.put");
    expect(f.stopped).toEqual([]);
  });
});
