import { describe, expect, it, vi } from "vitest";
import { CLIENT_OUTBOX_CAPABILITY } from "../cli/lib/client-outbox-send.mjs";
import { spawnParentRequestFields } from "../cli/lib/contracts/spawn-parent.mjs";
import { CLIENT_LINK_CAPABILITY } from "../cli/lib/profile-messages-command.mjs";
import { introduceCaller, resolveRunParentAcrossBackends } from "../cli/lib/run-parent.mjs";

// A Run started on a remote backend by an agent of this computer records
// that agent as its parent there, introduced through this computer's own
// backend (#1799).
const SESSION = { sessionId: "session-lead", workspaceId: "workspace-lead" };
const CALLER_ENV = { HMUX_SESSION_ID: SESSION.sessionId, HMUX_WORKSPACE_ID: SESSION.workspaceId };
const CLIENT = { clientId: "computer-0123456789", agentId: "agent-coordinator" };

function backend({ kind = "ssh", capabilities = [CLIENT_OUTBOX_CAPABILITY] } = {}) {
  return {
    profile: {
      id: kind === "local" ? "local" : "remote-a",
      transport: kind === "local" ? { kind: "local" } : { kind: "ssh", host: "dev.example.test", port: 22, user: "dev" },
      expected: { capabilities: ["agent_spawn.preview.v2", ...capabilities] },
    },
    transportOptions: {},
  };
}

describe("a Run on a remote backend records the agent of this computer that started it", () => {
  it("introduces the calling agent to that backend and records it as the parent there", async () => {
    const introduce = vi.fn(async () => CLIENT);
    await expect(resolveRunParentAcrossBackends({ environment: CALLER_ENV, backend: backend() }, { introduce }))
      .resolves.toEqual({ parent: CLIENT, source: "caller_client" });
    expect(introduce).toHaveBeenCalledWith({ profileId: "remote-a", caller: { session: SESSION } });
    expect(spawnParentRequestFields(CLIENT, true)).toEqual({ parentClient: CLIENT });
  });

  it("introduces nobody outside an agent, with --no-parent or --parent, on the local backend, or to a backend without the outbox", async () => {
    const introduce = vi.fn(async () => CLIENT);
    for (const [options, expected] of [
      [{ environment: {}, backend: backend() }, { parent: undefined, source: "none" }],
      [{ environment: CALLER_ENV, noParent: true, backend: backend() }, { parent: undefined, source: "none" }],
      [{ environment: CALLER_ENV, backend: backend({ capabilities: [] }) }, { parent: undefined, source: "none" }],
    ]) {
      await expect(resolveRunParentAcrossBackends(options, { introduce })).resolves.toEqual(expected);
    }
    const local = await resolveRunParentAcrossBackends(
      { environment: CALLER_ENV, backend: backend({ kind: "local", capabilities: ["agent_spawn.parent_link.v1"] }) },
      { introduce },
    );
    expect(local).toEqual({ parent: { session: SESSION }, source: "caller_session" });
    expect(introduce).not.toHaveBeenCalled();
  });

  it("records no parent when this computer's backend can't introduce the agent", async () => {
    await expect(resolveRunParentAcrossBackends(
      { environment: CALLER_ENV, backend: backend() },
      { introduce: async () => undefined },
    )).resolves.toEqual({ parent: undefined, source: "none" });
  });
});

describe("introducing the calling agent through this computer's backend", () => {
  const local = (capabilities = [CLIENT_LINK_CAPABILITY]) => async () => ({
    profile: { id: "local", transport: { kind: "local" }, expected: { capabilities } },
    transportOptions: {},
  });

  it("asks this computer's backend and takes the computer and agent it answers", async () => {
    const request = vi.fn(async () => ({ result: { schemaVersion: 1, ...CLIENT } }));
    await expect(introduceCaller({ profileId: "remote-a", caller: { agentId: CLIENT.agentId } }, { backend: local(), request }))
      .resolves.toEqual(CLIENT);
    expect(request.mock.calls[0][1]).toEqual({
      operation: "client_link.introduce",
      requiredCapabilities: [CLIENT_LINK_CAPABILITY],
      body: { schemaVersion: 1, profileId: "remote-a", agent: { agentId: CLIENT.agentId } },
    });
  });

  it("gives nothing when that backend can't, refuses, or answers what it shouldn't", async () => {
    const caller = { profileId: "remote-a", caller: { agentId: CLIENT.agentId } };
    const request = vi.fn(async () => ({ result: CLIENT }));
    await expect(introduceCaller(caller, { backend: local([]), request })).resolves.toBeUndefined();
    await expect(introduceCaller(caller, { backend: async () => ({ error: new Error("down") }), request }))
      .resolves.toBeUndefined();
    expect(request).not.toHaveBeenCalled();
    await expect(introduceCaller(caller, { backend: local(), request: async () => { throw new Error("refused"); } }))
      .resolves.toBeUndefined();
    await expect(introduceCaller(caller, { backend: local(), request: async () => ({ result: { clientId: "NOT VALID", agentId: "a" } }) }))
      .resolves.toBeUndefined();
  });
});
