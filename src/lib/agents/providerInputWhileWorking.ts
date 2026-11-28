import projection from "@/contracts/generated/providerInputWhileWorking.json";

const accepting: ReadonlySet<string> = new Set(projection.providers);

/** Whether a message may be sent to a terminal agent while it works: its
 * provider's own prompt takes typed input during a turn (queueing it or
 * steering the turn with it), as the execution adapter's reviewed table
 * declares, and its Host negotiates that prompt (a Host started before the
 * capability existed admits only a ready prompt). Both come from the
 * generated projection, never a second list. The Host still admits or
 * refuses each prompt; this only lets a composer offer Send during a turn.
 * It imports nothing else, so the phone's build can share it. */
export function agentAcceptsInputWhileWorking(
	provider: string,
	hostCapabilities: readonly string[] | undefined,
): boolean {
	return (
		accepting.has(provider) &&
		hostCapabilities?.includes(projection.hostCapability) === true
	);
}
