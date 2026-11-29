import projection from "@/contracts/generated/providerInputWhileWorking.json";

const accepting: ReadonlySet<string> = new Set(projection.providers);

/** Whether a terminal agent takes a message while it works:
 * - `accepted`: its provider's prompt takes typed input during a turn
 *   (queueing it or steering the turn with it) and its Host negotiates that
 *   prompt;
 * - `host_predates`: its provider's prompt would take it, but its Host
 *   started before the capability existed and admits only a ready prompt.
 *   Hosts outlive app updates, so this lasts until the agent is rehosted on
 *   the current build;
 * - `idle_only`: as far as is known it takes input only at an idle prompt:
 *   its provider's prompt takes none during a turn, or its Host's
 *   capabilities are not known yet. */
export type AgentInputWhileWorking = "accepted" | "host_predates" | "idle_only";

/** Both facts come from the generated projection, never a second list. The
 * Host still admits or refuses each prompt; this only lets a composer offer
 * Send during a turn, or say why it does not. The phone is told the same by
 * its computer's catalog (`prompt_while_working`), from the adapter table. */
export function agentInputWhileWorking(
	provider: string,
	hostCapabilities: readonly string[] | undefined,
): AgentInputWhileWorking {
	if (!accepting.has(provider) || hostCapabilities === undefined) {
		return "idle_only";
	}
	return hostCapabilities.includes(projection.hostCapability)
		? "accepted"
		: "host_predates";
}
