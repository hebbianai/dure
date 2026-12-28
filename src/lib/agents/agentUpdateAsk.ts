// What Update agents asks of an agent whose background work holds its restart
// (#2822): to end that work when it suits it, and, after the restart, to start
// it again, since nothing else wakes it. Both texts are read by agents, so
// they are English, and say first that they come from Dure.

/** What an agent was asked, kept over an app restart until it was told that
 * it restarted. */
export interface AgentUpdateAsk {
	/** The session it was asked in: one that runs another restarted since. */
	sessionId: string;
	/** The release it was asked to make way for. */
	version: string;
}

/** The asks that stand, by agent. */
export type AgentUpdateAsks = Readonly<Record<string, AgentUpdateAsk>>;

/** The message that asks an agent to end its background work. */
export function finishUpText(versions: {
	fromVersion: string;
	toVersion: string;
}): string {
	const { fromVersion, toVersion } = versions;
	return (
		`This message comes from Dure, not from a person. Dure ${toVersion} is installed, and you still run on ${fromVersion}. ` +
		`Dure restarts you on ${toVersion} in this conversation once you rest with no background work (shells, subagents, monitors or scheduled wakeups). ` +
		"When it suits your work, end that background work and rest. After the restart Dure tells you to start it again. " +
		"Work that can't stop now may keep running: nothing is stopped for you, and Dure doesn't ask again."
	);
}

const START_AGAIN =
	"Start again the background work you ended for the restart, if you still need it.";

/** The message to an agent that was asked, once it restarted: on `version`,
 * when the run restarted it and so knows. `left` is the backend's own words
 * for which processes of its earlier session were stopped and which run on. */
export function startAgainText(version?: string, left = ""): string {
	return `This message comes from Dure, not from a person. Dure restarted you${version ? ` on ${version}` : ""}, in this conversation. ${START_AGAIN}${left}`;
}

/** The message to an agent that was asked and can't be restarted. */
export function notRestartedText(): string {
	return `This message comes from Dure, not from a person. Dure couldn't restart you, so you go on as you are. ${START_AGAIN}`;
}

/** Whether `ask` is the one an agent gets for `toVersion` in the session it
 * runs: it is asked once per release. */
export function askedFor(
	ask: AgentUpdateAsk | undefined,
	agent: { sessionId: string; toVersion: string },
): boolean {
	return ask?.sessionId === agent.sessionId && ask.version === agent.toVersion;
}

/** The asks as stored, without entries of another shape; undefined when none
 * is left. */
export function normalizeAgentUpdateAsks(
	value: unknown,
): AgentUpdateAsks | undefined {
	if (!value || typeof value !== "object" || Array.isArray(value))
		return undefined;
	const asks = Object.entries(value).flatMap(([agentId, ask]) => {
		const { sessionId, version } = (ask ?? {}) as Record<string, unknown>;
		return typeof sessionId === "string" && typeof version === "string"
			? [[agentId, { sessionId, version }] as const]
			: [];
	});
	return asks.length === 0 ? undefined : Object.fromEntries(asks);
}
