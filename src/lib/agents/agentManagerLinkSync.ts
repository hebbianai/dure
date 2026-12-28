// Each Agent's manager link, as its backend owns it (#1054, #1288): the
// parent its Run recorded, and where a person put it (Move under, `dure runs
// parent`). This client copies both onto the Agent record, and the relation
// forest reads the copy. The main window asks each backend once per app
// session about the Agents it runs, and again about the Agents the backend
// announces a new choice for, so a choice made from the CLI or while the app
// was closed reaches the Work view. The same answers say what each Agent is
// called, which `agentNameSync.ts` takes.
//
// Which agent of this computer an Agent on a server is under, by a Run it
// started there (#1799) or a person's choice (#2823), only this computer's
// backend knows. So it is asked about those Agents beside the server, and the
// two answers make one link (serverAgentManagerLink): an Agent stays in its
// place also while its server can't be reached, and nothing a server says
// moves it.
import { agentManagerBackendProfileId, noticeProfiles } from "@/lib/agents/agentBackendProfile";
import type { AgentChangeListener } from "@/lib/agents/agentChangeWatch";
import type { RuntimeChanges } from "@/lib/agents/agentRuntimeChangeWatch";
import { installBackendProfileFeedWatch } from "@/lib/agents/backendProfileFeedWatch";
import {
	type AgentNameSync,
	installAgentNameSync,
} from "@/lib/agents/agentNameSync";
import type { AgentManagerChoiceV1 } from "@/lib/agents/relations/agentManagerChoice";
import {
	type AgentManagerLinkV1,
	serverAgentManagerLink,
	withManagerChoice,
	withReportedAgentManagerLinks,
} from "@/lib/agents/relations/agentManagerLink";
import {
	AGENT_MANAGER_BATCH,
	type AgentManagerLinksReadV1,
	type AgentManagerSource,
	agentManagerSourceHere,
	agentManagerSources,
	agentManagerUnsupported,
	readAgentManagerLinks,
	subscribeDureAgentManagerChanges,
} from "@/lib/ipc/dureAgentManager";
import { backendProfileDeclares, sshHostOfProfile } from "@/lib/ipc/dureBackendProfiles";
import { unlistedChildrenOf } from "@/lib/agents/relations/agentRelationFacts";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { agentKey } from "@/lib/work/conversationList";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** How often the backstop retries the Agents whose read failed. */
const RETRY_TICK_MS = 60_000;
/** An Agent's first retry waits one tick; each failure after doubles that,
 * up to this. */
const RETRY_MAX_MS = 16 * RETRY_TICK_MS;

export type NamedChild = { profile: string; lead: string; change?: number };
export type NamedChildren = (named: ReadonlyMap<string, NamedChild>) => void;

export interface AgentManagerLinkSyncDependencies {
	/** Missing children of listed agents, by child ID and backend. */
	children?: NamedChildren;
	followRuntime?: (tell: RuntimeChanges) => void;
	readAgents(): readonly Agent[];
	/** Called when the Agent list changes. */
	subscribe(listener: () => void): () => void;
	read(
		source: AgentManagerSource,
		agentIds: readonly string[],
	): Promise<AgentManagerLinksReadV1>;
	record(reported: ReadonlyMap<string, AgentManagerLinkV1>): void;
	names: Pick<AgentNameSync, "ask">;
	/** Follows each backend's manager changes; returns the stop. */
	watch(listener: AgentChangeListener): () => void;
	now(): number;
	setInterval(
		listener: () => void,
		intervalMs: number,
	): ReturnType<typeof setInterval>;
	clearInterval(timer: ReturnType<typeof setInterval>): void;
}

const storeDependencies: Omit<AgentManagerLinkSyncDependencies, "names"> = {
	readAgents: () => useStore.getState().agents,
	subscribe: (listener) =>
		useStore.subscribe((state, previous) => {
			if (state.agents !== previous.agents) listener();
		}),
	read: (source, agentIds) => readAgentManagerLinks(source, agentIds),
	record: (reported) =>
		useStore.setState((state) => {
			const agents = withReportedAgentManagerLinks(state.agents, reported);
			return agents === state.agents ? state : { agents: [...agents] };
		}),
	watch: (listener) => {
		// Include configured SSH backends that support manager links beside
		// those Work already knows, so a child Run started on a server with no
		// listed agent or conversation here yet is still discovered under its
		// lead (#5008).
		const work = directConversations();
		// A first batch can arrive before subscribe resolves.
		const received = new Set<string>();
		return installBackendProfileFeedWatch({
			profiles: (state) => {
				const profiles = noticeProfiles(state, work.getState().sources);
				const { profiles: catalog, backends } = useBackendCompatibilityStore.getState();
				const gone = new Set(
					backends.filter((backend) => backend.kind === "gone").map((backend) => backend.profileId),
				);
				for (const profile of catalog) {
					if (
						profile.kind === "ssh" &&
						!gone.has(profile.id) &&
						backendProfileDeclares(profile.id, catalog, "agent_manager.v1") &&
						sshHostOfProfile(profile, catalog, state.sshHosts) !== undefined
					) {
						profiles.add(profile.id);
					}
				}
				return profiles;
			},
			onProfilesChanged: (reconcile) => {
				const stopWork = work.subscribe(reconcile);
				const stopCatalog = useBackendCompatibilityStore.subscribe(
					(state, previous) => {
						if (state.profiles !== previous.profiles || state.backends !== previous.backends) reconcile();
					},
				);
				const stopHosts = useStore.subscribe((state, previous) => {
					if (state.sshHosts !== previous.sshHosts) reconcile();
				});
				return () => {
					stopWork();
					stopCatalog();
					stopHosts();
				};
			},
			subscribe: subscribeDureAgentManagerChanges,
			apply: (profile, event) => {
				if (!received.has(profile) || event.kind === "resync") listener(profile);
				received.add(profile);
				if (event.kind === "changed") listener(profile, event.agentIds);
			},
			opened: (profile) => {
				if (!received.has(profile)) listener(profile);
				received.add(profile);
			},
			withdraw: (profile) => received.delete(profile),
		});
	},
	now: () => Date.now(),
	setInterval: (listener, intervalMs) => setInterval(listener, intervalMs),
	clearInterval: (timer) => clearInterval(timer),
};

/** Holds a move over every answer about these Agents. Its release, once the
 * backends recorded or refused the move, has them asked what they keep now. */
type HoldAgentManagerChoices = (
	agentIds: readonly string[],
	choice: AgentManagerChoiceV1,
) => () => void;

/** The installed sync's hold on moves in flight; none in a window that runs
 * no sync. */
let holdChoices: HoldAgentManagerChoices | undefined;

/** Tells the installed sync, before this window shows a move, which choice it
 * asked to have recorded of these Agents, so neither the answers it holds nor
 * a read already on its way puts them back meanwhile. */
export const holdAgentManagerChoices: HoldAgentManagerChoices = (...move) =>
	holdChoices?.(...move) ?? (() => undefined);

function sourceKey({ profileId, serverProfileId }: AgentManagerSource): string {
	return serverProfileId ? `${profileId}\u0000${serverProfileId}` : profileId;
}

function answerKey(source: AgentManagerSource, agentId: string): string {
	return `${sourceKey(source)}\u0000${agentId}`;
}

/** An Agent whose read failed, and when it may be asked again. */
interface Failure {
	readonly attempts: number;
	readonly dueAt: number;
}

/** Records each Agent's manager link from the backends that hold its facts. A
 * new Agent is asked about as soon as the list changes, and one a backend
 * announces a change for is asked about again; one whose read failed waits
 * for the backstop, with backoff, so a failing backend is not asked again on
 * every list change. An answer stays held for the app session: when a later
 * write of the Agent list drops it, as a rehydration from storage written
 * before the answer can, it is recorded again without asking. */
export function installAgentManagerLinkSync(
	deps: AgentManagerLinkSyncDependencies,
): () => void {
	let disposed = false;
	let syncing = false;
	let again = false;
	let retryAgain = false;
	/** Each answered Agent's link by answer key, undefined when that backend
	 * says nothing of it. */
	const answered = new Map<string, AgentManagerLinkV1 | undefined>();
	const failed = new Map<string, Failure>();
	/** The sources a backend predates, until it is another one. */
	const unsupported = new Set<string>();
	/** Each Agent's choice a move from this window waits for, over every
	 * answer about it until then. */
	const held = new Map<string, AgentManagerChoiceV1>();
	/** The answer keys to ask again whose read may still be on its way: what
	 * that one answers is from before. */
	const overtaken = new Set<string>();
	// The manager feed also names current Run children on opening. They
	// have no app record yet, so ask for their links in the same batches.
	// Keyed by `(profile, id)` so two profiles reaching one server cannot
	// overwrite each other's pending child (#5008).
	const missing = new Map<string, { id: string; profile: string; change?: number }>();
	/** The profile that currently owns each resolved unlisted child. */
	let ownedChildren = new Map<string, string>();
	let change = 0;
	const targets = () => [
		...deps.readAgents().map((agent) => ({ id: agent.id, profileId: agentManagerBackendProfileId(agent) })),
		...[...missing.values()].map(({ id, profile }) => ({ id, profileId: profile })),
	];

	const fail = (key: string) => {
		const attempts = (failed.get(key)?.attempts ?? 0) + 1;
		const wait = Math.min(RETRY_TICK_MS * 2 ** (attempts - 1), RETRY_MAX_MS);
		failed.set(key, { attempts, dueAt: deps.now() + wait });
	};

	/** The Agents to ask about now, by whom to ask. */
	const pending = (retryDue: boolean) => {
		const now = deps.now();
		const listed = new Set<string>();
		const asks = new Map<
			string,
			{ source: AgentManagerSource; agentIds: string[] }
		>();
		for (const { id, profileId } of targets()) {
			if (!profileId) continue;
			for (const source of agentManagerSources(profileId)) {
				const group = sourceKey(source);
				const key = answerKey(source, id);
				listed.add(key);
				const failure = failed.get(key);
				if (
					unsupported.has(group) ||
					(failure
						? !(retryDue && failure.dueAt <= now)
						: answered.has(key))
				) {
					continue;
				}
				const ask = asks.get(group);
				if (ask) ask.agentIds.push(id);
				else asks.set(group, { source, agentIds: [id] });
			}
		}
		// One listed again later is a new record, which holds no answer.
		for (const key of answered.keys()) {
			if (!listed.has(key)) answered.delete(key);
		}
		return [...asks.values()];
	};

	/** Records what the answers say now, wherever the Agent list says
	 * otherwise: what just arrived, and what a later write of the list lost. A
	 * move in flight stands over both. */
	const record = () => {
		const agents = deps.readAgents();
		const profiles = new Map(
			agents.map((agent) => [agent.id, agentManagerBackendProfileId(agent)]),
		);
		const links = new Map<string, AgentManagerLinkV1>();
		const linkOf = (agent: Pick<Agent, "id" | "runParent" | "managerChoice">, profileId: string) => {
			const answerOf = (source: AgentManagerSource) =>
				answered.get(answerKey(source, agent.id));
			return (
				profileId === "local"
					? answerOf({ profileId })
					: serverAgentManagerLink(
							agent,
							answerOf({ profileId }),
							answerOf(agentManagerSourceHere(profileId)),
							(managerId) => profiles.get(managerId) === "local",
						)
			);
		};
		const children = new Map<string, NamedChild>();
		const candidatesByProfile = new Map<
			string,
			{ id: string; runParent?: AgentManagerLinkV1["runParent"]; managerChoice?: NonNullable<AgentManagerLinkV1["managerChoice"]> }[]
		>();
		for (const [key, { id, profile }] of missing) {
			if (profiles.has(id)) {
				missing.delete(key);
				// Names are taken only for agents the app listed when it asked.
				answered.delete(answerKey({ profileId: profile }, id));
				continue;
			}
			const { managerChoice, runParent } = linkOf({ id }, profile) ?? {};
			if (!managerChoice && !runParent) continue;
			const list = candidatesByProfile.get(profile) ?? [];
			list.push({ id, runParent, managerChoice: managerChoice ?? undefined });
			candidatesByProfile.set(profile, list);
		}
		// Prefer the profile that directly recorded a child's Run parent over a
		// shared server-level manager choice, with alphabetical tie-breaking.
		const directRunParent = new Set<string>();
		const orderedProfiles = [...candidatesByProfile.entries()].sort(([left], [right]) => left.localeCompare(right));
		for (const [profile, candidates] of orderedProfiles) {
			const recorded = new Set(candidates.filter((candidate) => candidate.runParent !== undefined).map(({ id }) => id));
			for (const [id, lead] of unlistedChildrenOf(agents, candidates)) {
				const hasRunParent = recorded.has(id);
				if (children.has(id) && (directRunParent.has(id) || !hasRunParent)) continue;
				const child = missing.get(agentKey(profile, id));
				const manager = profiles.get(lead);
				if (child && (manager === child.profile || manager === "local")) {
					children.set(id, {
						profile: child.profile,
						...(child.change === undefined ? {} : { change: child.change }),
						lead: agentKey(manager, lead),
					});
					if (hasRunParent) directRunParent.add(id);
				}
			}
		}
		ownedChildren = new Map([...children].map(([id, child]) => [id, child.profile]));
		deps.children?.(children);
		for (const agent of agents) {
			const profileId = profiles.get(agent.id);
			if (!profileId) continue;
			const link = linkOf(agent, profileId);
			const choice = held.get(agent.id);
			const current = choice ? withManagerChoice(link ?? {}, choice) : link;
			if (current) links.set(agent.id, current);
		}
		if (withReportedAgentManagerLinks(agents, links) !== agents) {
			deps.record(links);
		}
	};

	const ask = async (
		source: AgentManagerSource,
		agentIds: readonly string[],
	) => {
		for (
			let offset = 0;
			offset < agentIds.length && !disposed;
			offset += AGENT_MANAGER_BATCH
		) {
			const batch = agentIds.slice(offset, offset + AGENT_MANAGER_BATCH);
			for (const agentId of batch) overtaken.delete(answerKey(source, agentId));
			const takeNames = deps.names.ask(batch);
			let read: AgentManagerLinksReadV1;
			try {
				read = await deps.read(source, batch);
			} catch (error) {
				// A backend that predates the read is not asked again until
				// another one answers there; any other failure waits for its
				// retry, and the next batch is still asked.
				if (agentManagerUnsupported(error)) {
					unsupported.add(sourceKey(source));
					return;
				}
				read = { links: new Map(), unread: new Set(batch) };
			}
			if (disposed) return;
			if (read.names) takeNames(read.names, read.scheduleNames);
			for (const agentId of batch) {
				const key = answerKey(source, agentId);
				if (overtaken.has(key)) continue;
				if (read.unread.has(agentId)) {
					fail(key);
					continue;
				}
				answered.set(key, read.links.get(agentId));
				// The backend may come to know the Agent later, as it registers one
				// this app started, and names it only then.
				if (!missing.has(agentKey(source.profileId, agentId)) && read.names && !read.names.has(agentId)) fail(key);
				else failed.delete(key);
			}
			record();
		}
	};

	const sync = async (retryDue: boolean) => {
		if (disposed) return;
		record();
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
					pending(retry).map(({ source, agentIds }) => ask(source, agentIds)),
				);
				retry = retryAgain;
			} while (again && !disposed);
		} finally {
			syncing = false;
		}
	};

	/** Asks again about these Agents, or about all, whoever answered or only
	 * `by`. With all of them, `by` may be another backend than before. */
	const askAgain = (agentIds?: readonly string[], by?: string) => {
		const named = agentIds && new Set(agentIds);
		for (const { id, profileId } of targets()) {
			if (!profileId || (named && !named.has(id))) continue;
			for (const source of agentManagerSources(profileId)) {
				if (by && source.profileId !== by && !(missing.has(agentKey(profileId, id)) && profileId === by)) continue;
				const key = answerKey(source, id);
				answered.delete(key);
				failed.delete(key);
				overtaken.add(key);
				if (!named) unsupported.delete(sourceKey(source));
			}
		}
		void sync(false);
	};

	const ownHold: HoldAgentManagerChoices = (agentIds, choice) => {
		for (const agentId of agentIds) held.set(agentId, choice);
		return () => {
			const ended = agentIds.filter((id) => held.get(id) === choice);
			for (const agentId of ended) held.delete(agentId);
			askAgain(ended);
		};
	};
	holdChoices = ownHold;

	const unsubscribe = deps.subscribe(() => void sync(false));
	const stopWatching = deps.watch((profile, ids) => {
		if (deps.children && ids) {
			const listed = new Set(deps.readAgents().map(({ id }) => id));
			// A first mention may replay the opening snapshot. A second
			// mention on this feed is new evidence for this child alone.
			for (const id of ids) {
				if (listed.has(id)) continue;
				const key = agentKey(profile, id);
				missing.set(key, missing.has(key) ? { id, profile, change: ++change } : { id, profile });
			}
		} else if (!ids) {
			// The next snapshot only includes Runs that are still here.
			for (const [key, child] of missing) if (child.profile === profile) missing.delete(key);
		}
		askAgain(ids, profile);
	});
	deps.followRuntime?.((profile, ids) => {
		// A successor may be the first mention since a snapshot omitted
		// the closed runtime. Verify its manager before presenting it.
		const listed = new Set(deps.readAgents().map(({ id }) => id));
		const unlisted = ids.filter(
			(id) =>
				!listed.has(id) &&
				(missing.has(agentKey(profile, id)) || !ownedChildren.has(id) || ownedChildren.get(id) === profile),
		);
		for (const id of unlisted) missing.set(agentKey(profile, id), { id, profile, change: ++change });
		if (unlisted.length) askAgain(unlisted, profile);
	});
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

/** The main window's one sync of what each Agent's backend keeps of its place
 * and its name. */
export function installAgentFactSync(
	children?: NamedChildren,
	followRuntime?: AgentManagerLinkSyncDependencies["followRuntime"],
): () => void {
	const names = installAgentNameSync();
	const stopLinks = installAgentManagerLinkSync({ ...storeDependencies, names, children, followRuntime });
	return () => {
		stopLinks();
		names.stop();
	};
}
