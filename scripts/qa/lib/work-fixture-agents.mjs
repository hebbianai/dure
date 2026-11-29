import path from "node:path";

// Agents a Work view QA writes into its disposable HOME before the app
// starts, with what the app reads of them on its own: their recorded
// conversation and, for an ended one, a Host binding to a session the
// discovery root never had.

/** Claude keeps a project's transcripts under its working directory, with
 * every slash and dot spelled as a dash. */
export const claudeProject = (cwd) => cwd.replace(/[/.]/gu, "-");

/** Where Claude keeps `agent`'s conversation under `home`. */
export const claudeTranscriptPath = (home, agent) =>
  path.join(home, ".claude", "projects", claudeProject(agent.worktreePath), `${agent.conversationId}.jsonl`);

/** A local terminal agent in the QA project. */
export function fixtureAgent(home, id, title, provider, patch = {}) {
  return {
    id,
    name: id,
    displayName: title,
    provider,
    projectId: "qa-project",
    worktreePath: path.join(home, "work", id),
    branch: id,
    sessionId: `qa-session-${id}`,
    sessionKind: "pty",
    conversationId: `qa-conversation-${id}`,
    ...patch,
  };
}

/** A Host binding, with its published generation, to a session this
 * discovery root never had: the main window's observer meets a real
 * not-found, the census agrees, and the agent reads Exited the way an agent
 * whose session the hygiene GC removed does. `identity` records the
 * conversation its Host projected; without it, the agent's own recorded id
 * is all that names it. */
export function endedAgent(home, id, title, provider, { identity = true, ...patch } = {}) {
  const seeded = fixtureAgent(home, id, title, provider, patch);
  const generation = {
    runnerPrincipal: "qa-principal",
    runnerInstance: "qa-runner",
    channelEpoch: "7",
    hostInstanceId: "qa-host",
    terminalEpoch: `qa-terminal-${id}`,
  };
  const session = { sessionId: seeded.sessionId, workspaceId: "qa-work-workspace" };
  return {
    ...seeded,
    started: true,
    runtimeBinding: {
      schemaVersion: 1,
      runtime: "hmux_managed_v1",
      source: "local",
      hostId: "local",
      ...session,
      createIdempotencyKey: `qa-create-${id}`,
      stopFence: generation,
      ...(identity
        ? {
            conversationIdentity: {
              schemaVersion: 1,
              ...session,
              revision: "1",
              observedThroughOutputSeq: "1",
              source: "provider_event",
              providerId: provider,
              conversationId: seeded.conversationId,
              ...generation,
            },
          }
        : {}),
    },
  };
}
