import { describe, expect, it, vi } from "vitest";
import { agentRunExitCode } from "../cli/lib/agent-run.mjs";
import {
  APP_HOST_TARGET_FEATURE,
  failedRunPresentation,
  formatRunPresentation,
  RUN_BACKGROUND_CAPABILITY,
  RUN_PARENT_AGENT_PRESENTATION_CAPABILITY,
  RUN_PARENT_PRESENTATION_CAPABILITY,
  RUN_START_ORDER_PRESENTATION_CAPABILITY,
  presentAgentRunRuntime,
  RUN_PANE_FAILED_EXIT_CODE,
  registerAgentRunInBackground,
  runCommandExitCode,
  runPresentationRequest,
  runReceiptSummary,
  WORKER_COLUMN_FLOOR_FEATURE,
} from "../cli/lib/run-presentation.mjs";
import {
  adoptExistingCheckout,
  loginGatedNativeReceipt,
  succeededNativeReceipt,
  succeededStructuredReceipt,
  trustGatedNativeReceipt,
} from "./fixtures/agent-spawn-receipts.mjs";

describe.each([
  ["native", succeededNativeReceipt, { runtime: "hmux_managed_v1" }],
  ["structured", succeededStructuredReceipt, { interactionProfile: "structured_protocol" }],
])("%s Run destination projection", (_name, makeReceipt, runtimeShape) => {
  const project = runPresentationRequest;
  const options = (receipt) => ({
    report: { kind: "dure.agent_spawn.apply", receipt },
    target: { state: "requested", spaceId: "space-a", windowLabel: "main" },
    profile: { id: "local", transport: { kind: "local" } },
    projectPath: "/repo",
  });

  function presentation(receipt, changes = {}) {
    const input = options(receipt);
    const expected = project(input);
    const pane = {
      spaceId: expected.spaceId,
      panelId: `agent:${expected.agentId}`,
      agentId: expected.agentId,
      outcome: "created",
      ...(_name === "native"
        ? {
            runtime: expected.runtime,
            sessionId: expected.sessionId,
            workspaceId: expected.workspaceId,
          }
        : {
            interactionProfile: expected.interactionProfile,
            interactionSessionId: expected.interactionSessionId,
          }),
      ...changes,
    };
    const fetchImpl = vi.fn(async () =>
      new Response(JSON.stringify({ ok: true, pane }), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      }),
    );
    return {
      pane,
      fetchImpl,
      run: () =>
        presentAgentRunRuntime({
          ...input,
          descriptor: {
            port: 42,
            token: "fixture-token",
            channel: "stable",
            generation: "fixture-generation",
            buildId: "0.2.16+fixture",
          },
          fetchImpl,
        }),
    };
  }

  it.each(["slot", "pane-neutral", "launcher:previous", "term:previous", "agent:previous"])(
    "reports the client's actual pane %s without deriving its ID from the Agent",
    async (panelId) => {
      for (const outcome of ["created", "reused"]) {
        const fixture = presentation(makeReceipt(), { panelId, outcome });
        await expect(fixture.run()).resolves.toMatchObject({
          state: "opened",
          pane: fixture.pane,
        });
        expect(fixture.fetchImpl).toHaveBeenCalledOnce();
      }
    },
  );

  it.each([
    "spaceId",
    "agentId",
    ...(_name === "native"
      ? ["sessionId", "workspaceId"]
      : ["interactionSessionId"]),
  ])(
    "does not accept a different %s behind a plausible pane ID",
    async (field) => {
      const fixture = presentation(makeReceipt(), { [field]: "wrong-target" });
      await expect(fixture.run()).rejects.toMatchObject({ code: "client_response_invalid" });
      expect(fixture.fetchImpl).toHaveBeenCalledOnce();
    },
  );

  it("projects the request for the Run's own runtime", () => {
    expect(project(options(makeReceipt()))).toMatchObject(runtimeShape);
  });

  it("sends the backend's actual checkout root to the client", () => {
    const receipt = makeReceipt();
    receipt.plan.request.worktree.checkout_path = "/selected/work/codex-1";
    receipt.plan.request.worktree.branch_mode = "existing";
    receipt.checkoutRegistration = {
      repositoryPath: "/repo",
      instance: {
        schemaVersion: 1,
        canonicalPath: "/canonical/work/codex-1",
        gitCommonDir: "/repo/.git",
        gitDir: "/repo/.git/worktrees/codex-1",
        instanceToken: `dwt1_${"a".repeat(32)}`,
      },
    };
    const outgoing = project(options(receipt));
    const expected = {
      kind: "dedicated",
      branch: "agent/codex-1",
      directoryName: "codex-1",
      rootPath: "/canonical/work/codex-1",
    };
    expect(outgoing.worktree).toEqual(expected);
  });

  it("sends the Run's parent Session only to an app that accepts it", () => {
    const receipt = makeReceipt();
    const parent = { sessionId: "session-lead", workspaceId: "workspace-lead" };
    receipt.plan.request.parent = parent;
    const accepting = { capabilities: [RUN_PARENT_PRESENTATION_CAPABILITY] };
    expect(project({ ...options(receipt), descriptor: accepting }).parent).toEqual(parent);
    // An older app rejects unknown request keys, so it never sees one.
    expect("parent" in project({ ...options(receipt), descriptor: { capabilities: [] } })).toBe(false);
    expect("parent" in project(options(receipt))).toBe(false);
    expect("parent" in project({ ...options(makeReceipt()), descriptor: accepting })).toBe(false);
  });

  it("sends the Run's parent Agent only to an app that reads it, else the Session or nothing", () => {
    const chatParented = makeReceipt();
    chatParented.plan.request.parentAgent = { agentId: "agent-coordinator" };
    const both = makeReceipt();
    const parent = { sessionId: "session-lead", workspaceId: "workspace-lead" };
    both.plan.request.parent = parent;
    both.plan.request.parentAgent = { agentId: "agent-coordinator" };
    const agentAware = {
      capabilities: [RUN_PARENT_PRESENTATION_CAPABILITY, RUN_PARENT_AGENT_PRESENTATION_CAPABILITY],
    };
    const sessionOnly = { capabilities: [RUN_PARENT_PRESENTATION_CAPABILITY] };
    expect(project({ ...options(chatParented), descriptor: agentAware }).parent)
      .toEqual({ agentId: "agent-coordinator" });
    expect(project({ ...options(both), descriptor: agentAware }).parent)
      .toEqual({ agentId: "agent-coordinator" });
    // An app that reads only Session parents still gets one, and never an
    // Agent shape it would refuse as an invalid parent.
    expect(project({ ...options(both), descriptor: sessionOnly }).parent).toEqual(parent);
    expect("parent" in project({ ...options(chatParented), descriptor: sessionOnly })).toBe(false);
    expect("parent" in project({ ...options(chatParented), descriptor: { capabilities: [] } })).toBe(false);
  });

  it("sends the Run's start time only to an app that orders workers by it", () => {
    const receipt = makeReceipt();
    const accepting = { capabilities: [RUN_START_ORDER_PRESENTATION_CAPABILITY] };
    expect(project({ ...options(receipt), descriptor: accepting }).startedAtMs).toBe(
      receipt.createdAtMs,
    );
    // An older app rejects unknown request keys, so it never sees one.
    expect("startedAtMs" in project({ ...options(receipt), descriptor: { capabilities: [] } })).toBe(false);
    expect("startedAtMs" in project(options(receipt))).toBe(false);
  });

  it("asks for the worker column floor only from an app whose background contract lists it", () => {
    const receipt = makeReceipt();
    const floorReading = {
      capabilities: [RUN_BACKGROUND_CAPABILITY],
      capabilityFeatures: { [RUN_BACKGROUND_CAPABILITY]: [WORKER_COLUMN_FLOOR_FEATURE] },
    };
    const asked = { ...options(receipt), workerColumnFloor: true };
    expect(project({ ...asked, descriptor: floorReading }).workerColumnFloor).toBe(true);
    // An older app rejects unknown request keys, so it never sees one: no
    // feature list, the feature under no listed capability, or none at all.
    for (const descriptor of [
      { capabilities: [RUN_BACKGROUND_CAPABILITY] },
      { capabilityFeatures: floorReading.capabilityFeatures },
      { ...floorReading, capabilityFeatures: { [RUN_BACKGROUND_CAPABILITY]: "worker_column_floor_v1" } },
      undefined,
    ]) {
      expect("workerColumnFloor" in project({ ...asked, descriptor })).toBe(false);
    }
    // An explicit open never asks, and a background registration has no pane.
    expect("workerColumnFloor" in project({ ...options(receipt), descriptor: floorReading })).toBe(false);
    expect("workerColumnFloor" in project({
      ...asked,
      target: { state: "background", windowLabel: "main" },
      descriptor: floorReading,
    })).toBe(false);
  });

  it("names the app SSH Host its backend is linked to only to an app that reads it", () => {
    const remote = { host: "build.example.test", port: 22, user: "dure" };
    const reading = {
      capabilities: [RUN_BACKGROUND_CAPABILITY],
      capabilityFeatures: { [RUN_BACKGROUND_CAPABILITY]: [APP_HOST_TARGET_FEATURE] },
    };
    const links = new Map([
      ["build", { profileId: "build", hostId: "ssh-build" }],
      ["other", { profileId: "other", hostId: "ssh-other" }],
    ]);
    const asked = {
      ...options(makeReceipt()),
      profile: { id: "build", transport: { kind: "ssh", ...remote } },
      loadLinks: () => links,
    };
    expect(project({ ...asked, descriptor: reading })).toMatchObject({
      source: "ssh", hostId: "build", appHostId: "ssh-build", remote,
    });
    // An older app rejects unknown request keys, and a profile no Host is
    // linked to is found by its address: neither gets one.
    for (const changes of [
      { descriptor: { capabilities: [RUN_BACKGROUND_CAPABILITY] } },
      {},
      { descriptor: reading, loadLinks: () => new Map() },
      { descriptor: reading, profile: { id: "local", transport: { kind: "local" } } },
    ]) {
      expect(project({ ...asked, ...changes })).not.toHaveProperty("appHostId");
    }
  });

  it("reports a worker its lead's column had no readable cell for as running in the background", async () => {
    const receipt = makeReceipt();
    const descriptor = {
      port: 42,
      token: "fixture-token",
      capabilities: [RUN_BACKGROUND_CAPABILITY],
      capabilityFeatures: { [RUN_BACKGROUND_CAPABILITY]: [WORKER_COLUMN_FLOOR_FEATURE] },
    };
    const runtimeKey = _name === "native" ? "sessionId" : "interactionSessionId";
    const answer = (body, changes = {}) => ({
      ok: true,
      reason: "worker_column_full",
      agent: { agentId: body.agentId, [runtimeKey]: body[runtimeKey], ...changes },
    });
    const present = (respond, workerColumnFloor = true) =>
      presentAgentRunRuntime({
        ...options(receipt),
        descriptor,
        workerColumnFloor,
        fetchImpl: vi.fn(async (_url, init) =>
          new Response(JSON.stringify(respond(JSON.parse(init.body))))),
      });

    const presentation = await present((body) => answer(body));
    expect(presentation).toMatchObject({
      state: "background",
      reason: "worker_column_full",
      agent: { agentId: receipt.plan.agentId },
    });
    expect(runCommandExitCode(0, presentation)).toBe(0);
    expect(formatRunPresentation(presentation)).toBe(
      `pane\tbackground (worker_column_full); the Run continues without a pane. dure runs open ${receipt.plan.agentId} --space ID gives it one.`,
    );
    expect(runReceiptSummary({ kind: "dure.agent_spawn.apply", receipt }, presentation))
      .toMatchObject({ presentation: "background", panelId: null, spaceId: null });

    await expect(present((body) => answer(body, { agentId: "agent-other" })))
      .rejects.toMatchObject({ code: "client_response_invalid" });
    await expect(present((body) => answer(body, { [runtimeKey]: "runtime-other" })))
      .rejects.toMatchObject({ code: "client_response_invalid" });
    // An app never answers without a pane unless asked; such an answer is
    // no pane receipt.
    await expect(present((body) => answer(body), false))
      .rejects.toMatchObject({ code: "client_response_invalid" });
  });

  it("gives the command that opens a pane that failed (#4036)", () => {
    const receipt = makeReceipt();
    const error = Object.assign(new Error("not ready"), { code: "managed_session_not_ready" });
    const presentation = failedRunPresentation(error, {
      report: { receipt, source: { profileId: "local" } },
      target: { state: "requested", spaceId: "space 1" },
    });
    expect(formatRunPresentation(presentation)).toBe(
      "pane\tfailed (managed_session_not_ready); the Run continues headlessly. " +
        `Open its pane with dure runs open ${receipt.plan.agentId} --space 'space 1' --backend local in the app.`,
    );
  });

  it("keeps legacy default receipts usable without inventing a root", () => {
    expect(project(options(makeReceipt())).worktree).toEqual({
      kind: "dedicated",
      branch: "agent/codex-1",
      directoryName: "codex-1",
    });
  });

  it("presents a selected checkout without a source Agent or a derived directory", () => {
    const value = adoptExistingCheckout(makeReceipt());
    expect(project(options(value)).worktree).toEqual({
      kind: "existing_checkout", branch: "user/work", rootPath: "/repo/preexisting-checkout",
    });
    value.checkoutRegistration = { ...value.checkoutRegistration,
      instance: { ...value.checkoutRegistration.instance, instanceToken: `dwt1_${"b".repeat(32)}` } };
    expect(() => project(options(value))).toThrowError(
      expect.objectContaining({ code: "client_run_receipt_invalid" }),
    );
  });

  it("does not apply new-branch naming limits to an already selected checkout", () => {
    const value = adoptExistingCheckout(makeReceipt());
    const branch = `${"a".repeat(128)}/${"b".repeat(128)}`;
    value.plan.request.worktree.branch = branch;
    expect(project(options(value)).worktree).toEqual({
      kind: "existing_checkout", branch, rootPath: "/repo/preexisting-checkout",
    });
  });

  it("does not substitute the default location for a missing explicit result", () => {
    const receipt = makeReceipt();
    receipt.plan.request.worktree.checkout_path = "/selected/work/codex-1";
    expect(() => project(options(receipt))).toThrowError(
      expect.objectContaining({ code: "client_run_receipt_invalid" }),
    );
  });
});

it("registers a background structured Run without requesting a pane or Space", async () => {
  const receipt = succeededStructuredReceipt();
  const fetchImpl = vi.fn(async (_url, request) => {
    const body = JSON.parse(request.body);
    expect(body.presentation).toBe("background");
    expect(body.spaceId).toBeUndefined();
    return new Response(JSON.stringify({
      ok: true,
      agent: { agentId: body.agentId, interactionSessionId: body.interactionSessionId },
    }));
  });
  await expect(presentAgentRunRuntime({
    report: { kind: "dure.agent_spawn.apply", receipt },
    target: { state: "background", windowLabel: "main" },
    profile: { id: "local", transport: { kind: "local" } },
    projectPath: "/repo",
    descriptor: { port: 42, token: "fixture", channel: "stable", generation: "fixture", buildId: "fixture" },
    fetchImpl,
  })).resolves.toMatchObject({ state: "background", agent: { agentId: receipt.plan.agentId } });
  expect(fetchImpl).toHaveBeenCalledOnce();
});


describe("native Run background registration", () => {
  it("registers one exact runtime without selecting a Space or opening a pane", async () => {
    const receipt = succeededNativeReceipt();
    const fetchImpl = vi.fn(async (_url, init) => {
      const body = JSON.parse(init.body);
      expect(body).not.toHaveProperty("spaceId");
      expect(body).not.toHaveProperty("windowLabel");
      return new Response(JSON.stringify({ok:true,agent:{agentId:body.agentId,sessionId:body.sessionId}}));
    });
    const result = await registerAgentRunInBackground({report:{kind:"dure.agent_spawn.apply",receipt},
      profile:{id:"local",transport:{kind:"local"}},projectPath:"/repo",
      descriptor:{port:42,token:"fixture",capabilities:["agent.run_background_v1"]},fetchImpl});
    expect(result).toMatchObject({state:"registered",agentId:receipt.plan.agentId});
    expect(fetchImpl).toHaveBeenCalledOnce();
  });
  it("registers a chat Run in the background too, so the app lists it with no pane (#2905)", async () => {
    const receipt = succeededStructuredReceipt();
    const fetchImpl = vi.fn(async (url, init) => {
      const body = JSON.parse(init.body);
      expect(String(url)).toContain("/agent/present");
      expect(body).toMatchObject({ presentation: "background", agentId: receipt.plan.agentId, windowLabel: "main" });
      expect(body).not.toHaveProperty("spaceId");
      return new Response(JSON.stringify({ ok: true,
        agent: { agentId: body.agentId, interactionSessionId: body.interactionSessionId } }));
    });
    const result = await registerAgentRunInBackground({report:{kind:"dure.agent_spawn.apply",receipt},
      profile:{id:"local",transport:{kind:"local"}},projectPath:"/repo",
      descriptor:{port:42,token:"fixture",capabilities:["agent.run_background_v1"]},fetchImpl});
    expect(result).toEqual({ state: "registered", agentId: receipt.plan.agentId,
      interactionSessionId: expect.any(String) });
    expect(fetchImpl).toHaveBeenCalledOnce();
  });
  it("reports a chat Run the app did not list, and throws nothing", async () => {
    const fetchImpl = vi.fn(async () => new Response(JSON.stringify({ ok: true, agent: { agentId: "another-agent" } })));
    const result = await registerAgentRunInBackground({report:{kind:"dure.agent_spawn.apply",receipt:succeededStructuredReceipt()},
      profile:{id:"local",transport:{kind:"local"}},projectPath:"/repo",
      descriptor:{port:42,token:"fixture",capabilities:["agent.run_background_v1"]},fetchImpl});
    expect(result).toEqual({ state: "failed", error: { code: "client_response_invalid" } });
  });
  it("registers an SSH chat Run in the background with its app Host and recorded local parent (#5008)", async () => {
    const receipt = succeededStructuredReceipt();
    const fetchImpl = vi.fn(async (url, init) => {
      const body = JSON.parse(init.body);
      expect(String(url)).toContain("/agent/present");
      expect(body).toMatchObject({
        presentation: "background",
        agentId: receipt.plan.agentId,
        backendProfileId: "build-box",
        source: "ssh",
        hostId: "build-box",
        appHostId: "host-build",
        remote: { host: "build.example.test", port: 22, user: "dev" },
        parent: { agentId: "agent-lead-here" },
        windowLabel: "main",
      });
      return new Response(JSON.stringify({ ok: true,
        agent: { agentId: body.agentId, interactionSessionId: body.interactionSessionId } }));
    });
    const result = await registerAgentRunInBackground({
      report: { kind: "dure.agent_spawn.apply", receipt },
      profile: { id: "build-box", transport: { kind: "ssh", host: "build.example.test", port: 22, user: "dev" } },
      projectPath: "/srv/repo",
      adoptRemote: true,
      localParent: { agentId: "agent-lead-here" },
      loadLinks: () => new Map([["build-box", { profileId: "build-box", hostId: "host-build" }]]),
      descriptor: {
        port: 42,
        token: "fixture",
        capabilities: [RUN_BACKGROUND_CAPABILITY, RUN_PARENT_AGENT_PRESENTATION_CAPABILITY],
        capabilityFeatures: { [RUN_BACKGROUND_CAPABILITY]: [APP_HOST_TARGET_FEATURE] },
      },
      fetchImpl,
    });
    expect(result).toEqual({
      state: "registered",
      agentId: receipt.plan.agentId,
      interactionSessionId: expect.any(String),
    });
    expect(fetchImpl).toHaveBeenCalledOnce();
  });
  it("registers an SSH terminal Run in the background with its app Host and recorded local parent (#5008)", async () => {
    const receipt = succeededNativeReceipt();
    const fetchImpl = vi.fn(async (url, init) => {
      const body = JSON.parse(init.body);
      expect(String(url)).toContain("/agent/run-background");
      expect(body).toMatchObject({
        agentId: receipt.plan.agentId,
        backendProfileId: "build-box",
        source: "ssh",
        hostId: "build-box",
        appHostId: "host-build",
        remote: { host: "build.example.test", port: 22, user: "dev" },
        parent: { agentId: "agent-lead-here" },
      });
      expect(body).not.toHaveProperty("spaceId");
      expect(body).not.toHaveProperty("windowLabel");
      return new Response(JSON.stringify({ ok: true, agent: { agentId: body.agentId, sessionId: body.sessionId } }));
    });
    const result = await registerAgentRunInBackground({
      report: { kind: "dure.agent_spawn.apply", receipt },
      profile: { id: "build-box", transport: { kind: "ssh", host: "build.example.test", port: 22, user: "dev" } },
      projectPath: "/srv/repo",
      adoptRemote: true,
      localParent: { agentId: "agent-lead-here" },
      loadLinks: () => new Map([["build-box", { profileId: "build-box", hostId: "host-build" }]]),
      descriptor: {
        port: 42,
        token: "fixture",
        capabilities: [RUN_BACKGROUND_CAPABILITY, RUN_PARENT_AGENT_PRESENTATION_CAPABILITY],
        capabilityFeatures: { [RUN_BACKGROUND_CAPABILITY]: [APP_HOST_TARGET_FEATURE] },
      },
      fetchImpl,
    });
    expect(result).toMatchObject({ state: "registered", agentId: receipt.plan.agentId });
    expect(fetchImpl).toHaveBeenCalledOnce();
  });
  it("keeps headless no-client and non-adopted remote launches independent of local registration", async () => {
    const fetchImpl=vi.fn();
    expect(await registerAgentRunInBackground({profile:{transport:{kind:"ssh"}},descriptor:{capabilities:["agent.run_background_v1"]},fetchImpl})).toBeUndefined();
    expect(await registerAgentRunInBackground({profile:{transport:{kind:"ssh"}},adoptRemote:true,descriptor:{capabilities:[]},fetchImpl})).toBeUndefined();
    expect(await registerAgentRunInBackground({profile:{transport:{kind:"local"}},fetchImpl})).toBeUndefined();
    expect(fetchImpl).not.toHaveBeenCalled();
  });
});

describe("Run receipt summary", () => {
  const nativeReport = () => ({ kind: "dure.agent_spawn.apply", receipt: succeededNativeReceipt() });
  const launchedSession = (receipt) =>
    receipt.completed.find((stage) => stage.stage === "runtime_launch").evidence.session.sessionId;

  it("leads with the launched session and the opened pane for a verified native Run", () => {
    const report = nativeReport();
    const presentation = { state: "opened", pane: { spaceId: "space-a", panelId: "agent:pane-1", agentId: report.receipt.plan.agentId } };
    expect(runReceiptSummary(report, presentation)).toEqual({
      agentId: report.receipt.plan.agentId,
      sessionId: launchedSession(report.receipt),
      workspaceId: report.receipt.plan.workspaceId,
      panelId: "agent:pane-1",
      spaceId: "space-a",
      state: "succeeded",
      presentation: "opened",
      interactionProfile: "native_cli",
      permissionMode: "default",
      permissionOrigin: "backend_fallback",
      parent: null,
      parentAgent: null,
      sendDelivery: null,
      startupGate: null,
      error: null,
    });
  });

  it("exits 4, not 1, for a start that was made and waits, so nobody starts another", () => {
    const exits = (receipt) => runCommandExitCode(agentRunExitCode({ kind: "dure.agent_spawn.apply", action: "apply", receipt }), null);
    const stopped = (error_code) => {
      const receipt = trustGatedNativeReceipt();
      receipt.recovery.error_code = error_code;
      return receipt;
    };
    for (const code of ["agent_spawn_prompt_behind_code_mode", "agent_spawn_prompt_behind_hook_review", "agent_spawn_prompt_behind_login",
      "agent_spawn_prompt_behind_workspace_trust", "agent_spawn_prompt_held", "agent_spawn_waiting_for_folder_trust"]) {
      expect(exits(stopped(code)), code).toBe(4);
    }
    const held = runReceiptSummary({ receipt: stopped("agent_spawn_prompt_held") });
    expect(held.error.message).toContain("The agent was started, but was not working yet.");
    expect(held.error.message).toContain(`dure attach ${held.sessionId} --workspace ${held.workspaceId}`);
    expect(held.error.message).toContain("Dure holds the task and types it once the agent takes one: do not send the task again.");
    // It may never have reached the agent, or nothing says why.
    expect(exits(stopped("agent_spawn_prompt_unanswered"))).toBe(1);
    expect(exits(stopped(undefined))).toBe(1);
    expect(exits(succeededNativeReceipt())).toBe(0);
  });

  it("names the first-run screen a Run is stopped at, so the head says why the prompt is undelivered", () => {
    // A Codex account whose login expired: Codex sits on its sign-in screen
    // and the carried prompt waits behind it (#583).
    const login = runReceiptSummary({ kind: "dure.agent_spawn.apply", receipt: loginGatedNativeReceipt() });
    expect(login).toMatchObject({ state: "prompt_delivery_uncertain", startupGate: "login" });
    const trust = runReceiptSummary({ kind: "dure.agent_spawn.apply", receipt: trustGatedNativeReceipt() });
    expect(trust).toMatchObject({ state: "prompt_delivery_uncertain", startupGate: "workspace_trust" });
    // Claude asks once per account whether to turn on Code Mode (#2158).
    const codeMode = trustGatedNativeReceipt();
    codeMode.completed[1].evidence.startup_gate.kind = "code_mode";
    expect(runReceiptSummary({ kind: "dure.agent_spawn.apply", receipt: codeMode }))
      .toMatchObject({ state: "prompt_delivery_uncertain", startupGate: "code_mode" });

    // A gate answered before the prompt went in no longer holds the Run up.
    const answered = succeededNativeReceipt();
    answered.completed[1].evidence.startup_gate = { kind: "workspace_trust", launch_prompt_carried: false };
    expect(runReceiptSummary({ kind: "dure.agent_spawn.apply", receipt: answered }).startupGate).toBeNull();

    // An unknown gate kind is not vouched for.
    const unknown = loginGatedNativeReceipt();
    unknown.completed[1].evidence.startup_gate.kind = "Not A Token!";
    expect(runReceiptSummary({ kind: "dure.agent_spawn.apply", receipt: unknown }).startupGate).toBeNull();
  });

  it("reports the runtime's actual session, not the planned one, when the launch landed elsewhere", () => {
    const receipt = succeededNativeReceipt({ sessionId: "session-relaunched", launchIdempotencyKey: "spawn-runtime:relaunch-1" });
    expect(receipt.plan.launch.sessionId).not.toBe("session-relaunched");
    expect(runReceiptSummary({ kind: "dure.agent_spawn.apply", receipt }).sessionId).toBe("session-relaunched");
  });

  it("leaves pane fields null for a headless Run and session null for a structured Run", () => {
    const headless = runReceiptSummary(nativeReport(), { state: "headless", reason: "no_client" });
    expect(headless).toMatchObject({ panelId: null, spaceId: null, presentation: "headless", state: "succeeded" });
    const structured = runReceiptSummary(
      { kind: "dure.agent_spawn.apply", receipt: succeededStructuredReceipt() },
      { state: "background", agent: { agentId: "agent-x" } },
    );
    expect(structured).toMatchObject({ sessionId: null, interactionProfile: "structured_protocol", presentation: "background", panelId: null });
    expect(structured.agentId).toBeTruthy();
  });

  it("falls back to the plan for an unverified receipt and to null for a backend error", () => {
    const report = nativeReport();
    report.receipt.state = "applying";
    report.receipt.completed = [];
    expect(runReceiptSummary(report)).toEqual({
      agentId: report.receipt.plan.agentId,
      sessionId: report.receipt.plan.launch.sessionId,
      workspaceId: report.receipt.plan.workspaceId,
      panelId: null,
      spaceId: null,
      state: "applying",
      presentation: null,
      interactionProfile: "native_cli",
      permissionMode: "default",
      permissionOrigin: "backend_fallback",
      parent: null,
      parentAgent: null,
      sendDelivery: null,
      startupGate: null,
      error: null,
    });
    expect(runReceiptSummary({ kind: "dure.agent_spawn.error", error: { code: "x" } })).toEqual({
      agentId: null, sessionId: null, workspaceId: null, panelId: null, spaceId: null,
      state: null, presentation: null, interactionProfile: null, permissionMode: null, permissionOrigin: null,
      parent: null, parentAgent: null, sendDelivery: null,
      startupGate: null, error: null,
    });
  });

  it("says why a Run stopped short: the failed stage, its code and its detail", () => {
    const report = nativeReport();
    report.receipt.state = "retry_required";
    report.receipt.completed = [];
    report.receipt.recovery = {
      kind: "retry_required",
      stage: "worktree",
      failed_attempt: 1,
      error_code: "workspace_identity_conflict",
      error_detail: "branch agent/codex-1 already exists",
      inputs: { stage: "worktree" },
    };
    expect(runReceiptSummary(report)).toMatchObject({
      state: "retry_required",
      error: { stage: "worktree", code: "workspace_identity_conflict", detail: "branch agent/codex-1 already exists" },
    });
    delete report.receipt.recovery.error_detail;
    expect(runReceiptSummary(report).error).toEqual({ stage: "worktree", code: "workspace_identity_conflict", detail: null, message: null });

    report.receipt.state = "prompt_delivery_uncertain";
    report.receipt.recovery = {
      kind: "do_not_replay_prompt", attempt: 1, error_code: "prompt_delivery_timeout",
      inputs: { stage: "prompt_delivery" },
    };
    expect(runReceiptSummary(report).error).toEqual({ stage: "prompt_delivery", code: "prompt_delivery_timeout", detail: null, message: null });

    report.receipt.state = "failed";
    report.receipt.recovery = { kind: "none" };
    report.receipt.terminalCode = "agent_spawn_runtime_launch_failed";
    expect(runReceiptSummary(report).error).toEqual({ stage: null, code: "agent_spawn_runtime_launch_failed", detail: null, message: null });
  });
});

describe("Run exit status", () => {
  it("exits 3, not 2, when a succeeded Run's pane fails to open", () => {
    // Exit 2 means nothing started; retrying on it must never start a
    // second agent beside one that is already working.
    expect(RUN_PANE_FAILED_EXIT_CODE).toBe(3);
    expect(runCommandExitCode(0, { state: "failed", error: { code: "client_space_mount_timeout" } })).toBe(3);
  });

  it("exits 0 for a succeeded Run that opened, stayed headless or registered in the background", () => {
    for (const state of ["opened", "headless", "background"]) {
      expect(runCommandExitCode(0, { state })).toBe(0);
    }
  });

  it("keeps the Run's own non-zero status ahead of a pane failure", () => {
    expect(runCommandExitCode(1, { state: "failed", error: { code: "client_space_changed" } })).toBe(1);
    expect(runCommandExitCode(1, { state: "opened" })).toBe(1);
  });
});
