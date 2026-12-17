// The person's read marks (#2056) between this window and each Agent's
// backend, which owns them. The window's attention store holds the marks
// it reads (`readMarks`), and its acknowledgements raise them there; this
// sync is the one writer that tells the backend, and the one reader that
// brings the backend's marks in: once per Agent, again for each Agent the
// backend announces a raised mark for, and for every Agent of a backend
// whose announcements may have been missed. The catalog carries what the
// main window holds to the phone.
//
// A mark only rises, so a write is safe to repeat and to race another
// window's. A backend that predates read marks is asked nothing more this
// app session; its Agents' marks stay unknown, and the phone goes by its
// own record for them.
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentManagerBackendProfileId } from "@/lib/agents/agentManagerLinkSync";
import {
	type AgentReadMarks,
	unconfirmedReadMarks,
	withReadMarks,
	withReadThrough,
} from "@/lib/agents/agentReadMarks";
import { installBackendProfileFeedWatch } from "@/lib/agents/backendProfileFeedWatch";
import {
	AGENT_READ_BATCH,
	type AgentReadMarkV1,
	agentReadRefused,
	agentReadUnsupported,
	markAgentRead,
	readAgentReadMarks,
	subscribeDureAgentReadChanges,
} from "@/lib/ipc/dureAgentRead";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** How often the reads and writes that failed are tried again. */
const READ_MARK_RETRY_MS = 60_000;

/** What a backend's read feed tells this sync: these Agents' marks rose,
 * or (no Agents) any may have. */
export type AgentReadChangeListener = (
	profileId: string,
	agentIds?: readonly string[],
) => void;

export interface AgentReadMarkSyncDependencies {
	readAgents(): readonly Agent[];
	/** Called when the Agent list changes. */
	subscribeAgents(listener: () => void): () => void;
	/** The marks this window holds, its acknowledgements included. */
	readMarks(): Readonly<Record<string, AgentReadMarks>>;
	/** Called when the marks this window holds change. */
	subscribeMarks(listener: () => void): () => void;
	/** Each of these Agents' marks as their backend holds them. */
	publish(reported: ReadonlyMap<string, AgentReadMarks>): void;
	/** These Agents' backend keeps no marks. */
	forget(agentIds: readonly string[]): void;
	read(
		profileId: string,
		agentIds: readonly string[],
	): Promise<ReadonlyMap<string, AgentReadMarks>>;
	write(profileId: string, mark: AgentReadMarkV1): Promise<AgentReadMarkV1>;
	/** Follows each backend's read feed; returns the stop. */
	watch(listener: AgentReadChangeListener): () => void;
	setInterval(
		listener: () => void,
		intervalMs: number,
	): ReturnType<typeof setInterval>;
	clearInterval(timer: ReturnType<typeof setInterval>): void;
}

function profilesOf(agents: readonly Agent[]): Set<string> {
	const profiles = new Set<string>();
	for (const agent of agents) {
		const profileId = agentManagerBackendProfileId(agent);
		if (profileId) profiles.add(profileId);
	}
	return profiles;
}

function watchReadChanges(listener: AgentReadChangeListener) {
	// Profiles whose feed ended: raised marks may have been missed until it
	// reopens.
	const gaps = new Set<string>();
	return installBackendProfileFeedWatch({
		profiles: (state) => profilesOf(state.agents),
		subscribe: subscribeDureAgentReadChanges,
		apply: (profileId, event) =>
			listener(profileId, event.kind === "changed" ? event.agentIds : undefined),
		opened: (profileId) => {
			if (gaps.delete(profileId)) listener(profileId);
		},
		withdraw: (profileId) => gaps.add(profileId),
	});
}

const defaultDependencies: AgentReadMarkSyncDependencies = {
	readAgents: () => useStore.getState().agents,
	subscribeAgents: (listener) =>
		useStore.subscribe((state, previous) => {
			if (state.agents !== previous.agents) listener();
		}),
	readMarks: () => useAgentAttention.getState().readMarks,
	subscribeMarks: (listener) =>
		useAgentAttention.subscribe((state, previous) => {
			if (state.readMarks !== previous.readMarks) listener();
		}),
	publish: (reported) => useAgentAttention.getState().setReadMarks(reported),
	forget: (agentIds) => useAgentAttention.getState().forgetReadMarks(agentIds),
	read: (profileId, agentIds) => readAgentReadMarks(profileId, agentIds),
	write: (profileId, mark) => markAgentRead(profileId, mark),
	watch: watchReadChanges,
	setInterval: (listener, intervalMs) => setInterval(listener, intervalMs),
	clearInterval: (timer) => clearInterval(timer),
};

function agentKey(profileId: string, agentId: string): string {
	return `${profileId}\u0000${agentId}`;
}

/** Keeps this window's read marks and each Agent's backend in step. Install
 * it in every window: each acknowledges what it shows. */
export function installAgentReadMarkSync(
	deps: AgentReadMarkSyncDependencies = defaultDependencies,
): () => void {
	let disposed = false;
	/** Each Agent's marks as its backend last said it holds them, by agent
	 * key: by a read or a write's answer, whichever reads further. */
	const confirmed = new Map<string, AgentReadMarks>();
	/** The Agents whose marks were read since their backend last announced
	 * a raised one. */
	const answered = new Set<string>();
	const unsupported = new Set<string>();
	/** Agents whose backend refused a mark: it does not know them. */
	const refused = new Set<string>();
	/** Profiles being read now, and those to read again after. */
	const reading = new Set<string>();
	const readAgain = new Set<string>();
	/** Marks being written now, by agent key and count. */
	const writing = new Set<string>();

	/** The Agents a backend keeps the marks of, by that backend. */
	const byProfile = () => {
		const agents = new Map<string, string[]>();
		for (const agent of deps.readAgents()) {
			const profileId = agentManagerBackendProfileId(agent);
			if (!profileId || unsupported.has(profileId)) continue;
			const ids = agents.get(profileId);
			if (ids) ids.push(agent.id);
			else agents.set(profileId, [agent.id]);
		}
		return agents;
	};

	const giveUp = (profileId: string, agentIds: readonly string[]) => {
		unsupported.add(profileId);
		deps.forget(agentIds);
	};

	/** `held` as what `key`'s backend holds, never lowering what it said
	 * before. */
	const confirm = (key: string, held: AgentReadMarks) => {
		const merged = withReadMarks(confirmed.get(key), held);
		if (merged) confirmed.set(key, merged);
	};

	/** Reads every Agent of `profileId` that has no answer yet. */
	const read = async (profileId: string) => {
		if (reading.has(profileId)) {
			readAgain.add(profileId);
			return;
		}
		reading.add(profileId);
		try {
			const agentIds = (byProfile().get(profileId) ?? []).filter(
				(agentId) => !answered.has(agentKey(profileId, agentId)),
			);
			for (
				let offset = 0;
				offset < agentIds.length && !disposed;
				offset += AGENT_READ_BATCH
			) {
				const batch = agentIds.slice(offset, offset + AGENT_READ_BATCH);
				let marks: ReadonlyMap<string, AgentReadMarks>;
				try {
					marks = await deps.read(profileId, batch);
				} catch (error) {
					// Any other failure is asked again at the next retry.
					if (agentReadUnsupported(error)) giveUp(profileId, agentIds);
					return;
				}
				if (disposed) return;
				for (const [agentId, held] of marks) {
					const key = agentKey(profileId, agentId);
					answered.add(key);
					confirm(key, held);
				}
				deps.publish(marks);
			}
		} finally {
			reading.delete(profileId);
			if (readAgain.delete(profileId) && !disposed) void read(profileId);
		}
		flush();
	};

	const readAll = () => {
		for (const profileId of byProfile().keys()) void read(profileId);
	};

	/** Tells each Agent's backend the marks this window raised past what it
	 * holds, one count at a time. */
	const flush = () => {
		if (disposed) return;
		const local = deps.readMarks();
		for (const [profileId, agentIds] of byProfile()) {
			for (const agentId of agentIds) {
				const key = agentKey(profileId, agentId);
				if (refused.has(key)) continue;
				for (const [terminalEpoch, readThrough] of unconfirmedReadMarks(
					local[agentId],
					confirmed.get(key),
				)) {
					void write(profileId, { agentId, terminalEpoch, readThrough });
				}
			}
		}
	};

	const write = async (profileId: string, mark: AgentReadMarkV1) => {
		const key = agentKey(profileId, mark.agentId);
		const inFlight = `${key}\u0000${mark.terminalEpoch}`;
		if (writing.has(inFlight)) return;
		writing.add(inFlight);
		try {
			const stored = await deps.write(profileId, mark);
			if (disposed) return;
			// The backend holds a mark to the turns the Agent finished, so it
			// may hold less than was asked: this mark is told either way.
			confirm(key, { [mark.terminalEpoch]: mark.readThrough });
			const held = withReadThrough(
				undefined,
				stored.terminalEpoch,
				stored.readThrough,
			);
			// Another window may have read further; this one shows it too.
			if (held && answered.has(key) && stored.readThrough > mark.readThrough) {
				deps.publish(new Map([[mark.agentId, held]]));
			}
		} catch (error) {
			// Any other failure is written again at the next retry.
			if (agentReadUnsupported(error)) giveUp(profileId, [mark.agentId]);
			else if (agentReadRefused(error)) refused.add(key);
			return;
		} finally {
			writing.delete(inFlight);
		}
		// The mark may have risen again while this one was on its way.
		flush();
	};

	/** A backend announced raised marks: its answers about them, or about
	 * every Agent it keeps, are read again. */
	const changed: AgentReadChangeListener = (profileId, agentIds) => {
		const named = agentIds && new Set(agentIds);
		for (const agent of deps.readAgents()) {
			if (!named || named.has(agent.id)) {
				answered.delete(agentKey(profileId, agent.id));
			}
		}
		void read(profileId);
	};

	const unsubscribeAgents = deps.subscribeAgents(() => {
		readAll();
		flush();
	});
	const unsubscribeMarks = deps.subscribeMarks(flush);
	const stopWatching = deps.watch(changed);
	const timer = deps.setInterval(() => {
		readAll();
		flush();
	}, READ_MARK_RETRY_MS);
	readAll();

	return () => {
		if (disposed) return;
		disposed = true;
		unsubscribeAgents();
		unsubscribeMarks();
		stopWatching();
		deps.clearInterval(timer);
	};
}
