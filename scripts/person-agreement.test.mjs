import { describe, expect, it, vi } from "vitest";
import { refuseSharingByAgent } from "../cli/lib/account-conversation-sharing.mjs";
import { collectAgentRuntimeCommand } from "../cli/lib/agent-runtime-command.mjs";

const session = { HMUX_SESSION_ID: "session-1", HMUX_WORKSPACE_ID: "workspace-1" };
const listed = (agents) => () => ({ state: "present", agents });
/** What callerAgent answers, as its own tests hold it. */
const identifiedAs = (caller) => async () => caller;

describe("an agreement that is a person's to give (#2046)", () => {
  it("is refused for the agent of a terminal session, by the name the app shows", async () => {
    const refused = await refuseSharingByAgent({ environment: session,
      loadRegistry: listed([{ id: "agent-1", name: "worker", sessionId: "session-1" }]) });
    expect(refused.code).toBe("person_agreement_required");
    expect(refused.message).toContain("This command runs inside the agent worker");
    expect(refused.message).toContain("Nothing was stopped or changed.");
    expect(refused.message).toContain("not a security check");
  });

  it("is refused for an agent only the backend knows, and for a Chat agent's tool shell", async () => {
    expect((await refuseSharingByAgent({ environment: session,
      identify: identifiedAs({ source: "session", agents: [{ id: "agent-1", name: "from-a-run" }] }) })).message)
      .toContain("inside the agent from-a-run");
    expect((await refuseSharingByAgent({ environment: { DURE_AGENT_ID: "agent-nobody-knows" },
      identify: identifiedAs({ source: "caller_agent", agents: [] }) })).message).toContain("runs inside an agent");
  });

  it("is taken from a person, also in a Dure terminal pane", async () => {
    expect(await refuseSharingByAgent({ environment: {} })).toBeNull();
    // A shell pane is a Session too, with no agent in it.
    expect(await refuseSharingByAgent({ environment: session,
      loadRegistry: listed([{ id: "agent-1", name: "elsewhere", sessionId: "session-2" }]),
      identify: identifiedAs({ source: "session", agents: [] }) })).toBeNull();
  });

  it("is refused where nothing can say whose session it is", async () => {
    const refused = await refuseSharingByAgent({ environment: session,
      identify: identifiedAs({ source: "session", agents: [], unread: "backend_transport_unavailable" }) });
    expect(refused.message).toContain("Dure can't tell whether this command runs inside an agent (backend_transport_unavailable)");
  });

  it("holds for dure runtime switch before it asks for a backend", async () => {
    const resolveBackend = vi.fn(async () => ({ error: new Error("none") }));
    const command = { args: ["switch", "agent-1", "terminal"], account: "work", credentialGeneration: "generation-1",
      expectedRevision: 1, resolveBackend };
    const agent = { environment: { DURE_AGENT_ID: "agent-hurried" } };
    expect(await collectAgentRuntimeCommand({ ...command, ...agent, shareConversations: true }))
      .toMatchObject({ ok: false, error: { code: "person_agreement_required" } });
    expect(resolveBackend).not.toHaveBeenCalled();
    // Without the flag the agent's own switch goes on, and so does a person's with it.
    await collectAgentRuntimeCommand({ ...command, ...agent });
    await collectAgentRuntimeCommand({ ...command, environment: {}, shareConversations: true });
    expect(resolveBackend).toHaveBeenCalledTimes(2);
  });
});
