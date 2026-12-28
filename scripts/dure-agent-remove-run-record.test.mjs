import { describe, expect, it, vi } from "vitest";
import { agentEndRequest, appServerMissingReceipt, collectAgentRemoval, collectRunRecordRemoval, formatAgentRemovalReport,
  parseAgentRemoveCommand, removesRunRecord } from "../cli/lib/agent-remove-command.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";

const backend = { profile: { id: "local", transport: { kind: "local" } } };
const run = { agentId: "agent-scheduled-1", operationId: "spawn-scheduled-1", name: "nightly-review",
  providerId: "codex", workspaceId: "workspace-1", projectId: "dure", launchState: "succeeded",
  createdAtMs: 1, updatedAtMs: 1 };
const appReceipt = { ok: false, error: { code: "pane_not_found", message: "Hmux agent x was not found" } };

function stopResult(state, journalRevision, { agentId = run.agentId, disposition = "preserve" } = {}) {
  return { schemaVersion: 1, receipt: {
    plan: { schemaVersion: 1, operationId: "dispatch-stop-1", agentId, planToken: `sha256:${"a".repeat(64)}`,
      spawn: { operationId: run.operationId },
      ...(disposition === "preserve" ? { workspaceDisposition: "preserve" } : { ownedCheckout: {} }) },
    state, journalRevision, createdAtMs: 1, updatedAtMs: 1 } };
}

function staleStopConflict() {
  return new BackendTransportError("backend_transport_remote_error",
    { details: { code: "agent_dispatch_stop_conflict", disposition: "stale_generation" } });
}

function stopWith(results, runs = [run]) {
  const requestBackend = vi.fn(async (_profile, request) => {
    if (request.operation === "agent_spawn.list") return { result: { schemaVersion: 1, runs, nextCursor: null } };
    const result = results[request.operation];
    if (!result) throw new Error(`Unexpected operation: ${request.operation}`);
    return { result: typeof result === "function" ? result(request.body) : result };
  });
  const operations = () => requestBackend.mock.calls.map(([, request]) => request.operation);
  const bodies = () => requestBackend.mock.calls.map(([, request]) => request.body);
  return { requestBackend, operations, bodies,
    stop: (selector = run.agentId) => collectRunRecordRemoval({ selector, appReceipt,
      resolveBackend: async () => backend, requestBackend, environment: {} }) };
}

describe("removing a Run the app has not opened", () => {
  it("lets the app forget a presentation only after the guarded backend removal", async () => {
    const f = stopWith({
      "dispatch.stop.status": { schemaVersion: 1, receipt: null },
      "dispatch.stop.preview": stopResult({ status: "planned" }, 1),
      "dispatch.stop.apply": stopResult({ status: "workspace_preserved", runtime: {} }, 3),
    });
    const seen = [];
    const report = await collectAgentRemoval({ agentId: run.agentId, backendId: "local", resolveBackend: async () => backend,
      appServer: { port: 1, token: "t" }, requestBackend: f.requestBackend, environment: {},
      requestApp: async (_, init) => {
        seen.push([f.operations().at(-1), JSON.parse(init.body)]);
        return new Response(JSON.stringify(appReceipt), { status: 409 });
      }, cleanup: { operationId: run.operationId, revision: "b".repeat(64) } });
    expect(seen).toEqual([["dispatch.stop.apply", { agentId: run.agentId, backendProfileId: "local", confirm: true }]]);
    expect(report.ok).toBe(true);
    expect(f.operations()).toHaveLength(4);
  });

  it("refreshes a saved plan once but never bypasses stale schedule cleanup", async () => {
    const f = stopWith({
      "dispatch.stop.status": stopResult({ status: "planned" }, 1),
      "dispatch.stop.preview": stopResult({ status: "planned" }, 1),
      "dispatch.stop.apply": () => { throw staleStopConflict(); },
    });
    const requestApp = vi.fn();
    const report = await collectAgentRemoval({ agentId: run.agentId, backendId: "local", resolveBackend: async () => backend,
      appServer: { port: 1, token: "t" }, requestApp, requestBackend: f.requestBackend, environment: {},
      cleanup: { operationId: run.operationId, revision: "a".repeat(64) } });
    expect(report.ok).toBe(false);
    expect(report.error.message).toMatch(/changed|in use/i);
    expect(report.error.message).toContain("schedule prune");
    expect(f.operations()).toEqual(["agent_spawn.list", "dispatch.stop.status", "dispatch.stop.apply",
      "dispatch.stop.preview", "dispatch.stop.apply"]);
    expect(f.bodies()[2].cleanup).toBe(f.bodies()[4].cleanup);
    expect(f.bodies().at(-1)).toMatchObject({ expectedJournalRevision: 1, planToken: `sha256:${"a".repeat(64)}`, cleanup: "a".repeat(64) });
    expect(f.requestBackend.mock.calls.at(-1)[1].requiredCapabilities).toContain("schedule.cleanup_v1");
    expect(requestApp).not.toHaveBeenCalled();
  });

  it("retries a guarded removal with the same cleanup revision and a fresh plan token", async () => {
    const plan = stopResult({ status: "planned" }, 1);
    plan.receipt.plan.planToken = `sha256:${"b".repeat(64)}`;
    const f = stopWith({
      "dispatch.stop.status": stopResult({ status: "planned" }, 1),
      "dispatch.stop.preview": plan,
      "dispatch.stop.apply": body => {
        if (body.planToken !== plan.receipt.plan.planToken) throw staleStopConflict();
        return stopResult({ status: "workspace_preserved", runtime: {} }, 3);
      },
    });
    const cleanup = { operationId: run.operationId, revision: "c".repeat(64) };
    const report = await collectAgentRemoval({ agentId: run.agentId, backendId: "local", resolveBackend: async () => backend,
      requestBackend: f.requestBackend, environment: {}, cleanup });
    expect(report.ok).toBe(true);
    expect(f.bodies()[2].cleanup).toBe(cleanup.revision);
    expect(f.bodies()[4]).toMatchObject({ cleanup: cleanup.revision, planToken: plan.receipt.plan.planToken });
  });

  it("reports a guarded stop as successful with a note when the app is unreachable", async () => {
    const f = stopWith({
      "dispatch.stop.status": { schemaVersion: 1, receipt: null },
      "dispatch.stop.preview": stopResult({ status: "planned" }, 1),
      "dispatch.stop.apply": stopResult({ status: "workspace_preserved", runtime: {} }, 3),
    });
    const report = await collectAgentRemoval({ agentId: run.agentId, backendId: "local", resolveBackend: async () => backend,
      appServer: { port: 1, token: "t" }, requestBackend: f.requestBackend, environment: {},
      requestApp: async () => { throw new Error("ECONNREFUSED"); },
      cleanup: { operationId: run.operationId, revision: "b".repeat(64) } });
    expect(report).toMatchObject({ ok: true, dispatchStop: { status: "workspace_preserved" }, note: expect.stringMatching(/app/i) });
    expect(formatAgentRemovalReport(report, run.name)).toMatch(/removed.*app/i);
    expect(f.operations()).toHaveLength(4);
  });

  it("continues only after the app reports no Agent for an exact Agent selector", () => {
    const request = agentEndRequest(parseAgentRemoveCommand(["agent-scheduled-1", "--yes"]));
    expect(request).toEqual({ selector: "agent-scheduled-1" });
    expect(removesRunRecord(appReceipt, request)).toBe(true);
    expect(removesRunRecord(appReceipt, agentEndRequest(parseAgentRemoveCommand(["--name", "nightly-review"]))))
      .toBe(true);
    expect(removesRunRecord({ ok: false, error: { code: "pane_ambiguous" } }, request)).toBe(false);
    expect(removesRunRecord({ ok: false, error: { code: "hmux_managed_stop_failed" } }, request)).toBe(false);
    expect(removesRunRecord(appReceipt, { ...request, targetPanelId: "pane-1" })).toBe(false);
    expect(removesRunRecord(appReceipt, { selector: "project/worker" })).toBe(true);
    expect(removesRunRecord(null, request)).toBe(false);
  });

  it("continues on a host without the app only for a selector a Run record can match", () => {
    const request = { selector: "agent-scheduled-1" };
    expect(removesRunRecord(appServerMissingReceipt(), request)).toBe(true);
    expect(removesRunRecord(appServerMissingReceipt(), { selector: "nightly-review" })).toBe(true);
    expect(removesRunRecord(appServerMissingReceipt(), { selector: "project/worker" })).toBe(true);
    expect(removesRunRecord(appServerMissingReceipt(), { ...request, targetPanelId: "pane-1" })).toBe(false);
  });

  it("reports an app it cannot reach as a failed stop instead of exiting, and reaches no backend", async () => {
    const resolveBackend = vi.fn(async () => backend);
    const report = await collectAgentRemoval({ selector: "project/worker", appServer: { port: 1, token: "t" },
      resolveBackend, requestApp: async () => { throw new Error("connect ECONNREFUSED"); }, environment: {} });
    expect(report).toEqual({ apiVersion: "dure.agent-stop/v1", ok: false, error: { code: "app_server_request_failed",
      message: "App server request failed: connect ECONNREFUSED" } });
    expect(resolveBackend).not.toHaveBeenCalled();
  });

  it("stops an Agent the app presents through the app and an unpresented one through its Run record", async () => {
    const appBodies = [];
    const requestApp = async (url, init) => {
      appBodies.push({ url, body: JSON.parse(init.body), authorization: init.headers.Authorization });
      const presented = JSON.parse(init.body).name === "agent-presented";
      return new Response(JSON.stringify(presented
        ? { ok: true, agent: { id: "agent-presented" }, dispatchStop: { status: "workspace_preserved" } }
        : appReceipt), { status: presented ? 200 : 409 });
    };
    const f = stopWith({ "dispatch.stop.status": stopResult({ status: "workspace_preserved", runtime: {} }, 3) });
    const stop = (selector) => collectAgentRemoval({ selector, appServer: { port: 4321, token: "app-token" },
      resolveBackend: async () => backend, requestApp, requestBackend: f.requestBackend, environment: {} });
    expect(await stop("agent-presented")).toMatchObject({ ok: true, agent: { id: "agent-presented" } });
    expect(f.operations()).toEqual([]);
    expect(await stop(run.agentId)).toMatchObject({ ok: true, agent: { id: run.agentId },
      dispatchStop: { status: "workspace_preserved" } });
    expect(f.operations()).toEqual(["agent_spawn.list", "dispatch.stop.status"]);
    expect(appBodies).toEqual([
      { url: "http://127.0.0.1:4321/hmux/stop", body: { name: "agent-presented", confirm: true },
        authorization: "Bearer app-token" },
      { url: "http://127.0.0.1:4321/hmux/stop", body: { name: run.agentId, confirm: true },
        authorization: "Bearer app-token" },
    ]);
  });

  // dure ls and dure run show an Agent by the beginning of its ID (#2924).
  it("asks the app for the whole Agent ID a beginning selects, and refuses one that fits several", async () => {
    const part = (head) => head.padEnd(32, "0");
    const recorded = (head) => ({ ...run, agentId: `agent-${part(head)}`, operationId: `spawn-${part(head)}`,
      name: `worker-${head}` });
    const names = [];
    const requestApp = async (url, init) => {
      names.push(JSON.parse(init.body).name);
      return new Response(JSON.stringify({ ok: true, agent: { id: JSON.parse(init.body).name },
        dispatchStop: { status: "workspace_preserved" } }), { status: 200 });
    };
    const namesake = { ...recorded("aaaaaaaa"), name: "970661a0" };
    const runs = [recorded("12345678"), recorded("970661a0"), recorded("970661ff"), namesake];
    // The backend lists Runs by name or ID, or in operation order after a cursor.
    const requestBackend = vi.fn(async (_profile, { operation, body }) => {
      expect(operation).toBe("agent_spawn.list");
      return { result: { schemaVersion: 1, nextCursor: null, runs: runs.filter((entry) => (body.selector
        ? [entry.name, entry.agentId, entry.operationId].includes(body.selector) : entry.operationId > body.after)) } };
    });
    const remove = (selector, registry = { state: "available", agents: [] }, backendId) => collectAgentRemoval({
      selector, appServer: { port: 4321, token: "app-token" }, registry, resolveBackend: async () => backend, requestApp,
      requestBackend, backendId, environment: {} });
    expect(await remove("123456")).toMatchObject({ ok: true, agent: { id: `agent-${part("12345678")}` } });
    const refused = await remove("970661");
    expect(refused).toMatchObject({ ok: false, error: { code: "run_selector_ambiguous" } });
    expect(formatAgentRemovalReport(refused, "970661").split("\n")).toEqual([
      "run_selector_ambiguous: 2 Runs match 970661. Retry with one of them:",
      // Text retries by the beginning that selects only it, which remove takes, as above.
      "  worker-970661a0\tdure\tsucceeded", "    dure remove 970661a0 --yes",
      "  worker-970661ff\tdure\tsucceeded", "    dure remove 970661ff --yes",
    ]);
    // A name that is also the beginning of other Agents' IDs selects none of
    // them: a removal is permanent, and text shows Agents by beginnings. The
    // refusal names each by its 8 characters, which select only it.
    const named = (name) => ({ state: "available", agents: [{ id: `agent-${part("4cce086b")}`, name }] });
    const both = await remove("970661", named("970661"));
    expect(both).toMatchObject({ ok: false, error: { code: "run_selector_ambiguous" } });
    expect(formatAgentRemovalReport(both, "970661").split("\n")).toEqual([
      "run_selector_ambiguous: 3 Agents match 970661: by name and by the beginning of an ID. Retry with one of them:",
      "  970661\t-\t-", "    dure remove 4cce086b --yes",
      "  worker-970661a0\tdure\tsucceeded", "    dure remove 970661a0 --yes",
      "  worker-970661ff\tdure\tsucceeded", "    dure remove 970661ff --yes",
    ]);
    // So is a Run's name, as the records have it; the retry by beginning is
    // never the word that was refused.
    const runName = await remove("970661a0");
    expect(runName).toMatchObject({ ok: false, error: { code: "run_selector_ambiguous",
      candidates: [{ agentId: namesake.agentId }, { agentId: `agent-${part("970661a0")}` }] } });
    expect(formatAgentRemovalReport(runName, "970661a0").split("\n").slice(1)).toEqual([
      "  970661a0\tdure\tsucceeded", "    dure remove aaaaaaaa --yes",
      "  worker-970661a0\tdure\tsucceeded", "    dure remove 970661a00 --yes",
    ]);
    // A retry asks the backend that was asked, as dure storage's hint names it.
    expect((await remove("970661a0", undefined, "local")).error.candidates.map(({ retry }) => retry)).toEqual([
      ["remove", namesake.agentId, "--backend", "local", "--yes"],
      ["remove", `agent-${part("970661a0")}`, "--backend", "local", "--yes"]]);
    // A name that looks like a beginning but begins no other ID goes to the app as it is.
    expect(await remove("fedcba", named("fedcba"))).toMatchObject({ ok: true });
    // An Agent of the app's list on another backend: the app removes it there.
    const remote = { id: `agent-${part("abcdef12")}`, name: "remote", sessionId: `session-${part("abcdef12")}`,
      runtimeBinding: { source: "ssh", hostId: "host-1", backendProfileId: "devbox" } };
    expect(await remove("abcdef", { state: "available", agents: [remote] })).toMatchObject({ ok: true });
    expect(names).toEqual([`agent-${part("12345678")}`, "fedcba", remote.id]);
  });

  it("asks the app with the beginning as typed when the backend can't be reached, and reports what it says", async () => {
    const requestApp = async () => new Response(JSON.stringify(appReceipt), { status: 409 });
    for (const resolveBackend of [async () => { throw new Error("no profile"); }, async () => ({ error: { code: "x" } })]) {
      const report = await collectAgentRemoval({ selector: "970661", appServer: { port: 4321, token: "t" },
        registry: { state: "available", agents: [] }, resolveBackend, requestApp, environment: {},
        requestBackend: async () => { throw new Error("unreachable"); } });
      expect(report).toMatchObject({ apiVersion: "dure.agent-stop/v1", ok: false });
    }
  });

  it("resumes an authorized stop at its recorded revision without planning another", async () => {
    const f = stopWith({
      "dispatch.stop.status": stopResult({ status: "authorized", runtimeCloseOperationId: "close-1" }, 2),
      "dispatch.stop.apply": stopResult({ status: "workspace_preserved", runtime: {} }, 3),
    });
    const report = await f.stop();
    expect(report).toMatchObject({ ok: true, agent: { id: run.agentId, name: run.name },
      dispatchStop: { status: "workspace_preserved" } });
    expect(f.operations()).toEqual(["agent_spawn.list", "dispatch.stop.status", "dispatch.stop.apply"]);
    expect(f.requestBackend.mock.calls.at(-1)[1].body).toEqual({ schemaVersion: 1, operationId: "dispatch-stop-1",
      planToken: `sha256:${"a".repeat(64)}`, expectedJournalRevision: 1 });
  });

  it("reports an already stopped Run without another mutation", async () => {
    const f = stopWith({ "dispatch.stop.status": stopResult({ status: "workspace_preserved", runtime: {} }, 3) });
    expect(await f.stop()).toMatchObject({ ok: true, dispatchStop: { status: "workspace_preserved" } });
    expect(f.operations()).toEqual(["agent_spawn.list", "dispatch.stop.status"]);
  });

  it("refuses a shared Run name with each exact stop command and stops nothing", async () => {
    const second = { ...run, agentId: "agent-scheduled-2", operationId: "spawn-scheduled-2" };
    const f = stopWith({}, [run, second]);
    const report = await f.stop("nightly-review");
    expect(report).toMatchObject({ ok: false, error: { code: "run_selector_ambiguous", candidates: [
      { agentId: run.agentId, retry: ["remove", run.agentId, "--backend", "local", "--yes"] },
      { agentId: second.agentId, retry: ["remove", second.agentId, "--backend", "local", "--yes"] },
    ] } });
    expect(f.operations()).toEqual(["agent_spawn.list"]);
    expect(formatAgentRemovalReport({ ...report, apiVersion: "dure.agent-stop/v1" }, "nightly-review"))
      .toContain("dure remove agent-scheduled-2 --backend local --yes");
  });

  it("stops the launched Run when a same-named launch stopped before its Agent had a runtime", async () => {
    const stopped = { ...run, agentId: "agent-scheduled-0", operationId: "spawn-scheduled-0",
      launchState: "retry_required" };
    const f = stopWith({
      "agent_runtime.projection.inspect": (body) => ({ schemaVersion: 1, state: "unmanaged", agentId: body.agentId }),
      "dispatch.stop.status": stopResult({ status: "workspace_preserved", runtime: {} }, 3),
    }, [stopped, run]);
    const report = await f.stop("nightly-review");
    expect(report).toMatchObject({ ok: true, agent: { id: run.agentId }, dispatchStop: { status: "workspace_preserved" } });
    expect(f.operations()).toEqual(["agent_spawn.list", "agent_runtime.projection.inspect", "dispatch.stop.status"]);
    expect(f.bodies()[1]).toEqual({ schemaVersion: 1, agentId: stopped.agentId });
  });

  it("returns the app's answer, naming the backend that has no Run record either", async () => {
    const f = stopWith({}, []);
    const report = await f.stop("ghost");
    expect(report).toMatchObject({ ok: false, error: { code: "pane_not_found" } });
    expect(report.error.message).toBe(`${appReceipt.error.message} No Run record on backend local matches ghost ` +
      "either; for a Run on another backend, select it with --backend ID.");
  });

  it("selects the Run record's backend with --backend, as a client stops a remote headless Run", () => {
    expect(parseAgentRemoveCommand(["agent-scheduled-1", "--backend", "remote", "--yes"]))
      .toEqual({ rest: ["remove", "agent-scheduled-1"], backend: "remote", yes: true });
    expect(parseAgentRemoveCommand(["--name", "agent-scheduled-1", "--backend", "remote", "--yes"]))
      .toMatchObject({ name: "agent-scheduled-1", backend: "remote" });
    for (const args of [["agent-scheduled-1", "--backend"], ["agent-scheduled-1", "--backend", "--yes"],
      ["agent-scheduled-1", "--backend", "a", "--backend", "b"]]) {
      expect(() => parseAgentRemoveCommand(args)).toThrow("Usage:");
    }
  });

  it("fails with the receipt when the backend retains the runtime", async () => {
    const f = stopWith({
      "dispatch.stop.status": { schemaVersion: 1, receipt: null },
      "dispatch.stop.preview": stopResult({ status: "planned" }, 1),
      "dispatch.stop.apply": stopResult({ status: "source_retained", runtime: {} }, 3),
    });
    expect(await f.stop()).toMatchObject({ ok: false, error: { code: "agent_dispatch_stop_source_retained" },
      dispatchStop: { status: "source_retained" }, agent: { id: run.agentId } });
  });

  it("leaves a stop that removes the workspace to its original cleanup flow", async () => {
    const f = stopWith({ "dispatch.stop.status": stopResult({ status: "authorized",
      runtimeCloseOperationId: "close-1" }, 2, { disposition: "remove_owned" }) });
    expect(await f.stop()).toMatchObject({ ok: false, error: { code: "agent_dispatch_stop_failed" } });
    expect(f.operations()).toEqual(["agent_spawn.list", "dispatch.stop.status"]);
  });

  it("re-plans a saved stop the backend refuses because the Agent's runtime moved on", async () => {
    const stale = stopResult({ status: "planned" }, 1);
    const fresh = stopResult({ status: "planned" }, 1);
    fresh.receipt.plan = { ...fresh.receipt.plan, operationId: "dispatch-stop-2", planToken: `sha256:${"b".repeat(64)}` };
    const preserved = structuredClone(fresh);
    preserved.receipt.state = { status: "workspace_preserved", runtime: {} };
    preserved.receipt.journalRevision = 3;
    const f = stopWith({
      "dispatch.stop.status": stale,
      "dispatch.stop.preview": fresh,
      "dispatch.stop.apply": (body) => {
        if (body.operationId === "dispatch-stop-1") throw staleStopConflict();
        return preserved;
      },
    });
    expect(await f.stop()).toMatchObject({ ok: true, agent: { id: run.agentId },
      dispatchStop: { operationId: "dispatch-stop-2", status: "workspace_preserved" } });
    expect(f.operations()).toEqual(["agent_spawn.list", "dispatch.stop.status", "dispatch.stop.apply",
      "dispatch.stop.preview", "dispatch.stop.apply"]);
    expect(f.bodies().at(-1)).toEqual({ schemaVersion: 1, operationId: "dispatch-stop-2",
      planToken: `sha256:${"b".repeat(64)}`, expectedJournalRevision: 1 });
  });

  it("reports a stale refusal of its own fresh plan without planning again", async () => {
    const f = stopWith({
      "dispatch.stop.status": { schemaVersion: 1, receipt: null },
      "dispatch.stop.preview": stopResult({ status: "planned" }, 1),
      "dispatch.stop.apply": () => { throw staleStopConflict(); },
    });
    expect(await f.stop()).toMatchObject({ ok: false, agent: { id: run.agentId },
      error: { remoteCode: "agent_dispatch_stop_conflict", disposition: "stale_generation" } });
    expect(f.operations()).toEqual(["agent_spawn.list", "dispatch.stop.status", "dispatch.stop.preview",
      "dispatch.stop.apply"]);
  });

  it("never re-plans an authorized stop the backend refuses", async () => {
    const f = stopWith({
      "dispatch.stop.status": stopResult({ status: "authorized", runtimeCloseOperationId: "close-1" }, 2),
      "dispatch.stop.apply": () => { throw staleStopConflict(); },
    });
    expect(await f.stop()).toMatchObject({ ok: false, error: { remoteCode: "agent_dispatch_stop_conflict" } });
    expect(f.operations()).toEqual(["agent_spawn.list", "dispatch.stop.status", "dispatch.stop.apply"]);
  });

  it("refuses a receipt for another Agent before applying it", async () => {
    const f = stopWith({
      "dispatch.stop.status": { schemaVersion: 1, receipt: null },
      "dispatch.stop.preview": stopResult({ status: "planned" }, 1, { agentId: "agent-other" }),
    });
    expect(await f.stop()).toMatchObject({ ok: false, error: { code: "agent_dispatch_stop_response_invalid" } });
    expect(f.operations()).not.toContain("dispatch.stop.apply");
  });

  describe("a Run whose agent never started (#3532)", () => {
    const failedRun = { ...run, launchState: "retry_required" };
    const ended = { schemaVersion: 1, receipt: { operationId: run.operationId, state: "failed",
      plan: { agentId: run.agentId } } };
    const refusal = (code, details) => () => { throw new BackendTransportError(code, { details }); };

    it("is ended without a stop, whichever state it was left in", async () => {
      for (const launchState of ["applying", "inspect_before_retry", "retry_required", "failed"]) {
        const f = stopWith({ "agent_spawn.discard": ended }, [{ ...run, launchState }]);
        const report = await f.stop();
        expect(report).toEqual({ ok: true, agent: { id: run.agentId, name: run.name },
          discarded: { operationId: run.operationId, launchState: "failed" } });
        expect(f.operations()).toEqual(["agent_spawn.list", "agent_spawn.discard"]);
        expect(f.requestBackend.mock.calls[1][1]).toMatchObject({ requiredCapabilities: ["agent_spawn.discard.v1"],
          body: { schemaVersion: 1, operationId: run.operationId } });
        expect(formatAgentRemovalReport(report, run.name))
          .toBe("nightly-review removed; it never started. Its worktree and branch are kept.");
      }
    });

    it("is stopped the ordinary way once the backend finds a runtime", async () => {
      const f = stopWith({
        "agent_spawn.discard": refusal("backend_transport_remote_error", { code: "agent_spawn_discard_runtime_present" }),
        "dispatch.stop.status": stopResult({ status: "workspace_preserved", runtime: {} }, 3),
      }, [failedRun]);
      expect(await f.stop()).toMatchObject({ ok: true, dispatchStop: { status: "workspace_preserved" } });
      expect(f.operations()).toEqual(["agent_spawn.list", "agent_spawn.discard", "dispatch.stop.status"]);
    });

    it("says why it stays when its start left a session that no stop can name", async () => {
      const message = "This agent has a session that its start didn't record.";
      const f = stopWith({
        "agent_spawn.discard": refusal("backend_transport_remote_error", { code: "agent_spawn_discard_runtime_present", message }),
        "dispatch.stop.status": { schemaVersion: 1, receipt: null },
        "dispatch.stop.preview": refusal("backend_transport_remote_error", { code: "agent_dispatch_stop_runtime_not_found" }),
      }, [failedRun]);
      const { error } = await f.stop();
      expect(error.remoteCode).toBe("agent_spawn_discard_runtime_present");
    });

    it.each(["agent_dispatch_stop_runtime_not_found", "agent_dispatch_stop_ownership_unsupported"])(
      "keeps an older backend's %s and says to update that backend", async (code) => {
      const f = stopWith({
        "agent_spawn.discard": refusal("backend_transport_capability_missing", { capability: "agent_spawn.discard.v1" }),
        "dispatch.stop.status": { schemaVersion: 1, receipt: null },
        "dispatch.stop.preview": refusal("backend_transport_remote_error", { code }),
      }, [failedRun]);
      const { error } = await f.stop();
      expect(error.remoteCode).toBe(code);
      expect(error.message).toMatch(/can't remove an agent that never started\. .*[Uu]pdate/u);
    });

    it("says nothing of an update when an older backend refuses to stop a runtime", async () => {
      const f = stopWith({
        "agent_spawn.discard": refusal("backend_transport_capability_missing", { capability: "agent_spawn.discard.v1" }),
        "dispatch.stop.status": { schemaVersion: 1, receipt: null },
        "dispatch.stop.preview": refusal("backend_transport_remote_error", { code: "agent_dispatch_stop_runtime_unavailable" }),
      }, [failedRun]);
      const { error } = await f.stop();
      expect(error.remoteCode).toBe("agent_dispatch_stop_runtime_unavailable");
      expect(error.message).not.toContain("never started");
    });

    it("reports any other refusal and stops nothing", async () => {
      const f = stopWith({ "agent_spawn.discard": refusal("backend_transport_remote_error",
        { code: "agent_spawn_revision_conflict" }) }, [failedRun]);
      expect(await f.stop()).toMatchObject({ ok: false, error: { remoteCode: "agent_spawn_revision_conflict" } });
      expect(f.operations()).toEqual(["agent_spawn.list", "agent_spawn.discard"]);
    });
  });

  describe("forwarding the calling agent on removal (#4626)", () => {
    it("sends caller on dispatch.stop.apply only when the backend advertises agent_runtime.stop.caller.v1", async () => {
      const CALLER_CAP = "agent_runtime.stop.caller.v1";
      const env = { DURE_AGENT_ID: "agent-lead" };
      for (const supported of [false, true]) {
        const calls = [];
        const requestBackend = vi.fn(async (_profile, request) => {
          calls.push(request);
          if (request.operation === "agent_spawn.list") {
            return { result: { schemaVersion: 1, runs: [run], nextCursor: null } };
          }
          if (request.operation === "dispatch.stop.status") return { result: { schemaVersion: 1, receipt: null } };
          if (request.operation === "dispatch.stop.preview") return { result: stopResult({ status: "planned" }, 1) };
          if (request.operation === "dispatch.stop.apply") {
            return { result: stopResult({ status: "workspace_preserved", runtime: {} }, 3) };
          }
          throw new Error(`Unexpected: ${request.operation}`);
        });
        const report = await collectRunRecordRemoval({
          selector: run.agentId,
          appReceipt,
          resolveBackend: async () => ({
            profile: { id: "local", transport: { kind: "local" }, expected: { capabilities: supported ? [CALLER_CAP] : [] } },
          }),
          requestBackend,
          environment: env,
        });
        expect(report.ok).toBe(true);
        const apply = calls.find((call) => call.operation === "dispatch.stop.apply");
        if (supported) {
          expect(apply.requiredCapabilities).toEqual(["dispatch.stop.apply", CALLER_CAP]);
          expect(apply.body.caller).toEqual({ agentId: "agent-lead" });
        } else {
          expect(apply.requiredCapabilities).toEqual(["dispatch.stop.apply"]);
          expect(apply.body.caller).toBeUndefined();
        }
      }
    });

    it("forwards caller to /hmux/stop without identify for known-local listed Agents, and includes callerClient for remote and bulk removals", async () => {
      const validClientId = "client-1234567890abcdef";
      const localIdentify = vi.fn(async () => ({ clientId: validClientId, agentId: "agent-lead" }));
      const localBodies = [];
      const localReport = await collectAgentRemoval({
        selector: "local-worker",
        registry: {
          state: "available",
          agents: [{ id: "agent-local-1", name: "local-worker", runtimeBinding: { source: "local", hostId: "local" } }],
        },
        appServer: { port: 4321, token: "t" },
        resolveBackend: async () => backend,
        requestBackend: vi.fn(async () => ({ result: { schemaVersion: 1, runs: [], nextCursor: null } })),
        requestApp: async (_url, init) => {
          localBodies.push(JSON.parse(init.body));
          return new Response(JSON.stringify({
            ok: true,
            agent: { id: "agent-local-1" },
            dispatchStop: { status: "workspace_preserved" },
          }), { status: 200 });
        },
        environment: { DURE_AGENT_ID: "agent-lead" },
        identify: localIdentify,
      });
      expect(localReport.ok).toBe(true);
      expect(localIdentify).not.toHaveBeenCalled();
      expect(localBodies).toEqual([{ name: "local-worker", confirm: true, caller: { agentId: "agent-lead" } }]);

      // Bulk removal (`agentId` with no registry) calls identify and forwards callerClient.
      const bulkIdentify = vi.fn(async () => ({ clientId: validClientId, agentId: "agent-lead" }));
      const bulkBodies = [];
      const bulkReport = await collectAgentRemoval({
        agentId: "agent-remote-1",
        appServer: { port: 4321, token: "t" },
        resolveBackend: async () => backend,
        requestApp: async (_url, init) => {
          bulkBodies.push(JSON.parse(init.body));
          return new Response(JSON.stringify({
            ok: true,
            agent: { id: "agent-remote-1" },
            dispatchStop: { status: "workspace_preserved" },
          }), { status: 200 });
        },
        environment: { DURE_AGENT_ID: "agent-lead" },
        identify: bulkIdentify,
      });
      expect(bulkReport.ok).toBe(true);
      expect(bulkIdentify).toHaveBeenCalledOnce();
      expect(bulkBodies).toEqual([{
        agentId: "agent-remote-1",
        confirm: true,
        caller: { agentId: "agent-lead" },
        callerClient: { clientId: validClientId, agentId: "agent-lead" },
      }]);
    });
  });
});
