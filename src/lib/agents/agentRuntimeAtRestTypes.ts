import type { RuntimeAtRest } from "../../../cli/lib/contracts/agent-runtime.mjs";

/** The change an agent's backend keeps for the agent's rest, or the one that
 * ended without applying (#3902): only what the person changed, and its
 * cause once it ended. */
export type AgentRuntimeAtRestV1 = RuntimeAtRest;
