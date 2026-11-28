import providers from "@/contracts/generated/providerInputWhileWorking.json";

const accepting: ReadonlySet<string> = new Set(providers);

/** The Host capability that admits a prompt during a turn. A Host started
 * before it existed admits only a ready prompt. */
export const AGENT_PROMPT_WHILE_WORKING_CAPABILITY =
	"agent_prompt_while_working_v1";

/** Whether a message may be sent to a terminal agent while it works: its
 * provider's own prompt takes typed input during a turn (queueing it or
 * steering the turn with it), as the execution adapter's reviewed table
 * declares (generated, never a second list), and its Host negotiates that
 * prompt. The Host still admits or refuses each prompt; this only lets a
 * composer offer Send during a turn. It imports nothing else, so the
 * phone's build can share it. */
export function agentAcceptsInputWhileWorking(
	provider: string,
	hostCapabilities: readonly string[] | undefined,
): boolean {
	return (
		accepting.has(provider) &&
		hostCapabilities?.includes(AGENT_PROMPT_WHILE_WORKING_CAPABILITY) === true
	);
}
