// Each Agent's manager link, as its backend owns it (#1054, #1288): the
// parent its Run recorded, and where a person put it (Move under, `dure runs
// parent`). This client copies both onto the Agent record, and the relation
// forest reads the copy. The main window asks each backend once per app
// session about the Agents it runs, and again about the Agents the backend
// announces a new choice for, so a choice made from the CLI or while the app
// was closed reaches the Work view. Nothing here reads names or messages,
// and an Agent its backend records nothing for stays as it is.
//
// An Agent on a remote backend that an agent of this computer started there
// (#1799) has that agent as its Run parent by this computer's own record
// (`client_link.runs`), never by the remote's word: it is read with every ask
// of that backend and recorded first, so the Work view keeps the Run under
// its parent also while that backend can't be reached, and it stands over
// any parent the remote reports. An Agent counts as answered only once that
// record was read too.
//
// A choice this client recorded before backends kept them is handed to the
// backend once, the first time it answers that it has none; a choice the
// backend refuses (it no longer knows the Agent or its manager, or the
// choice would close a loop) is dropped here too.
import type { AgentRunParentV1 } from "@/lib/agents/agentRunParent";
import { managedBackendProfileId } from "@/lib/agents/agentRuntimeProfileSwitch";
import { installBackendProfileFeedWatch } from "@/lib/agents/backendProfileFeedWatch";
import type { AgentManagerChoiceV1 } from "@/lib/agents/relations/agentManagerChoice";
import {
	type AgentManagerLinkV1,
	withoutAgentManagerChoices,
	withReportedAgentManagerLinks,
} from "@/lib/agents/relations/agentManagerLink";
import {
	AGENT_MANAGER_BATCH,
	type AgentManagerLinksReadV1,
	chooseAgentManager,
	readAgentManagerLinks,
	subscribeDureAgentManagerChanges,
} from "@/lib/ipc/dureAgentManager";
import { agentRunParentsUnsupported } from "@/lib/ipc/dureAgentRunParents";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import {
	clientLinkRunsUnsupported,
	type RecordedRunV1,
	readRecordedRuns,
} from "@/lib/ipc/dureClientLinkRuns";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** How often the backstop retries the Agents whose read failed. */
const RETRY_TICK_MS = 60_000;
/** An Agent's first retry waits one tick; each failure after doubles that,
 * up to this. */
const RETRY_MAX_MS = 16 * RETRY_TICK_MS;

/** What a backend's manager change feed tells this sync: these Agents'
 * choice changed, or (no Agents) any may have. */
export type AgentManagerChangeListener = (
	profileId: string,
	agentIds?: readonly string[],
) => void;

export interface AgentManagerLinkSyncDependencies {
	readAgents(): readonly Agent[];
	/** Called when the Agent list changes. */
	subscribe(listener: () => void): () => void;
	read(
		backendProfileId: string,
		agentIds: readonly string[],
	): Promise<AgentManagerLinksReadV1>;
	/** The Runs this computer recorded starting on remote backends whose
	 * child is one of these Agents. */
	readRecordedRuns(
		agentIds: readonly string[],
	): Promise<readonly RecordedRunV1[]>;
	record(reported: ReadonlyMap<string, AgentManagerLinkV1>): void;
	/** Hands choices this client recorded to their backend. */
	choose(
		backendProfileId: string,
		agentIds: readonly string[],
		choice: AgentManagerChoiceV1,
	): Promise<void>;
	/** Drops the choices their backend refused to hold. */
	forget(agentIds: ReadonlySet<string>): void;
	/** Follows each backend's manager changes; returns the stop. */
	watch(listener: AgentManagerChangeListener): () => void;
	now(): number;
	setInterval(
		listener: () => void,
		intervalMs: number,
	): ReturnType<typeof setInterval>;
	clearInterval(timer: ReturnType<typeof setInterval>): void;
}

/** The backend that keeps an Agent's manager link: the one its runtime runs
 * on. An Agent no backend runs has none. */
export function agentManagerBackendProfileId(agent: Agent): string | undefined {
	const profile = agent.interactionProfile;
	return profile?.kind === "structured_protocol"
		? profile.backendProfileId
		: managedBackendProfileId(agent);
}

function profilesOf(agents: readonly Agent[]): Set<string> {
	const profiles = new Set<string>();
	for (const agent of agents) {
		const profileId = agentManagerBackendProfileId(agent);
		if (profileId) profiles.add(profileId);
	}
	return profiles;
}

function watchManagerChanges(listener: AgentManagerChangeListener) {
	// Profiles whose feed ended: changes may have been missed until it reopens.
	const gaps = new Set<string>();
	return installBackendProfileFeedWatch({
		profiles: (state) => profilesOf(state.agents),
		subscribe: subscribeDureAgentManagerChanges,
		apply: (profileId, event) =>
			listener(
				profileId,
				event.kind === "changed" ? event.agentIds : undefined,
			),
		opened: (profileId) => {
			if (gaps.delete(profileId)) listener(profileId);
		},
		withdraw: (profileId) => gaps.add(profileId),
	});
}

const defaultDependencies: AgentManagerLinkSyncDependencies = {
	readAgents: () => useStore.getState().agents,
	subscribe: (listener) =>
		useStore.subscribe((state, previous) => {
			if (state.agents !== previous.agents) listener();
		}),
	read: (backendProfileId, agentIds) =>
		readAgentManagerLinks(backendProfileId, agentIds),
	readRecordedRuns: (agentIds) => readRecordedRuns(agentIds),
	record: (reported) =>
		useStore.setState((state) => {
			const agents = withReportedAgentManagerLinks(state.agents, reported);
			return agents === state.agents ? state : { agents: [...agents] };
		}),
	choose: (backendProfileId, agentIds, choice) =>
		chooseAgentManager(backendProfileId, agentIds, choice),
	forget: (agentIds) =>
		useStore.setState((state) => {
			const agents = withoutAgentManagerChoices(state.agents, agentIds);
			return agents === state.agents ? state : { agents: [...agents] };
		}),
	watch: watchManagerChanges,
	now: () => Date.now(),
	setInterval: (listener, intervalMs) => setInterval(listener, intervalMs),
	clearInterval: (timer) => clearInterval(timer),
};

/** Releases a hold: with each Agent's earlier choice when its backend
 * refused the move, with nothing when it recorded it. */
export type AgentManagerChoiceRelease = (
	refused?: ReadonlyMap<string, AgentManagerChoiceV1 | undefined>,
) => void;

/** The installed sync's hold on moves in flight; none in a window that runs
 * no sync. */
let holdChoices:
	| ((
			profileId: string,
			agentIds: readonly string[],
			choice: AgentManagerChoiceV1,
	  ) => AgentManagerChoiceRelease)
	| undefined;

/** Tells the installed sync, before this window shows a move, which choice it
 * asked these Agents' backend to record, so neither the answers it holds nor
 * a read already on its way puts them back while the backend decides. */
export function holdAgentManagerChoices(
	profileId: string,
	agentIds: readonly string[],
	choice: AgentManagerChoiceV1,
): AgentManagerChoiceRelease {
	return holdChoices?.(profileId, agentIds, choice) ?? (() => undefined);
}

function withChoice(
	link: AgentManagerLinkV1 | undefined,
	managerChoice: AgentManagerChoiceV1 | undefined,
): AgentManagerLinkV1 | undefined {
	const { managerChoice: _replaced, ...facts } = link ?? {};
	const next = managerChoice ? { ...facts, managerChoice } : facts;
	return Object.keys(next).length > 0 ? next : undefined;
}

function answerKey(profileId: string, agentId: string): string {
	return `${profileId}\u0000${agentId}`;
}

/** The backend refused the request itself, so asking again only fails the
 * same way. */
function refused(error: unknown): boolean {
	return (
		error instanceof DureBackendRequestError &&
		error.failure.kind === "operation" &&
		error.failure.disposition === "terminal"
	);
}

/** An Agent whose read failed, and when it may be asked again. */
interface Failure {
	readonly attempts: number;
	readonly dueAt: number;
}

/** Records each Agent's manager link from its backend. A new Agent is asked
 * as soon as the list changes, and an Agent its backend announces a change
 * for is asked again; one whose read failed waits for the backstop, with
 * backoff, so a failing backend is not asked again on every list change. An
 * answer stays held for the app session: when a later write of the Agent
 * list drops it, as a rehydration from storage written before the answer
 * can, it is recorded again without asking. */
export function installAgentManagerLinkSync(
	deps: AgentManagerLinkSyncDependencies = defaultDependencies,
): () => void {
	let disposed = false;
	let syncing = false;
	let again = false;
	let retryAgain = false;
	/** Each answered Agent's link, undefined when its backend records none. */
	const answered = new Map<string, AgentManagerLinkV1 | undefined>();
	const failed = new Map<string, Failure>();
	const unsupported = new Set<string>();
	/** This computer's backend records no Runs on remote backends. */
	let recordsUnsupported = false;
	/** Each Agent's Run parent as this computer recorded starting it on a
	 * remote backend, by answer key. */
	const recorded = new Map<string, AgentRunParentV1>();
	/** `link` with this computer's recorded parent over the remote's. */
	const withRecorded = (key: string, link: AgentManagerLinkV1 | undefined) => {
		const runParent = recorded.get(key);
		return runParent ? { ...link, runParent } : link;
	};
	/** Agents whose choice this client already handed to their backend. */
	const handedOver = new Set<string>();
	/** Each Agent's choice a move from this window is waiting on its backend
	 * for; every answer about it carries this choice until then. */
	const held = new Map<string, AgentManagerChoiceV1>();
	const withHeld = (key: string, link: AgentManagerLinkV1 | undefined) => {
		const choice = held.get(key);
		return choice ? withChoice(link, choice) : link;
	};

	const fail = (key: string) => {
		const attempts = (failed.get(key)?.attempts ?? 0) + 1;
		const wait = Math.min(RETRY_TICK_MS * 2 ** (attempts - 1), RETRY_MAX_MS);
		failed.set(key, { attempts, dueAt: deps.now() + wait });
	};

	/** The Agents to ask now, by the backend to ask. */
	const pending = (retryDue: boolean) => {
		const now = deps.now();
		const byBackend = new Map<string, string[]>();
		for (const agent of deps.readAgents()) {
			const profileId = agentManagerBackendProfileId(agent);
			if (!profileId || unsupported.has(profileId)) continue;
			const key = answerKey(profileId, agent.id);
			const failure = failed.get(key);
			if (
				answered.has(key) ||
				(failure && !(retryDue && failure.dueAt <= now))
			) {
				continue;
			}
			const ids = byBackend.get(profileId);
			if (ids) ids.push(agent.id);
			else byBackend.set(profileId, [agent.id]);
		}
		return byBackend;
	};

	/** Hands each choice this client recorded, which its backend just said
	 * it has none of, to that backend, once per app session. */
	const handOver = async (profileId: string, agentIds: readonly string[]) => {
		const byChoice = new Map<
			string,
			{ choice: AgentManagerChoiceV1; agentIds: string[] }
		>();
		const asked = new Set(agentIds);
		for (const agent of deps.readAgents()) {
			const key = answerKey(profileId, agent.id);
			if (!asked.has(agent.id) || !agent.managerChoice || handedOver.has(key))
				continue;
			handedOver.add(key);
			const choiceKey = JSON.stringify(agent.managerChoice);
			const group = byChoice.get(choiceKey);
			if (group) group.agentIds.push(agent.id);
			else
				byChoice.set(choiceKey, {
					choice: agent.managerChoice,
					agentIds: [agent.id],
				});
		}
		for (const { choice, agentIds: group } of byChoice.values()) {
			try {
				await deps.choose(profileId, group, choice);
			} catch (error) {
				// A refused choice never shows here again; any other failure
				// is handed over again next app session.
				if (refused(error) && !disposed) deps.forget(new Set(group));
			}
		}
	};

	/** Reads, and records as their Run parent, the agent of this computer
	 * that started each of these Agents on the remote backend `profileId`
	 * reaches, as this computer recorded it. False when the read failed for
	 * now: those Agents are asked again. */
	const recordRecordedRuns = async (
		profileId: string,
		agentIds: readonly string[],
	): Promise<boolean> => {
		if (recordsUnsupported || profileId === "local") return true;
		let runs: readonly RecordedRunV1[];
		try {
			runs = await deps.readRecordedRuns(agentIds);
		} catch (error) {
			if (!clientLinkRunsUnsupported(error)) return false;
			recordsUnsupported = true;
			return true;
		}
		if (disposed) return true;
		const links = new Map<string, AgentManagerLinkV1>();
		for (const run of runs) {
			if (run.profileId !== profileId) continue;
			const runParent = { agentId: run.parentAgentId };
			recorded.set(answerKey(profileId, run.childAgentId), runParent);
			links.set(run.childAgentId, { runParent });
		}
		if (links.size > 0) deps.record(links);
		return true;
	};

	const ask = async (profileId: string, agentIds: readonly string[]) => {
		for (
			let offset = 0;
			offset < agentIds.length && !disposed;
			offset += AGENT_MANAGER_BATCH
		) {
			const batch = agentIds.slice(offset, offset + AGENT_MANAGER_BATCH);
			const recordsRead = await recordRecordedRuns(profileId, batch);
			if (disposed) return;
			let read: AgentManagerLinksReadV1;
			try {
				read = await deps.read(profileId, batch);
			} catch (error) {
				// A backend that predates even the Run parent read is not asked
				// again this app session; any other failure waits for its retry,
				// and the next batch is still asked.
				if (agentRunParentsUnsupported(error)) {
					unsupported.add(profileId);
					return;
				}
				for (const agentId of batch) fail(answerKey(profileId, agentId));
				continue;
			}
			if (disposed) return;
			const links = new Map<string, AgentManagerLinkV1>();
			for (const [agentId, link] of read.links) {
				const key = answerKey(profileId, agentId);
				const current = withRecorded(key, withHeld(key, link));
				if (current) links.set(agentId, current);
			}
			deps.record(links);
			const unchosen: string[] = [];
			for (const agentId of batch) {
				const key = answerKey(profileId, agentId);
				if (read.unread.has(agentId) || !recordsRead) {
					fail(key);
					continue;
				}
				answered.set(
					key,
					withRecorded(key, withHeld(key, read.links.get(agentId))),
				);
				failed.delete(key);
				if (
					read.choices &&
					!held.has(key) &&
					!read.links.get(agentId)?.managerChoice
				) {
					unchosen.push(agentId);
				}
			}
			if (unchosen.length > 0) await handOver(profileId, unchosen);
		}
	};

	/** Answers the Agent list no longer records, recorded again; a move in
	 * flight is the answer it holds. */
	const restore = () => {
		const agents = deps.readAgents();
		const lost = new Map<string, AgentManagerLinkV1>();
		for (const agent of agents) {
			const profileId = agentManagerBackendProfileId(agent);
			if (!profileId) continue;
			const link = answered.get(answerKey(profileId, agent.id));
			if (link) lost.set(agent.id, link);
		}
		if (withReportedAgentManagerLinks(agents, lost) !== agents) {
			deps.record(lost);
		}
	};

	holdChoices = (profileId, agentIds, choice) => {
		const keys = agentIds.map((agentId) => answerKey(profileId, agentId));
		for (const key of keys) {
			held.set(key, choice);
			if (answered.has(key))
				answered.set(key, withChoice(answered.get(key), choice));
		}
		return (refused) => {
			keys.forEach((key, index) => {
				if (held.get(key) !== choice) return;
				held.delete(key);
				if (refused && answered.has(key)) {
					answered.set(
						key,
						withChoice(answered.get(key), refused.get(agentIds[index])),
					);
				}
			});
		};
	};
	const ownHold = holdChoices;

	const sync = async (retryDue: boolean) => {
		if (disposed) return;
		restore();
		if (syncing) {
			again = true;
			retryAgain ||= retryDue;
			return;
		}
		syncing = true;
		try {
			let retry = retryDue;
			do {
				again = false;
				retryAgain = false;
				await Promise.all(
					[...pending(retry)].map(([profileId, agentIds]) =>
						ask(profileId, agentIds),
					),
				);
				retry = retryAgain;
			} while (again && !disposed);
		} finally {
			syncing = false;
		}
	};

	/** A backend announced new choices: its answers about them, or about
	 * every Agent it runs, are asked again. */
	const changed: AgentManagerChangeListener = (profileId, agentIds) => {
		const named = agentIds && new Set(agentIds);
		for (const agent of deps.readAgents()) {
			if (named && !named.has(agent.id)) continue;
			const key = answerKey(profileId, agent.id);
			answered.delete(key);
			failed.delete(key);
		}
		void sync(false);
	};

	const unsubscribe = deps.subscribe(() => void sync(false));
	const stopWatching = deps.watch(changed);
	const timer = deps.setInterval(() => void sync(true), RETRY_TICK_MS);
	void sync(false);

	return () => {
		if (disposed) return;
		disposed = true;
		if (holdChoices === ownHold) holdChoices = undefined;
		unsubscribe();
		stopWatching();
		deps.clearInterval(timer);
	};
}
