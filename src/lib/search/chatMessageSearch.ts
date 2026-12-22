import { agentDisplayName } from "@/lib/agents/agentDisplayName";
import { agentCredentialReferenceId } from "@/lib/agents/agentLaunchCredential";
import { supportsAccounts } from "@/lib/agents/providers";
import { pathBasename } from "@/lib/files/paths";
import type {
	AgentConversationSearchHitV1,
	AgentConversationSearchOutcomeV1,
	AgentConversationSearchRequestV1,
	AgentConversationSearchTargetV1,
} from "@/lib/ipc/dureAgentConversationSearch";
import {
	type DureBackendProfileSummary,
	sshHostOfProfile,
} from "@/lib/ipc/dureBackendProfiles";
import type { ChatMessageUnsearchedNotice } from "@/lib/search/chatMessageSearchStore";
import type { NativeSearchItem } from "@/lib/search/nativeSearch";
import {
	type AccountProfile,
	type Agent,
	PROVIDERS,
	type Project,
	type Provider,
	type SshHostConfig,
} from "@/types";
import { shortIds } from "../../../cli/lib/short-id.mjs";

const SEARCH_CAPABILITY = "agent_conversation.search.v1";

export interface ChatMessageSearchExecutor {
	search(
		profileId: string,
		request: AgentConversationSearchRequestV1,
	): Promise<AgentConversationSearchOutcomeV1>;
}

export interface ChatMessageSearchAccountScopeInput {
	readonly accounts: readonly Pick<AccountProfile, "id" | "provider">[];
	readonly activeAccounts: Readonly<Partial<Record<Provider, string>>>;
	readonly personalWorkspace?: {
		readonly organization: string;
		readonly person: string;
	} | null;
}

/** Canonical key for the currently active account and workspace scope. Any
 * change invalidates cached message search results and in-flight requests so
 * a previous account's results never appear in the next account's view. */
export function chatMessageSearchAccountScopeKey({
	accounts,
	activeAccounts,
	personalWorkspace,
}: ChatMessageSearchAccountScopeInput): string {
	const accountKeys = [...accounts]
		.map((account) => `${account.provider}:${account.id}`)
		.sort();
	const activeKeys = Object.entries(activeAccounts)
		.filter(([, id]) => typeof id === "string" && id.length > 0)
		.map(([provider, id]) => `${provider}:${id}`)
		.sort();
	const workspace = personalWorkspace
		? `${personalWorkspace.organization}:${personalWorkspace.person}`
		: "";
	return JSON.stringify([accountKeys, activeKeys, workspace]);
}

export interface ChatMessageAgentPresentation {
	readonly agentId: string;
	readonly agentName: string;
	readonly disambiguator?: string;
	readonly projectName: string;
	readonly computerName: string;
	readonly backendProfileId: string;
}

/** Composite map key for an agent on a specific backend profile so two
 * computers with the same `agentId` never overwrite each other. */
export function chatMessageAgentKey(
	backendProfileId: string,
	agentId: string,
): string {
	return `${backendProfileId}\0${agentId}`;
}

interface PlannedBackendSearch {
	readonly profileId: string;
	readonly computerName: string;
	readonly targets: readonly AgentConversationSearchTargetV1[];
	readonly preflightUnsupported: boolean;
}

export interface ChatMessageSearchPlan {
	readonly backends: readonly PlannedBackendSearch[];
	readonly presentations: ReadonlyMap<string, ChatMessageAgentPresentation>;
	readonly staticUnsearched: readonly ChatMessageUnsearchedNotice[];
}

export interface PlanChatMessageSearchInput {
	readonly agents: readonly Agent[];
	readonly projects: readonly Project[];
	readonly sshHosts: readonly SshHostConfig[];
	readonly backendProfiles: readonly DureBackendProfileSummary[];
	readonly accounts: readonly AccountProfile[];
	readonly agentTitles: ReadonlyMap<string, string>;
	readonly localComputerLabel: string;
}

function resolveComputerName(
	profileId: string,
	project: Project | undefined,
	profiles: readonly DureBackendProfileSummary[],
	sshHosts: readonly SshHostConfig[],
	localComputerLabel: string,
): string {
	if (profileId === "local") return localComputerLabel;
	const profile = profiles.find((candidate) => candidate.id === profileId);
	if (profile) {
		const host = sshHostOfProfile(profile, profiles, sshHosts);
		if (host) return host.name;
		if (profile.target.source === "ssh" && profile.target.remote.host) {
			return profile.target.remote.host;
		}
	}
	if (project?.kind === "ssh" && project.sshHostId) {
		const host = sshHosts.find((candidate) => candidate.id === project.sshHostId);
		if (host) return host.name;
	}
	return profileId;
}

/** Whether the current account set has access to `agent`'s conversation. An
 * agent explicitly bound to a credential reference that is no longer present
 * in the current accounts is excluded (fail closed). */
function isAgentAccessibleInAccountScope(
	agent: Agent,
	accounts: readonly Pick<AccountProfile, "id" | "provider">[],
): boolean {
	if (!supportsAccounts(agent.provider)) return true;
	const referenceId =
		agent.executionProfile?.kind === "credential_reference"
			? agent.executionProfile.reference_id
			: agentCredentialReferenceId(agent);
	if (!referenceId) return true;
	return accounts.some(
		(account) =>
			account.provider === agent.provider && account.id === referenceId,
	);
}

/** Produces per-agent display metadata keyed by `(backendProfileId, agentId)`
 * and guarantees two agents with the same name remain distinguishable via
 * branch, provider, and/or short ID. */
export function buildAgentPresentations(
	agents: readonly Agent[],
	projects: readonly Project[],
	sshHosts: readonly SshHostConfig[],
	backendProfiles: readonly DureBackendProfileSummary[],
	agentTitles: ReadonlyMap<string, string>,
	localComputerLabel: string,
): Map<string, ChatMessageAgentPresentation> {
	const projectById = new Map(projects.map((project) => [project.id, project]));
	const base = agents.map((agent) => {
		const project = projectById.get(agent.projectId);
		const profileId =
			agent.interactionProfile?.kind === "structured_protocol"
				? agent.interactionProfile.backendProfileId
				: "local";
		const key = chatMessageAgentKey(profileId, agent.id);
		const agentName =
			agentTitles.get(key)?.trim() ||
			agentTitles.get(agent.id)?.trim() ||
			agentDisplayName(agent);
		const projectName =
			project?.name || pathBasename(agent.worktreePath) || agent.projectId;
		const computerName = resolveComputerName(
			profileId,
			project,
			backendProfiles,
			sshHosts,
			localComputerLabel,
		);
		return {
			key,
			agent,
			agentName,
			projectName,
			computerName,
			backendProfileId: profileId,
		};
	});

	const byNormalizedName = new Map<string, typeof base>();
	for (const entry of base) {
		const key = entry.agentName.normalize("NFKC").toLowerCase();
		const group = byNormalizedName.get(key) ?? [];
		group.push(entry);
		byNormalizedName.set(key, group);
	}

	const presentations = new Map<string, ChatMessageAgentPresentation>();
	for (const group of byNormalizedName.values()) {
		if (group.length === 1) {
			const only = group[0];
			presentations.set(only.key, {
				agentId: only.agent.id,
				agentName: only.agentName,
				projectName: only.projectName,
				computerName: only.computerName,
				backendProfileId: only.backendProfileId,
			});
			continue;
		}
		const shortId = shortIds(group.map((entry) => entry.agent.id));
		const providersDiffer =
			new Set(group.map((entry) => entry.agent.provider)).size > 1;
		for (const entry of group) {
			const parts: string[] = [];
			if (entry.agent.branch) parts.push(entry.agent.branch);
			if (providersDiffer) parts.push(PROVIDERS[entry.agent.provider].label);
			// Check whether another agent in the same name group shares project,
			// computer, and the metadata already added; if so, always include short ID.
			const signature = `${entry.projectName}\0${entry.computerName}\0${parts.join("\0")}`;
			const collides = group.some(
				(other) =>
					other.key !== entry.key &&
					`${other.projectName}\0${other.computerName}\0${[
						...(other.agent.branch ? [other.agent.branch] : []),
						...(providersDiffer ? [PROVIDERS[other.agent.provider].label] : []),
					].join("\0")}` === signature,
			);
			if (collides || parts.length === 0) {
				parts.push(`#${shortId(entry.agent.id)}`);
			}
			presentations.set(entry.key, {
				agentId: entry.agent.id,
				agentName: entry.agentName,
				disambiguator: parts.join(" · "),
				projectName: entry.projectName,
				computerName: entry.computerName,
				backendProfileId: entry.backendProfileId,
			});
		}
	}
	return presentations;
}

export function planChatMessageSearch(
	input: PlanChatMessageSearchInput,
): ChatMessageSearchPlan {
	const projectById = new Map(
		input.projects.map((project) => [project.id, project]),
	);
	const profileById = new Map(
		input.backendProfiles.map((profile) => [profile.id, profile]),
	);
	const accessibleAgents = input.agents.filter((agent) =>
		isAgentAccessibleInAccountScope(agent, input.accounts),
	);
	const presentations = buildAgentPresentations(
		accessibleAgents,
		input.projects,
		input.sshHosts,
		input.backendProfiles,
		input.agentTitles,
		input.localComputerLabel,
	);

	const targetsByProfile = new Map<
		string,
		{ computerName: string; targets: AgentConversationSearchTargetV1[] }
	>();
	const noBackendHosts = new Map<string, string>();
	let terminalOnlyCount = 0;

	for (const agent of accessibleAgents) {
		const interaction = agent.interactionProfile;
		if (interaction?.kind === "structured_protocol") {
			const profileId = interaction.backendProfileId;
			const presentation = presentations.get(
				chatMessageAgentKey(profileId, agent.id),
			);
			const computerName =
				presentation?.computerName ??
				resolveComputerName(
					profileId,
					projectById.get(agent.projectId),
					input.backendProfiles,
					input.sshHosts,
					input.localComputerLabel,
				);
			const group = targetsByProfile.get(profileId) ?? {
				computerName,
				targets: [],
			};
			group.targets.push({
				interactionSessionId: interaction.interactionSessionId,
				agentId: agent.id,
			});
			targetsByProfile.set(profileId, group);
			continue;
		}
		const project = projectById.get(agent.projectId);
		if (project?.kind === "ssh" && project.sshHostId) {
			const host = input.sshHosts.find(
				(candidate) => candidate.id === project.sshHostId,
			);
			const hostLabel = host?.name ?? project.sshHostId;
			noBackendHosts.set(project.sshHostId, hostLabel);
		} else {
			terminalOnlyCount += 1;
		}
	}

	const backends: PlannedBackendSearch[] = [...targetsByProfile.entries()]
		.sort(([left], [right]) =>
			left === "local" ? -1 : right === "local" ? 1 : left.localeCompare(right),
		)
		.map(([profileId, group]) => {
			const summary = profileById.get(profileId);
			const preflightUnsupported =
				summary !== undefined &&
				(!summary.protocolSupported ||
					summary.missingCapabilities.includes(SEARCH_CAPABILITY));
			return {
				profileId,
				computerName: group.computerName,
				targets: group.targets,
				preflightUnsupported,
			};
		});

	const staticUnsearched: ChatMessageUnsearchedNotice[] = [];
	for (const [hostId, label] of noBackendHosts) {
		staticUnsearched.push({
			id: `no-backend:${hostId}`,
			label,
			reason: "no_backend",
		});
	}
	if (terminalOnlyCount > 0) {
		staticUnsearched.push({
			id: "terminal-only",
			label: "",
			reason: "terminal_only",
			count: terminalOnlyCount,
		});
	}

	return { backends, presentations, staticUnsearched };
}

export interface ExcerptSegment {
	readonly text: string;
	readonly matched: boolean;
}

/** Splits `excerpt` into plain and highlighted segments for `query`, preferring
 * an exact phrase match and falling back to non-overlapping token matches. */
export function highlightExcerptSegments(
	excerpt: string,
	query: string,
): ExcerptSegment[] {
	const normalizedQuery = query.trim().replace(/\s+/g, " ");
	if (!excerpt || !normalizedQuery) {
		return excerpt ? [{ text: excerpt, matched: false }] : [];
	}
	const lowered = excerpt.toLowerCase();
	const phrase = normalizedQuery.toLowerCase();
	const needles = lowered.includes(phrase)
		? [phrase]
		: [...new Set(phrase.split(/\s+/).filter(Boolean))].sort(
				(left, right) => right.length - left.length,
			);
	if (needles.length === 0) return [{ text: excerpt, matched: false }];

	const ranges: Array<[number, number]> = [];
	for (const needle of needles) {
		let from = 0;
		while (from < lowered.length) {
			const at = lowered.indexOf(needle, from);
			if (at < 0) break;
			ranges.push([at, at + needle.length]);
			from = at + needle.length;
		}
	}
	if (ranges.length === 0) return [{ text: excerpt, matched: false }];
	ranges.sort((left, right) => left[0] - right[0] || right[1] - left[1]);

	const merged: Array<[number, number]> = [];
	for (const [start, end] of ranges) {
		const last = merged[merged.length - 1];
		if (!last || start > last[1]) {
			merged.push([start, end]);
		} else if (end > last[1]) {
			last[1] = end;
		}
	}

	const segments: ExcerptSegment[] = [];
	let cursor = 0;
	for (const [start, end] of merged) {
		if (start > cursor) {
			segments.push({ text: excerpt.slice(cursor, start), matched: false });
		}
		segments.push({ text: excerpt.slice(start, end), matched: true });
		cursor = end;
	}
	if (cursor < excerpt.length) {
		segments.push({ text: excerpt.slice(cursor), matched: false });
	}
	return segments;
}

export interface ChatMessageSearchOutput {
	readonly items: readonly NativeSearchItem[];
	readonly unsearched: readonly ChatMessageUnsearchedNotice[];
}

interface ScopedHit {
	readonly profileId: string;
	readonly hit: AgentConversationSearchHitV1;
}

/** Runs retained Chat message search across every planned backend profile in
 * parallel, enforcing the authorized target allowlist on every returned hit
 * and collecting notices for any computers or histories that couldn't be
 * searched. */
export async function searchChatMessages(
	plan: ChatMessageSearchPlan,
	query: string,
	executor: ChatMessageSearchExecutor,
	perBackendLimit = 50,
): Promise<ChatMessageSearchOutput> {
	const trimmed = query.trim();
	if (trimmed.length < 2) {
		return { items: [], unsearched: [] };
	}

	const unsearched: ChatMessageUnsearchedNotice[] = [];
	const scopedHits: ScopedHit[] = [];
	let incompleteCount = 0;
	let inaccessibleCount = 0;

	const outcomes = await Promise.all(
		plan.backends.map(async (backend) => {
			if (backend.preflightUnsupported) {
				return { backend, outcome: { kind: "unsupported" } as const };
			}
			const outcome = await executor.search(backend.profileId, {
				query: trimmed,
				targets: backend.targets,
				limit: perBackendLimit,
			});
			return { backend, outcome };
		}),
	);

	for (const { backend, outcome } of outcomes) {
		if (outcome.kind === "unsupported") {
			unsearched.push({
				id: `unsupported:${backend.profileId}`,
				label: backend.computerName,
				reason: "unsupported",
			});
			continue;
		}
		if (outcome.kind === "unreachable") {
			unsearched.push({
				id: `unreachable:${backend.profileId}`,
				label: backend.computerName,
				reason: "unreachable",
			});
			continue;
		}
		const allowed = new Map(
			backend.targets.map((target) => [
				target.interactionSessionId,
				target.agentId,
			]),
		);
		for (const hit of outcome.result.hits) {
			// Defense in depth: discard any hit outside the authorized targets.
			if (allowed.get(hit.interactionSessionId) !== hit.agentId) continue;
			scopedHits.push({ profileId: backend.profileId, hit });
		}
		incompleteCount += outcome.result.incompleteSessionIds.length;
		inaccessibleCount += outcome.result.unsearchedSessionIds.length;
	}

	unsearched.push(...plan.staticUnsearched);
	if (incompleteCount > 0) {
		unsearched.push({
			id: "incomplete-history",
			label: "",
			reason: "incomplete_history",
			count: incompleteCount,
		});
	}
	if (inaccessibleCount > 0) {
		unsearched.push({
			id: "inaccessible-history",
			label: "",
			reason: "inaccessible",
			count: inaccessibleCount,
		});
	}

	scopedHits.sort(
		(left, right) =>
			right.hit.createdAtMs - left.hit.createdAtMs ||
			Number(right.hit.exactPhrase) - Number(left.hit.exactPhrase) ||
			left.profileId.localeCompare(right.profileId) ||
			left.hit.interactionSessionId.localeCompare(
				right.hit.interactionSessionId,
			) ||
			right.hit.sequence - left.hit.sequence,
	);

	const items: NativeSearchItem[] = scopedHits.map(
		({ profileId, hit }, index) => {
			const presentation = plan.presentations.get(
				chatMessageAgentKey(profileId, hit.agentId),
			);
			const agentName = presentation?.agentName ?? hit.agentId;
			const disambiguator = presentation?.disambiguator;
			const projectName = presentation?.projectName ?? "";
			const computerName = presentation?.computerName ?? profileId;
			const detail = [
				disambiguator ? `${agentName} (${disambiguator})` : agentName,
				projectName,
				computerName,
			]
				.filter(Boolean)
				.join(" · ");
			return {
				id: `message:${profileId}:${hit.interactionSessionId}:${hit.timelineEpoch}:${hit.sequence}:${hit.itemId}`,
				kind: "message",
				title: hit.excerpt,
				detail,
				keywords: [agentName, projectName, computerName, hit.agentId],
				messageMeta: {
					role: hit.role,
					excerpt: hit.excerpt,
					exactPhrase: hit.exactPhrase,
					query: trimmed,
					agentName,
					...(disambiguator ? { disambiguator } : {}),
					projectName,
					computerName,
					createdAtMs: hit.createdAtMs,
					recencyRank: index,
				},
				action: {
					type: "open-chat-message",
					backendProfileId: profileId,
					agentId: hit.agentId,
					interactionSessionId: hit.interactionSessionId,
					timelineEpoch: hit.timelineEpoch,
					sequence: hit.sequence,
					itemId: hit.itemId,
				},
			};
		},
	);

	return { items, unsearched };
}
