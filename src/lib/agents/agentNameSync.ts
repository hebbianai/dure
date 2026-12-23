// An Agent's name (#1978) between this app and the Agent's backend, which keeps
// it for the CLI, servers, phones and other computers. The Agent's record says
// what the person sees and what the backend last said it holds
// (`Agent.nameHeld`). While the two differ there is something to tell the
// backend, so a name given while it was away goes out once it is back, also
// after a restart. Whatever writes a name here, a person's rename, a title quick
// dispatch made up or a conversation that moved, only writes the record.
//
// The names come with each Agent's manager link, on the same read and feed
// (agentManagerLinkSync.ts). A name this app kept from before backends held any
// goes out as an initial one, which counts where nobody named the Agent.
// Where a backend predates that, its Agents keep this app's names.
import { normalizeAgentDisplayName } from "@/lib/agents/agentDisplayName";
import { agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { t } from "@/lib/i18n";
import {
	DureBackendRequestError,
	dureBackendRefusedForGood,
} from "@/lib/ipc/dureBackend";
import { type AgentNameChangeV1, setAgentName } from "@/lib/ipc/dureAgentManager";
import { showErrorToast } from "@/lib/toast";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** How long a backend rests after a name could not be told to it. */
export const AGENT_NAME_RETRY_MS = 60_000;

/** The name somebody gave an Agent, as this app shows it and as its backend
 * holds it: null for none or the one it was started with, which this app keeps
 * apart (`Agent.nameSupplied`), and undefined until the backend said. */
interface AgentNaming {
	readonly shown: string | null;
	readonly held: string | null | undefined;
}

function agentNaming(agent: Agent): AgentNaming {
	return {
		shown: normalizeAgentDisplayName(agent.name, agent.displayName) ?? null,
		held:
			agent.nameHeld === undefined
				? undefined
				: (normalizeAgentDisplayName(agent.name, agent.nameHeld) ?? null),
	};
}

/** The Agent shows the title quick dispatch made up for it. */
function isMadeUp(agent: Agent): boolean {
	return (
		agent.displayName !== undefined && agent.displayName === agent.suggestedName
	);
}

/** The Agent shows a name from before this app knew its backend's `answer`: one
 * a person gave, or a made-up one where nobody else named the Agent. */
function isKeptName(agent: Agent, answer: string | null): boolean {
	const { shown, held } = agentNaming(agent);
	return (
		held === undefined &&
		shown !== null &&
		shown !== answer &&
		(!isMadeUp(agent) || answer === null || answer === agent.name)
	);
}

/** `agent` with what its backend holds, and shown so unless `keepShown`. */
function withHeldName(
	agent: Agent,
	held: string | null,
	keepShown: boolean,
): Agent {
	const known = {
		...agent,
		nameHeld: held,
		nameSupplied:
			held === agent.name ||
			(held === null && agent.nameHeld !== undefined
				? false
				: (agent.nameSupplied ?? false)),
	};
	return keepShown
		? known
		: {
				...known,
				displayName: normalizeAgentDisplayName(agent.name, held),
			};
}

/** An older backend, such as one put back to an earlier Dure, knows neither
 * how to take a name back nor an initial one, and changes nothing. */
function predatesChange(error: unknown): boolean {
	return (
		error instanceof DureBackendRequestError &&
		error.code === "backend_request_invalid"
	);
}

function updateAgents(update: (agent: Agent) => Agent): void {
	useStore.setState((state) => {
		const agents = state.agents.map(update);
		return agents.some((agent, index) => agent !== state.agents[index])
			? { agents }
			: state;
	});
}

export interface AgentNameSync {
	/** Before a backend is asked about these Agents: takes its answer. */
	ask(
		agentIds: readonly string[],
	): (
		names: ReadonlyMap<string, string | null>,
		scheduleNames?: ReadonlyMap<string, string>,
	) => void;
	stop(): void;
}

/** Keeps this app's names and each Agent's backend in step. One window does. */
export function installAgentNameSync(
	set: (
		profileId: string,
		change: AgentNameChangeV1,
	) => Promise<string | null> = setAgentName,
): AgentNameSync {
	let disposed = false;
	/** Agents whose name this app kept from before, until their backend took it. */
	const kept = new Set<string>();
	const sending = new Set<string>();
	/** Agents whose backend takes no name of them, until it is asked again. */
	const refused = new Set<string>();
	/** Backends that did not answer, until the next retry. */
	const resting = new Set<string>();

	const send = async (profileId: string, agent: Agent) => {
		const { shown, held } = agentNaming(agent);
		const madeUp = isMadeUp(agent);
		sending.add(agent.id);
		try {
			const answer = await set(profileId, {
				agentId: agent.id,
				name: shown,
				...(madeUp && { by: "agent" }),
				...((madeUp || kept.has(agent.id)) && { initial: true }),
			});
			if (disposed) return;
			kept.delete(agent.id);
			updateAgents((now) => {
				const naming = agentNaming(now);
				// Another window's answer came first: the feed has this one read.
				return now.id !== agent.id || naming.held !== held
					? now
					: withHeldName(now, answer, naming.shown !== shown);
			});
		} catch (error) {
			if (shown === null && predatesChange(error)) {
				// The name stands there, so it does here.
				updateAgents((now) =>
					now.id === agent.id && agentNaming(now).shown === null
						? { ...now, displayName: held ?? undefined }
						: now,
				);
				showErrorToast(t("agents.clearName.backendOutdated"));
			} else if (dureBackendRefusedForGood(error)) refused.add(agent.id);
			else resting.add(profileId);
		} finally {
			sending.delete(agent.id);
		}
		step();
	};

	/** Tells each backend the names it has yet to hear. */
	const step = () => {
		if (disposed) return;
		for (const agent of useStore.getState().agents) {
			const profileId = agentManagerBackendProfileId(agent);
			if (
				!profileId ||
				resting.has(profileId) ||
				refused.has(agent.id) ||
				sending.has(agent.id)
			) {
				continue;
			}
			const { shown, held } = agentNaming(agent);
			if (held === undefined ? kept.has(agent.id) : shown !== held) {
				void send(profileId, agent);
			}
		}
	};

	const unsubscribe = useStore.subscribe((state, previous) => {
		if (state.agents !== previous.agents) step();
	});
	const timer = setInterval(() => {
		resting.clear();
		step();
	}, AGENT_NAME_RETRY_MS);
	step();
	return {
		ask(agentIds) {
			const named = new Set(agentIds);
			const asked = new Map(
				useStore
					.getState()
					.agents.filter(({ id }) => named.has(id))
					.map((agent) => [agent.id, agentNaming(agent)]),
			);
			return (names, scheduleNames) => {
				if (disposed) return;
				for (const agent of useStore.getState().agents) {
					const before = asked.get(agent.id);
					const answer = names.get(agent.id);
					if (!before || answer === undefined) continue;
					refused.delete(agent.id);
					const { shown, held } = agentNaming(agent);
					const untouched = shown === before.shown && held === before.held;
					if (untouched && isKeptName(agent, answer)) kept.add(agent.id);
				}
				updateAgents((agent) => {
					const before = asked.get(agent.id);
					const answer = names.get(agent.id);
					const { shown, held } = agentNaming(agent);
					// An answer to what was told since is newer than this one.
					return !before ||
						answer === undefined ||
						held !== before.held ||
						agent.nameHeld === answer ||
						kept.has(agent.id)
						? agent
						: withHeldName(
								agent,
								answer,
								shown !== before.shown || (held !== undefined && shown !== held),
							);
				});
				// A schedule describes the Run, so it is no name to tell anybody.
				updateAgents((agent) => {
					const scheduleName = scheduleNames?.get(agent.id);
					return !names.has(agent.id) || agent.scheduleName === scheduleName
						? agent
						: { ...agent, scheduleName };
				});
				step();
			};
		},
		stop() {
			disposed = true;
			unsubscribe();
			clearInterval(timer);
		},
	};
}
