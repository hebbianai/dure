import { conversationHistoryCredentialProfile } from "@/lib/agents/agentConversationHistory";
import {
	batchConversationPresentation,
	publishConversationMetadata,
} from "@/lib/agents/chat/conversationPresentationState";
import { nativeAgentPromptBackendProfileId } from "@/lib/agents/chat/nativeAgentChat";
import { type LastPrompt, lastPrompt } from "@/lib/agents/promptLine";
import { inboxWakeLine } from "@/lib/interactions/inboxWakePresentation";
import {
	type InboxWakeReads,
	inboxWakeReads,
} from "@/lib/interactions/inboxWakeReads";
import {
	type ProviderConversationMetadata,
	type ProviderConversationMetadataTarget,
	providerConversationMetadata,
	sshProviderConversationMetadata,
} from "@/lib/ipc/conversations";
import { hostToOpts } from "@/lib/ipc/sessions";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import { useStore } from "@/store";
import type { AccountProfile, Agent, SshHostConfig } from "@/types";

const REFRESH_INTERVAL_MS = 5_000;
/** A remote lookup opens one SSH connection per host, so the same target set
 * is re-read at a slower cadence than the local filesystem backstop. */
export const REMOTE_REFRESH_INTERVAL_MS = 15_000;
const LOOKUP_BATCH_SIZE = 128;
/** Bounded by the SSH transport's combined-output cap: eight 4096-character
 * prompts per target in UTF-8 stay well below it at this size. */
const REMOTE_LOOKUP_BATCH_SIZE = 32;

interface ConversationMetadataState {
	agents: readonly Agent[];
	accounts: readonly AccountProfile[];
	sshHosts: readonly SshHostConfig[];
}

interface AgentMetadataTarget {
	agentId: string;
	/** The registered host whose filesystem owns the transcript; local when absent. */
	host?: SshHostConfig;
	/** The backend that wakes the agent for its inbox. */
	backendProfileId: string;
	lookup: ProviderConversationMetadataTarget;
}

export interface ProviderConversationMetadataRuntimeDependencies {
	readState: () => ConversationMetadataState;
	subscribe: (listener: () => void) => () => void;
	load: (
		targets: readonly ProviderConversationMetadataTarget[],
		host: SshHostConfig | undefined,
	) => Promise<Array<ProviderConversationMetadata | null>>;
	wakes: Pick<InboxWakeReads, "read">;
	publish: typeof publishConversationMetadata;
	setInterval: (
		listener: () => void,
		intervalMs: number,
	) => ReturnType<typeof setInterval>;
	clearInterval: (timer: ReturnType<typeof setInterval>) => void;
	now: () => number;
}

const defaultDependencies: ProviderConversationMetadataRuntimeDependencies = {
	readState: () => useStore.getState(),
	subscribe: (listener) =>
		useStore.subscribe((state, previous) => {
			if (
				state.accounts !== previous.accounts ||
				state.sshHosts !== previous.sshHosts ||
				// Presentation edits do not change the files being observed. Keep
				// identity invalidation separate from the filesystem backstop.
				(state.agents !== previous.agents &&
					targetsForState(state).map(targetKey).sort().join("\n") !==
						targetsForState(previous).map(targetKey).sort().join("\n"))
			) {
				listener();
			}
		}),
	load: (targets, host) =>
		host
			? sshProviderConversationMetadata(hostToOpts(host), targets)
			: providerConversationMetadata(targets),
	wakes: inboxWakeReads,
	publish: publishConversationMetadata,
	setInterval: (listener, intervalMs) => setInterval(listener, intervalMs),
	clearInterval: (timer) => clearInterval(timer),
	now: () => Date.now(),
};

function targetsForState(
	state: ConversationMetadataState,
): AgentMetadataTarget[] {
	return state.agents.flatMap((agent) => {
		// Structured sessions publish provider timeline evidence directly.
		// This filesystem projection exists only for native CLIs, whose
		// provider rename does not cross the terminal protocol boundary — on
		// the local disk or on the registered host that runs the CLI.
		if (agent.interactionProfile?.kind === "structured_protocol") return [];
		const conversationId = managedConversationId(agent);
		if (!conversationId) return [];
		const binding = agent.runtimeBinding;
		const remote = binding?.source === "ssh";
		const host = remote
			? state.sshHosts.find((candidate) => candidate.id === binding.hostId)
			: undefined;
		if (remote && !host) return [];
		let credentialProfile: ReturnType<
			typeof conversationHistoryCredentialProfile
		>;
		try {
			credentialProfile = conversationHistoryCredentialProfile({
				agent,
				accounts: state.accounts,
				remote,
			});
		} catch {
			return [];
		}
		return [
			{
				agentId: agent.id,
				...(host ? { host } : {}),
				backendProfileId: nativeAgentPromptBackendProfileId(agent),
				lookup: {
					provider: agent.provider,
					conversationId,
					cwd: agent.worktreePath,
					...(credentialProfile ? { credentialProfile } : {}),
				},
			},
		];
	});
}

/** Identity of one lookup, including the host generation that serves it, so
 * an edited host row or a moved conversation is read again at once. */
function targetKey(target: AgentMetadataTarget): string {
	return JSON.stringify([
		target.agentId,
		target.host?.id,
		target.host?.registrationGeneration,
		target.lookup,
	]);
}

interface HostGroup {
	host?: SshHostConfig;
	targets: AgentMetadataTarget[];
}

function groupByHost(targets: readonly AgentMetadataTarget[]): HostGroup[] {
	const groups = new Map<string | undefined, HostGroup>();
	for (const target of targets) {
		const key = target.host?.id;
		const group = groups.get(key);
		if (group) group.targets.push(target);
		else groups.set(key, { host: target.host, targets: [target] });
	}
	return [...groups.values()];
}

/** What one lookup last read. A remote one's change token is echoed, so an
 * unchanged transcript is answered by one stat on the host instead of a
 * bounded re-read, and what was read before stands. */
interface Observation {
	readonly title: string | null;
	readonly activityAt: string | null;
	readonly last?: LastPrompt;
	readonly observed?: string;
	/** The last inbox wake the agent's backend named, and its line. */
	named?: { readonly reference: string; readonly line: string };
}

interface RemoteRead {
	/** The exact target set the last completed read covered. */
	key: string;
	/** When that read completed (or failed); the cadence counts from here. */
	at: number;
	inflight?: Promise<void>;
}

/** One app-scoped native metadata projection. Provider files can change without
 * a store event (`/rename`), so a single cheap backstop timer refreshes exact
 * active ids; panes themselves never poll and never own a second registry. */
export function installProviderConversationMetadataRuntime(
	deps: ProviderConversationMetadataRuntimeDependencies = defaultDependencies,
): () => void {
	let disposed = false;
	let refreshing = false;
	let refreshAgain = false;
	const remoteReads = new Map<string, RemoteRead>();
	const observations = new Map<string, Observation>();

	const currentTargetKeys = () =>
		new Set(targetsForState(deps.readState()).map(targetKey));

	/** Publishes what one lookup read. When Dure's inbox wake is the last
	 * thing the agent was told, its line is the message the wake names, which
	 * the agent's backend knows: the line says a message came until that
	 * answer, and when there is none. A digest's line only counts its
	 * messages, so it asks nothing. */
	const publish = (target: AgentMetadataTarget, observation: Observation) => {
		const { title, activityAt, last } = observation;
		const publishLine = (prompt: string | undefined) =>
			deps.publish(target.agentId, target.lookup.conversationId, {
				title,
				activityAt,
				prompt,
			});
		if (last?.kind !== "inbox_wake") {
			publishLine(last?.line);
			return;
		}
		const { wake } = last;
		if (observation.named?.reference === wake.reference) {
			publishLine(observation.named.line);
			return;
		}
		publishLine(inboxWakeLine(wake));
		if (wake.messages > 1) return;
		void deps.wakes
			.read(target.backendProfileId, wake)
			.then((receipt) => {
				const key = targetKey(target);
				if (
					!receipt?.messages.length ||
					disposed ||
					observations.get(key) !== observation ||
					!currentTargetKeys().has(key)
				)
					return;
				const line = inboxWakeLine(wake, receipt);
				observation.named = { reference: wake.reference, line };
				publishLine(line);
			});
	};

	const publishBatch = (
		batch: readonly AgentMetadataTarget[],
		answers: ReadonlyArray<ProviderConversationMetadata | null>,
	) => {
		const current = currentTargetKeys();
		batchConversationPresentation(() => {
			for (const [index, target] of batch.entries()) {
				const key = targetKey(target);
				const answer = answers[index];
				if (!answer || !current.has(key)) continue;
				const previous = observations.get(key);
				const observation = answer.unchanged
					? previous
					: {
							title: answer.title,
							activityAt: answer.activityAt,
							last: lastPrompt(answer.recentPrompts ?? []),
							observed: answer.observed,
							named: previous?.named,
						};
				if (!observation) continue;
				observations.set(key, observation);
				publish(target, observation);
			}
		});
	};

	const loadGroup = async (group: HostGroup) => {
		const batchSize = group.host ? REMOTE_LOOKUP_BATCH_SIZE : LOOKUP_BATCH_SIZE;
		for (let offset = 0; offset < group.targets.length; offset += batchSize) {
			const batch = group.targets.slice(offset, offset + batchSize);
			let metadata: Array<ProviderConversationMetadata | null>;
			try {
				metadata = await deps.load(
					batch.map((target) => {
						const observed = group.host
							? observations.get(targetKey(target))?.observed
							: undefined;
						return observed !== undefined
							? { ...target.lookup, observed }
							: target.lookup;
					}),
					group.host,
				);
			} catch {
				continue;
			}
			if (disposed) return;
			publishBatch(batch, metadata);
		}
	};

	/** Remote hosts run detached from the local loop: one in-flight read per
	 * host, and a host that stalls in the SSH handshake never delays local
	 * files. The cadence counts from completion, so an unhealthy host is
	 * redialled every REMOTE_REFRESH_INTERVAL_MS, not back-to-back. */
	const startRemoteRead = (group: HostGroup, host: SshHostConfig) => {
		const key = group.targets.map(targetKey).join("\n");
		const previous = remoteReads.get(host.id);
		if (previous?.inflight) return;
		if (
			previous?.key === key &&
			deps.now() - previous.at < REMOTE_REFRESH_INTERVAL_MS
		) {
			return;
		}
		const inflight = loadGroup(group).then(
			() => {
				remoteReads.set(host.id, { key, at: deps.now() });
			},
			() => {
				remoteReads.set(host.id, { key, at: deps.now() });
			},
		);
		remoteReads.set(host.id, { key, at: previous?.at ?? 0, inflight });
	};

	const refresh = async () => {
		if (disposed) return;
		if (refreshing) {
			refreshAgain = true;
			return;
		}
		refreshing = true;
		try {
			do {
				refreshAgain = false;
				const targets = targetsForState(deps.readState());
				const liveTargets = new Set(targets.map(targetKey));
				const groups = groupByHost(targets);
				const liveHosts = new Set<string>();
				for (const group of groups) {
					if (!group.host) continue;
					liveHosts.add(group.host.id);
					startRemoteRead(group, group.host);
				}
				for (const [hostId, read] of remoteReads) {
					if (!liveHosts.has(hostId) && !read.inflight) {
						remoteReads.delete(hostId);
					}
				}
				for (const key of observations.keys()) {
					if (!liveTargets.has(key)) observations.delete(key);
				}
				const local = groups.find((group) => !group.host);
				if (local) await loadGroup(local);
				if (disposed) return;
			} while (refreshAgain && !disposed);
		} finally {
			refreshing = false;
		}
	};

	const unsubscribe = deps.subscribe(() => void refresh());
	const timer = deps.setInterval(() => void refresh(), REFRESH_INTERVAL_MS);
	void refresh();

	return () => {
		if (disposed) return;
		disposed = true;
		unsubscribe();
		deps.clearInterval(timer);
	};
}
