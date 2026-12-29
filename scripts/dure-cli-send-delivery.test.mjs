import { afterEach, describe, expect, it, vi } from "vitest";
import { parseOpts } from "../cli/lib/cli-options.mjs";
import { runSendCommand } from "../cli/lib/send-command.mjs";
import { recordedSendDelivery, sendDeliveryUnsupported, sendTargetDelivery } from "../cli/lib/send-delivery.mjs";
import { BackendProfileError } from "../cli/lib/backend-profiles.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport-error.mjs";
import { LocalBackendError } from "../cli/lib/local-backend-error.mjs";
import { requireSendBackend } from "../cli/lib/send-backend-refusal.mjs";

/** The refusal a send gets when its backend selection failed with `error`. */
function backendRefusal(error) {
  try {
    requireSendBackend({ error });
  } catch (refusal) {
    return refusal;
  }
  throw new Error("requireSendBackend accepted a failed selection");
}

afterEach(() => vi.restoreAllMocks());

const agent = { id: "agent-1", name: "worker", project: "fixture", sessionId: "session-1",
  runtimeBinding: { runtime: "hmux_managed_v1", source: "local", hostId: "local", sessionId: "session-1", workspaceId: "workspace-1" } };

/** Collaborators for runSendCommand whose target's Run recorded `delivery`. */
function collaborators({ target = agent, delivery = "inbox", sendDelivery } = {}) {
  const failures = [];
  return {
    parseOptions: parseOpts,
    loadRegistry: () => ({ agents: typeof target === "string" ? [] : [target] }),
    resolveAgent: () => target,
    send: vi.fn(async () => ({ sessionId: "session-1", workspaceId: "workspace-1", receipt: {} })),
    sendExactSession: vi.fn(async (sessionId) => ({ sessionId, workspaceId: "workspace-1", receipt: {} })),
    targetBackend: async () => null,
    sendTracked: vi.fn(async () => ({ sessionId: "session-1", workspaceId: "workspace-1",
      receipt: { kind: "durable_message", interactionId: "message.1", receiptPath: "/private/message.1.json", deliveries: [] } })),
    sendDelivery: sendDelivery ?? vi.fn(async () => delivery),
    fail: (message) => { failures.push(message); },
    environment: {},
    failures,
  };
}

function quiet() {
  vi.spyOn(process.stdout, "write").mockImplementation(() => true);
  return vi.spyOn(process.stderr, "write").mockImplementation(() => true);
}

function nothingSent(c) {
  expect(c.send).not.toHaveBeenCalled();
  expect(c.sendExactSession).not.toHaveBeenCalled();
  expect(c.sendTracked).not.toHaveBeenCalled();
}

describe("dure send to an Agent whose Run chose inbox delivery", () => {
  it("sends a tracked message and never terminal input", async () => {
    const stderr = quiet();
    const c = collaborators();
    await runSendCommand(["worker", "build is green"], c);
    expect(c.failures).toEqual([]);
    expect(c.sendDelivery).toHaveBeenCalledWith(agent, null);
    expect(c.sendTracked).toHaveBeenCalledTimes(1);
    expect(c.sendTracked.mock.calls[0][1]).toBe("build is green");
    expect(c.sendTracked.mock.calls[0][2].messageTitle).toBe("[dure send · unregistered]");
    expect(c.send).not.toHaveBeenCalled();
    expect(stderr.mock.calls.join("")).toContain("worker takes dure send only through its durable inbox");
  });

  it("follows an exact Session to the Agents bound to it", async () => {
    quiet();
    const c = collaborators({ target: "session-9" });
    await runSendCommand(["session-9", "--workspace", "workspace-1", "hello"], c);
    expect(c.sendDelivery).toHaveBeenCalledWith("session-9", null);
    expect(c.sendTracked.mock.calls[0][0]).toBe("session-9");
    expect(c.sendExactSession).not.toHaveBeenCalled();
  });

  it.each([
    [["--no-enter"], "--no-enter"],
    [["--idempotency-key", "key-1"], "--idempotency-key"],
    [["--window-label", "main"], "--window-label"],
    [["--draft-wait", "5"], "--draft-wait"],
    [["--ignore-draft"], "--ignore-draft"],
  ])("refuses %j, which only terminal input has", async (extra, flag) => {
    quiet();
    const c = collaborators();
    await runSendCommand(["worker", ...extra, "hello"], c);
    expect(c.failures).toHaveLength(1);
    expect(c.failures[0]).toContain("worker takes dure send only through its durable inbox");
    expect(c.failures[0]).toContain(`${flag} applies only to terminal input. Nothing was sent.`);
    nothingSent(c);
  });

  it("refuses a provider command instead of delivering it as a message", async () => {
    quiet();
    const c = collaborators();
    await runSendCommand(["worker", "/compact"], c);
    expect(c.failures[0]).toContain("a provider command such as /compact runs only as terminal input");
    nothingSent(c);
  });

  it("sends nothing when the target's Run records cannot be read", async () => {
    quiet();
    const c = collaborators({ sendDelivery: vi.fn(async () => {
      throw new Error("its backend is unavailable (backend_transport_unavailable)");
    }) });
    await runSendCommand(["worker", "hello"], c);
    expect(c.failures).toEqual(["Could not read how worker takes dure send input: its backend is unavailable " +
      "(backend_transport_unavailable). Nothing was sent. Retry, or send with --track."]);
    nothingSent(c);
  });

  it("states a backend that cannot be used once, without pointing at --track", async () => {
    quiet();
    const refusal = backendRefusal(new LocalBackendError("cli_older_than_backend", { currentCli: "/install/launcher/dure.mjs" }));
    const c = collaborators({ sendDelivery: vi.fn(async () => { throw refusal; }) });
    await runSendCommand(["worker", "hello"], c);
    expect(c.failures).toEqual(["The backend cannot be used (cli_older_than_backend): this dure CLI is older than the " +
      "running Dure backend, which no longer serves it; run the current Dure CLI instead: /install/launcher/dure.mjs. " +
      "Nothing was sent."]);
    nothingSent(c);
  });

  it("keeps terminal input for an Agent whose Run chose nothing", async () => {
    quiet();
    const c = collaborators({ delivery: null });
    await runSendCommand(["worker", "/compact"], c);
    await runSendCommand(["worker", "--no-enter", "draft"], c);
    expect(c.failures).toEqual([]);
    expect(c.send.mock.calls.map((call) => [call[2], call[3]])).toEqual([
      ["/compact", true], ["[dure send · unregistered] draft", false]]);
    expect(c.sendTracked).not.toHaveBeenCalled();
  });

  it("refuses a provider command with --track, which the agent would read as a message", async () => {
    quiet();
    for (const target of [agent, "session-9"]) {
      const c = collaborators({ target, delivery: null });
      await runSendCommand(["worker", "--track", "/model opus"], c);
      expect(c.failures).toEqual([`${target === agent ? "worker" : target} would read /model as a message in its inbox, not run it: ` +
        "a provider command runs only in an agent's terminal or Chat. Nothing was sent."]);
      nothingSent(c);
    }
  });

  const turn = (provider, state = {}) => ({ sessionId: "session-1", provider: { id: provider },
    runtime: { agentRuntimeState: { lifecycle: "running", activity: "working", ...state } } });

  it.each([["an Agent", agent, "send"], ["an exact Session", "session-1", "sendExactSession"]])(
    "refuses a provider command to %s in a turn during which its provider may drop it", async (_case, target, route) => {
      quiet();
      const c = { ...collaborators({ target, delivery: null }), readSession: vi.fn(async () => turn("codex")) };
      await runSendCommand(["session-1", "--workspace", "workspace-1", "/compact"], c);
      expect(c.failures).toEqual(["Session session-1 is in a turn, during which codex may drop /compact. " +
        "Send it again when the turn ends: dure wait session-1. Nothing was sent."]);
      expect(c.readSession.mock.calls[0]).toEqual([expect.objectContaining({ sessionId: "session-1", workspaceId: "workspace-1" }), null]);
      nothingSent(c);
      // What it left at the prompt, and a message, are no command to run now.
      await runSendCommand(["session-1", "--workspace", "workspace-1", "--no-enter", "/compact"], c);
      await runSendCommand(["session-1", "--workspace", "workspace-1", "hello"], c);
      expect(c.failures).toHaveLength(1);
      expect(c[route]).toHaveBeenCalledTimes(2);
      expect(c.readSession).toHaveBeenCalledTimes(1);
    });

  it("leaves a keyed provider command to the app, which may hold its receipt", async () => {
    quiet();
    const c = { ...collaborators({ delivery: null }), readSession: async () => turn("codex") };
    await runSendCommand(["worker", "--idempotency-key", "key-1", "/review"], c);
    expect(c.failures).toEqual([]);
    expect(c.send.mock.calls[0][5]).toBe("key-1");
  });

  it.each([
    ["Claude Code, which runs it itself, is in a turn", turn("claude")],
    ["the agent rests at its prompt", turn("codex", { activity: "waiting" })],
    ["only background work runs", turn("codex", { backgroundWork: true })],
    ["what the agent does is not known", { ...turn("codex"), runtime: { agentRuntimeState: null } }],
    ["the Session cannot be read", undefined],
  ])("sends a provider command when %s", async (_case, session) => {
    quiet();
    const c = { ...collaborators({ delivery: null }), readSession: async () => session };
    await runSendCommand(["worker", "/compact"], c);
    expect(c.failures).toEqual([]);
    expect(c.send.mock.calls[0][2]).toBe("/compact");
  });

  it("needs no Run answer for --track, which refuses the same options", async () => {
    quiet();
    const c = collaborators();
    await runSendCommand(["worker", "--track", "hello"], c);
    expect(c.sendDelivery).not.toHaveBeenCalled();
    expect(c.sendTracked).toHaveBeenCalledTimes(1);
    await runSendCommand(["worker", "--track", "--window-label", "main", "--ignore-draft", "hello"], c);
    expect(c.failures).toEqual(["--track sends a message that is always submitted and followed by its tracking " +
      "file; --window-label, --ignore-draft apply only to untracked input. Nothing was sent."]);
    expect(c.sendTracked).toHaveBeenCalledTimes(1);
  });
});

describe("a terminal receipt", () => {
  const hint = "; use --track to learn when it is read\n";
  async function receipt(args) {
    const stdout = vi.spyOn(process.stdout, "write").mockImplementation(() => true);
    vi.spyOn(process.stderr, "write").mockImplementation(() => true);
    const c = collaborators({ delivery: null });
    await runSendCommand(["worker", ...args], c);
    expect(c.failures).toEqual([]);
    expect(c.sendTracked).not.toHaveBeenCalled();
    const printed = stdout.mock.calls.join("");
    vi.restoreAllMocks();
    return printed;
  }

  it("points to --track, since terminal input never reports whether it was read", async () => {
    expect(await receipt(["hello"])).toContain(`provider acceptance unconfirmed${hint}`);
    expect(await receipt(["--json", "hello"])).not.toContain("--track");
  });

  it.each([
    ["--no-enter"], ["--idempotency-key", "key-1"], ["--window-label", "main"],
    ["--draft-wait", "5"], ["--ignore-draft"],
  ])("leaves --track out when %s has no inbox form", async (...flag) => {
    expect(await receipt([...flag, "hello"])).toContain("provider acceptance unconfirmed\n");
  });

  it("leaves --track out for a provider command, which is not a message", async () => {
    expect(await receipt(["/compact"])).toContain("provider acceptance unconfirmed\n");
  });
});

const run = (overrides = {}) => ({ agentId: "agent-1", operationId: "spawn-1", name: "worker", providerId: "claude",
  workspaceId: "workspace-1", projectId: "fixture", launchState: "succeeded", createdAtMs: 1, updatedAtMs: 2, ...overrides });

/** A backend that answers the Session lookup and the Run listing. */
function backend({ capabilities = ["agent_spawn.send_delivery.v1", "agent_runtime.native_session.resolve.v1"],
  runs = [run()], owners = ["agent-1"], error } = {}) {
  const requests = [];
  return {
    requests,
    backend: { profile: { id: "local", expected: { capabilities } }, transportOptions: {} },
    requestBackend: async (_profile, request) => {
      requests.push(request);
      if (error) throw error;
      if (request.operation === "agent_runtime.native_session.resolve.v1") {
        return { result: { schemaVersion: 1, sessionId: request.body.sessionId, complete: true,
          agents: owners.map((agentId) => ({ agentId, workspaceId: "workspace-1", bindingGeneration: 1 })) } };
      }
      const selected = runs.filter((entry) => [entry.agentId, entry.name, entry.operationId].includes(request.body.selector));
      return { result: { schemaVersion: 1, runs: selected, nextCursor: null } };
    },
  };
}

describe("reading a target's send delivery from its Run records", () => {
  it("reads a registered Agent's Runs by its ID", async () => {
    const f = backend({ runs: [run({ sendDelivery: "inbox" })] });
    expect(await sendTargetDelivery({ target: agent, ...f })).toBe("inbox");
    expect(f.requests).toMatchObject([{ operation: "agent_spawn.list", requiredCapabilities: ["agent_spawn.list"],
      body: { schemaVersion: 1, selector: "agent-1" } }]);
  });

  it("maps an exact Session to the Agents bound to it", async () => {
    const f = backend({ runs: [run({ agentId: "agent-2", name: "other", sendDelivery: "inbox" })], owners: ["agent-2"] });
    expect(await sendTargetDelivery({ target: "session-9", ...f })).toBe("inbox");
    expect(f.requests.map((request) => request.operation))
      .toEqual(["agent_runtime.native_session.resolve.v1", "agent_spawn.list"]);
  });

  it("reads the Runs of an Agent its backend found, which the app's list does not name", async () => {
    const f = backend({ runs: [run({ agentId: "agent-7", name: "worker", sendDelivery: "inbox" })] });
    const found = { id: "agent-7", name: "worker", runtimeBinding: { sessionId: "session-7", workspaceId: "workspace-1" } };
    expect(await sendTargetDelivery({ target: found, ...f })).toBe("inbox");
    expect(f.requests.map((request) => [request.operation, request.body.selector]))
      .toEqual([["agent_spawn.list", "agent-7"]]);
  });

  it("finds no delivery for an Agent without a Run choice", async () => {
    expect(await sendTargetDelivery({ target: agent, ...backend() })).toBeNull();
    expect(await sendTargetDelivery({ target: agent, ...backend({ runs: [] }) })).toBeNull();
    expect(await sendTargetDelivery({ target: "session-9", ...backend({ owners: [] }) })).toBeNull();
  });

  it("asks nothing of a backend that cannot record the choice", async () => {
    const f = backend({ capabilities: ["agent_spawn.list"] });
    expect(await sendTargetDelivery({ target: agent, ...f })).toBeNull();
    expect(f.requests).toEqual([]);
  });

  it.each(["backend_profiles_config_missing", "backend_profiles_selection_not_found"])(
    "finds no Run on a backend this machine does not have (%s)", async (code) => {
      expect(await sendTargetDelivery({ target: agent, backend: { error: { code } } })).toBeNull();
    });

  it("refuses a backend that cannot be used with the selection's own failure", async () => {
    const error = new BackendProfileError("backend_profiles_config_unsafe");
    await expect(sendTargetDelivery({ target: agent, backend: { error } })).rejects.toMatchObject({
      code: "dure_send_backend_unavailable", cause: error,
      message: `The backend cannot be used (backend_profiles_config_unsafe): ${error.message}. Nothing was sent.`,
    });
  });

  it.each([
    ["a failed request", backend({ error: Object.assign(new Error("down"), { code: "backend_transport_timeout" }) }),
      "its backend did not answer (backend_transport_timeout)"],
    ["an unknown delivery", backend({ runs: [run({ sendDelivery: "pigeon" })] }), "does not know (pigeon); update Dure"],
    ["an invalid listing", backend({ runs: [run({ launchState: "imagined" })] }), "Run records are unavailable"],
  ])("refuses to guess with %s", async (_label, f, message) => {
    await expect(sendTargetDelivery({ target: agent, requestBackend: f.requestBackend, ...f }))
      .rejects.toMatchObject({ code: "dure_send_delivery_unreadable", message: expect.stringContaining(message) });
  });

  it("stops after a bounded number of pages", async () => {
    let page = 0;
    const requestBackend = async () => {
      page += 1;
      const runs = Array.from({ length: 64 }, (_, i) =>
        run({ operationId: `spawn-${String(page).padStart(2, "0")}-${String(i).padStart(2, "0")}` }));
      return { result: { schemaVersion: 1, runs, nextCursor: runs.at(-1).operationId } };
    };
    await expect(recordedSendDelivery({ agentIds: ["agent-1"], requestBackend,
      backend: { profile: { id: "local" }, transportOptions: {} } }))
      .rejects.toMatchObject({ code: "dure_send_delivery_unreadable", message: expect.stringContaining("pages") });
    expect(page).toBe(4);
  });
});

/** The backend's own refusal of a request, as the transport reports it. */
const refusal = (code) => new BackendTransportError("backend_transport_remote_error",
  { details: { code, disposition: "retry_same" } });

/** A backend that refuses the first `refused` requests with `code`, then
 * answers as backend() does, and records the pauses between tries. */
function refusingBackend(code, refused, options) {
  const f = backend(options);
  let calls = 0;
  const pauses = [];
  return {
    ...f, pauses, pause: async (ms) => { pauses.push(ms); },
    requestBackend: async (profile, request) => {
      calls += 1;
      if (calls <= refused) {
        f.requests.push(request);
        throw refusal(code);
      }
      return f.requestBackend(profile, request);
    },
  };
}

describe("reading a target's send delivery while its backend is busy", () => {
  it.each(["recovering", "backend_busy"])("asks again after the backend refused the read (%s)", async (code) => {
    const f = refusingBackend(code, 2, { runs: [run({ sendDelivery: "inbox" })] });
    expect(await sendTargetDelivery({ target: agent, ...f })).toBe("inbox");
    expect(f.requests.map((request) => request.operation)).toEqual(Array(3).fill("agent_spawn.list"));
    expect(f.pauses).toEqual([250, 1_000]);
  });

  it("reads an exact Session's Agents again with its Runs", async () => {
    const f = refusingBackend("backend_busy", 1, { runs: [run({ sendDelivery: "inbox" })] });
    expect(await sendTargetDelivery({ target: "session-9", ...f })).toBe("inbox");
    expect(f.requests.map((request) => request.operation)).toEqual([
      "agent_runtime.native_session.resolve.v1", "agent_runtime.native_session.resolve.v1", "agent_spawn.list"]);
  });

  it("names the backend's refusal once its tries run out", async () => {
    const f = refusingBackend("recovering", Infinity);
    await expect(sendTargetDelivery({ target: agent, ...f })).rejects.toMatchObject({
      code: "dure_send_delivery_unreadable", message: "its backend is busy or starting (recovering)",
      cause: { details: { code: "recovering", disposition: "retry_same" },
        message: "the backend rejected the request. It was still switching to a new generation after about 4 s; " +
          "run the same command again shortly" },
    });
    expect(f.requests).toHaveLength(4);
    expect(f.pauses).toEqual([250, 1_000, 3_000]);
  });

  it("asks again past a deadline its backend ran out of while it started, within the send's (#3099)", async () => {
    const f = refusingBackend("backend_request_deadline_exceeded", 6, { runs: [run({ sendDelivery: "inbox" })] });
    const deadlines = [];
    const request = f.requestBackend;
    f.requestBackend = async (profile, asked, transport) => {
      deadlines.push(transport.deadlineMs);
      return request(profile, asked, transport);
    };
    f.backend = { ...f.backend, profile: { ...f.backend.profile, deadlineMs: 185_000 } };
    expect(await sendTargetDelivery({ target: agent, ...f })).toBe("inbox");
    expect(f.requests).toHaveLength(7);
    expect(f.pauses).toEqual([250, 1_000, 3_000, 3_000, 3_000, 3_000]);
    // A later try is given what is left of the send's deadline.
    expect(deadlines[0]).toBeUndefined();
    expect(deadlines.slice(1).every((ms) => ms > 180_000 && ms <= 185_000)).toBe(true);
  });

  it("asks a busy backend again one request at a time once its admission tries ran out", async () => {
    const f = refusingBackend("backend_busy", 5, { runs: [run({ sendDelivery: "inbox" })] });
    f.backend = { ...f.backend, profile: { ...f.backend.profile, deadlineMs: 185_000 } };
    expect(await sendTargetDelivery({ target: agent, ...f })).toBe("inbox");
    expect(f.requests).toHaveLength(6);
    expect(f.pauses).toEqual([250, 1_000, 3_000, 250, 1_000]);
  });

  it("does not ask again after a refusal that waiting does not change", async () => {
    const f = refusingBackend("agent_spawn_list_request_invalid", Infinity);
    await expect(sendTargetDelivery({ target: agent, ...f })).rejects.toMatchObject({
      message: "its backend refused the read (agent_spawn_list_request_invalid)" });
    expect(f.requests).toHaveLength(1);
    expect(f.pauses).toEqual([]);
  });

  it("sends terminal input once after a refused read, without a tracked copy", async () => {
    quiet();
    const f = refusingBackend("backend_busy", 1);
    const c = collaborators({ sendDelivery: (target) => sendTargetDelivery({ target, ...f }) });
    await runSendCommand(["worker", "--json", "report ready"], c);
    expect(c.failures).toEqual([]);
    expect(c.send).toHaveBeenCalledTimes(1);
    expect(c.send.mock.calls[0][2]).toBe("[dure send · unregistered] report ready");
    expect(c.sendTracked).not.toHaveBeenCalled();
  });
});

describe("following a backend switch during read-only send lookups (#2689)", () => {
  const localBackend = (generation, capabilities = ["agent_spawn.send_delivery.v1", "agent_runtime.native_session.resolve.v1"]) => ({
    profile: {
      id: "local",
      transport: { kind: "local", endpoint: { kind: "unix_socket", path: `/tmp/cp.${generation}.sock` } },
      expected: { generation, capabilities },
    },
    transportOptions: {},
  });

  it("re-picks the current backend when the old generation answers recovering and its socket then disappears", async () => {
    const oldBackend = localBackend("local-v1-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
    const newBackend = localBackend("local-v1-bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb");
    const seen = [];
    const pauses = [];
    let picks = 0;
    let activeBackend = oldBackend;

    const requestBackend = async (profile, request) => {
      seen.push([profile.expected.generation, request.operation]);
      if (profile.expected.generation === oldBackend.profile.expected.generation) {
        if (seen.length === 1) throw refusal("recovering");
        throw new BackendTransportError("backend_transport_unavailable");
      }
      return { result: { schemaVersion: 1, runs: [run({ sendDelivery: "inbox" })], nextCursor: null } };
    };

    const pickBackend = async () => {
      picks += 1;
      // First re-pick after recovering still sees the old generation before it finishes switching;
      // second re-pick after socket disappears sees the new generation.
      if (picks >= 2) activeBackend = newBackend;
      return activeBackend;
    };

    const picked = [];
    const delivery = await sendTargetDelivery({
      target: agent,
      backend: oldBackend,
      pickBackend,
      onBackend: (next) => picked.push(next.profile.expected.generation),
      requestBackend,
      pause: async (ms) => { pauses.push(ms); },
    });

    expect(delivery).toBe("inbox");
    expect(seen).toEqual([
      [oldBackend.profile.expected.generation, "agent_spawn.list"],
      [oldBackend.profile.expected.generation, "agent_spawn.list"],
      [newBackend.profile.expected.generation, "agent_spawn.list"],
    ]);
    expect(picked).toEqual([newBackend.profile.expected.generation]);
    expect(pauses).toEqual([250]);
  });

  it.each(["backend_transport_unavailable", "backend_transport_generation_mismatch"])(
    "immediately re-picks and succeeds when %s occurs after a backend switch",
    async (errorCode) => {
      const oldBackend = localBackend("local-v1-11111111111111111111111111111111");
      const newBackend = localBackend("local-v1-22222222222222222222222222222222");
      const seen = [];
      const pauses = [];
      const requestBackend = async (profile, request) => {
        seen.push([profile.expected.generation, request.operation]);
        if (profile.expected.generation === oldBackend.profile.expected.generation) {
          throw new BackendTransportError(errorCode);
        }
        return { result: { schemaVersion: 1, runs: [run({ sendDelivery: "inbox" })], nextCursor: null } };
      };

      const delivery = await sendTargetDelivery({
        target: agent,
        backend: oldBackend,
        pickBackend: async () => newBackend,
        requestBackend,
        pause: async (ms) => { pauses.push(ms); },
      });

      expect(delivery).toBe("inbox");
      expect(seen).toEqual([
        [oldBackend.profile.expected.generation, "agent_spawn.list"],
        [newBackend.profile.expected.generation, "agent_spawn.list"],
      ]);
      expect(pauses).toEqual([]);
    },
  );

  it("does not loop when backend_transport_unavailable is not a generation switch", async () => {
    const sameBackend = localBackend("local-v1-33333333333333333333333333333333");
    const requestBackend = vi.fn(async () => {
      throw new BackendTransportError("backend_transport_unavailable");
    });
    const pickBackend = vi.fn(async () => sameBackend);
    const pause = vi.fn(async () => {});

    await expect(sendTargetDelivery({
      target: agent,
      backend: sameBackend,
      pickBackend,
      requestBackend,
      pause,
    })).rejects.toMatchObject({
      code: "dure_send_delivery_unreadable",
      message: "its backend did not answer (backend_transport_unavailable)",
    });
    expect(requestBackend).toHaveBeenCalledTimes(1);
    expect(pickBackend).toHaveBeenCalledTimes(1);
    expect(pause).not.toHaveBeenCalled();
  });

  it("waits briefly when re-picking sees recovering and then switches to the new generation", async () => {
    const oldBackend = localBackend("local-v1-44444444444444444444444444444444");
    const newBackend = localBackend("local-v1-55555555555555555555555555555555");
    const pauses = [];
    let picks = 0;
    const pickBackend = async () => {
      picks += 1;
      if (picks === 1) return { error: new LocalBackendError("recovering") };
      return newBackend;
    };
    const requestBackend = async (profile) => {
      if (profile.expected.generation === oldBackend.profile.expected.generation) {
        throw new BackendTransportError("backend_transport_unavailable");
      }
      return { result: { schemaVersion: 1, runs: [run({ sendDelivery: "inbox" })], nextCursor: null } };
    };

    const delivery = await sendTargetDelivery({
      target: agent,
      backend: oldBackend,
      pickBackend,
      requestBackend,
      pause: async (ms) => { pauses.push(ms); },
    });

    expect(delivery).toBe("inbox");
    expect(picks).toBe(2);
    expect(pauses).toEqual([250]);
  });

  it("follows a backend switch in runSendCommand for read-only delivery lookup and sends once to the new backend", async () => {
    quiet();
    const oldBackend = localBackend("local-v1-66666666666666666666666666666666");
    const newBackend = localBackend("local-v1-77777777777777777777777777777777");
    let targetBackendCalls = 0;
    const targetBackend = vi.fn(async () => {
      targetBackendCalls += 1;
      return targetBackendCalls === 1 ? oldBackend : newBackend;
    });
    const requestBackend = vi.fn(async (profile) => {
      if (profile.expected.generation === oldBackend.profile.expected.generation) {
        throw new BackendTransportError("backend_transport_unavailable");
      }
      return { result: { schemaVersion: 1, runs: [run({ sendDelivery: "inbox" })], nextCursor: null } };
    });
    const sendTracked = vi.fn(async () => ({
      sessionId: "session-1",
      workspaceId: "workspace-1",
      receipt: { kind: "durable_message", interactionId: "message.1", receiptPath: "/private/message.1.json", deliveries: [] },
    }));
    const failures = [];

    await runSendCommand(["worker", "ship it"], {
      parseOptions: parseOpts,
      loadRegistry: () => ({ agents: [agent] }),
      resolveAgent: () => agent,
      send: vi.fn(),
      sendExactSession: vi.fn(),
      targetBackend,
      requestBackend,
      sendTracked,
      fail: (message) => { failures.push(message); },
      environment: {},
    });

    expect(failures).toEqual([]);
    expect(targetBackend).toHaveBeenCalledTimes(2);
    expect(requestBackend).toHaveBeenCalledTimes(2);
    expect(sendTracked).toHaveBeenCalledTimes(1);
    expect(sendTracked.mock.calls[0][3]).toBe(newBackend);
  });

  it("never retries a mutating send when it fails after reaching a backend", async () => {
    quiet();
    const oldBackend = localBackend("local-v1-88888888888888888888888888888888");
    const requestBackend = vi.fn(async () => ({
      result: { schemaVersion: 1, runs: [run({ sendDelivery: "inbox" })], nextCursor: null },
    }));
    const sendTracked = vi.fn(async () => {
      throw new BackendTransportError("backend_transport_unavailable");
    });
    const targetBackend = vi.fn(async () => oldBackend);
    const failures = [];

    await runSendCommand(["worker", "do not duplicate"], {
      parseOptions: parseOpts,
      loadRegistry: () => ({ agents: [agent] }),
      resolveAgent: () => agent,
      send: vi.fn(),
      sendExactSession: vi.fn(),
      targetBackend,
      requestBackend,
      sendTracked,
      fail: (message) => { failures.push(message); },
      environment: {},
    });

    expect(sendTracked).toHaveBeenCalledTimes(1);
    expect(failures).toHaveLength(1);
  });
});

describe("which Runs may take dure send only through their inbox", () => {
  const profile = (endpoint, kind = "ssh") => ({ id: "host-a", transport: { kind, endpoint } });
  const unix = { kind: "unix_socket", path: "/home/a/.dure/backend/control.sock" };
  const pipe = { kind: "windows_named_pipe", name: "\\\\.\\pipe\\dure" };
  const reported = (version) => vi.fn(async () => ({ state: "reported", version }));
  const check = (providerId, backend, observeRelease = reported("0.2.139"), extra = {}) => sendDeliveryUnsupported({
    providerId, sendDelivery: "inbox", backend, platform: "darwin", observeRelease, ...extra,
  });

  it("takes an inbox for a provider whose integration the person installs, wherever it runs", async () => {
    const observeRelease = reported("0.1.0");
    for (const providerId of ["claude", "codex"]) {
      expect(await check(providerId, { profile: profile(pipe, "local") }, observeRelease)).toBeNull();
    }
    expect(observeRelease).not.toHaveBeenCalled();
    expect(await sendDeliveryUnsupported({ providerId: "gemini", sendDelivery: undefined })).toBeNull();
  });

  it("refuses a provider without Dure's inbox", async () => {
    expect(await check("gemini", { profile: profile(unix) })).toMatchObject({
      code: "run_send_delivery_unsupported",
      message: expect.stringContaining("gemini has none"),
    });
  });

  it("takes agy's from a macOS or Linux backend on the launcher's first release or later", async () => {
    // A newer backend than the first release, whatever this client's own release.
    for (const [target, version] of [
      [{ profile: profile(unix), transportOptions: { fixture: true } }, "0.2.139"],
      [{ profile: profile(unix, "local") }, "0.2.140"],
      // An SSH backend forwards to a TCP port on a macOS or Linux host.
      [{ profile: profile({ kind: "tcp", host: "127.0.0.1", port: 6767 }) }, "1.0.0"],
    ]) {
      const observeRelease = reported(version);
      expect(await check("antigravity", target, observeRelease, { deadlineMs: 900 })).toBeNull();
      expect(observeRelease).toHaveBeenCalledWith({ profile: target.profile, transportOptions: target.transportOptions, deadlineMs: 900 });
    }
    const backend = { profile: profile(unix) };
    const refusals = [
      [{ profile: profile(pipe, "local") }, reported("0.2.139"), "Backend host-a runs on Windows."],
      // A local backend of a Windows computer, whatever its socket.
      [{ profile: profile(unix, "local") }, reported("0.2.139"), "Backend host-a runs on Windows.", "win32"],
      [backend, reported("0.2.138"), "Backend host-a runs Dure 0.2.138."],
      [backend, vi.fn(async () => ({ state: "unreported" })), "Backend host-a runs a release too old to report its version."],
      [backend, vi.fn(async () => ({ state: "unknown" })), "Dure could not read which release backend host-a runs."],
    ];
    for (const [target, observe, reason, platform = "darwin"] of refusals) {
      const refusal = await check("antigravity", target, observe, { platform });
      expect(refusal?.code, reason).toBe("run_send_delivery_unsupported");
      expect(refusal.message).toContain(reason);
      expect(refusal.message).toMatch(/^--send-delivery inbox with antigravity needs the inbox Dure's antigravity launcher opens/u);
      expect(refusal.message).toMatch(/Nothing was started\.$/u);
    }
    expect((await check("antigravity", backend, reported("0.2.138"))).message)
      .toContain("which a backend on Dure 0.2.139 or later has.");
  });

  /** Releases that never carry the agy launcher's inbox: none may pass.
   * 0.2.130, 0.2.131, 0.2.134, 0.2.135, 0.2.136 and 0.2.138 were published
   * without it; the 0.2.132, 0.2.133 and 0.2.137 tags were burned. If one more is published without it before this
   * lands, add it here and raise its firstBackendRelease in orchestration-launch-integration.mjs
   * (#1925). */
  const RELEASES_WITHOUT_AGY_INBOX = [
    "0.2.130", "0.2.131", "0.2.132", "0.2.133", "0.2.134", "0.2.135", "0.2.136", "0.2.137",
    "0.2.138",
  ];

  it.each(RELEASES_WITHOUT_AGY_INBOX)("refuses agy's inbox on %s, which never carries it", async (version) => {
    expect((await check("antigravity", { profile: profile(unix) }, reported(version)))?.code)
      .toBe("run_send_delivery_unsupported");
  });

  it("requires Cursor's own inbox release, not merely a backend with Antigravity's inbox", async () => {
    const backend = { profile: profile(unix) };
    for (const version of ["0.2.139", "0.3.1", "0.3.2", "0.3.3", "0.3.4", "0.3.5"]) {
      const refusal = await check("cursor", backend, reported(version));
      expect(refusal?.code).toBe("run_send_delivery_unsupported");
      expect(refusal.message).toContain("which a backend on Dure 0.3.6 or later has.");
    }
    for (const version of ["0.3.6", "1.0.0"]) {
      expect(await check("cursor", backend, reported(version))).toBeNull();
    }
    expect((await check("cursor", { profile: profile(pipe, "local") }, reported("1.0.0")))?.message)
      .toContain("runs only on a macOS or Linux host");
    expect((await check("cursor", backend, vi.fn(async () => ({ state: "unknown" }))))?.code)
      .toBe("run_send_delivery_unsupported");
  });
});

it("an app-started Agent with a timer takes a plain send in its inbox without a Run", async () => {
  const backend = { profile: { id: "local", transport: { kind: "local" },
    expected: { capabilities: ["agent_runtime.inbox_wake_policy.v1"] } } };
  const requestBackend = vi.fn(async () => ({ result: { schemaVersion: 1, agentId: agent.id, batchMs: 30000 } }));
  expect(await sendTargetDelivery({ target: agent, backend, requestBackend })).toBe("inbox");
  expect(requestBackend.mock.calls.map(([, r]) => r.operation)).toEqual(["agent_runtime.inbox_wake_policy.get"]);
});
