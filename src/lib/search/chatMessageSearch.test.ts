import { describe, expect, it, vi } from "vitest";
import type { DureBackendProfileSummary } from "@/lib/ipc/dureBackendProfiles";
import {
	buildAgentPresentations,
	chatMessageAgentKey,
	chatMessageSearchAccountScopeKey,
	highlightExcerptSegments,
	planChatMessageSearch,
	searchChatMessages,
} from "@/lib/search/chatMessageSearch";
import { agentFixture } from "@/test/agentFixtures";
import type { AccountProfile, Agent, Project, SshHostConfig } from "@/types";

function chatAgent(
	id: string,
	overrides: Partial<Agent> & {
		backendProfileId?: string;
		interactionSessionId?: string;
	} = {},
): Agent {
	const {
		backendProfileId = "local",
		interactionSessionId = `session-${id}`,
		...rest
	} = overrides;
	return agentFixture({
		id,
		name: id,
		provider: "claude",
		projectId: "proj-1",
		worktreePath: `/repos/app/.worktrees/${id}`,
		branch: `feat/${id}`,
		interactionProfile: {
			schemaVersion: 1,
			kind: "structured_protocol",
			backendProfileId,
			interactionSessionId,
		},
		...rest,
	});
}

const LOCAL_PROJECT: Project = {
	id: "proj-1",
	name: "dure",
	path: "/repos/dure",
	kind: "local",
	isRepo: true,
};

const REMOTE_PROJECT: Project = {
	id: "proj-remote",
	name: "api-server",
	path: "/srv/api",
	kind: "ssh",
	sshHostId: "host-build",
	isRepo: true,
};

const BUILD_HOST: SshHostConfig = {
	id: "host-build",
	name: "Build box",
	host: "build.example.com",
	port: 22,
	user: "dev",
	auth: "key",
};

const REMOTE_PROFILE: DureBackendProfileSummary = {
	id: "backend-build",
	default: false,
	kind: "ssh",
	target: {
		source: "ssh",
		hostId: "backend-build",
		appHostId: "host-build",
		remote: {
			host: "build.example.com",
			port: 22,
			user: "dev",
		},
	},
	missingCapabilities: [],
	protocolSupported: true,
};

describe("chatMessageSearch", () => {
	it("keeps two agents with the same name distinguishable even in the same project and computer", () => {
		const first = chatAgent("agent-alpha-1111", {
			displayName: "Reviewer",
			branch: "main",
			provider: "claude",
		});
		const second = chatAgent("agent-alpha-2222", {
			displayName: "Reviewer",
			branch: "main",
			provider: "claude",
		});
		const third = chatAgent("agent-beta-3333", {
			displayName: "Reviewer",
			branch: "fix/auth",
			provider: "codex",
		});

		const presentations = buildAgentPresentations(
			[first, second, third],
			[LOCAL_PROJECT],
			[],
			[],
			new Map([
				[first.id, "Reviewer"],
				[second.id, "Reviewer"],
				[third.id, "Reviewer"],
			]),
			"This computer",
		);

		const p1 = presentations.get(chatMessageAgentKey("local", first.id));
		const p2 = presentations.get(chatMessageAgentKey("local", second.id));
		const p3 = presentations.get(chatMessageAgentKey("local", third.id));
		expect(p1?.disambiguator).toBeTruthy();
		expect(p2?.disambiguator).toBeTruthy();
		expect(p1?.disambiguator).not.toBe(p2?.disambiguator);
		expect(p3?.disambiguator).toContain("fix/auth");
	});

	it("keeps same-ID agents on different computers distinct without overwriting presentations", async () => {
		const sharedId = "agent-shared-id";
		const localAgent = chatAgent(sharedId, {
			displayName: "Investigator",
			projectId: "proj-1",
			branch: "fix/local",
			backendProfileId: "local",
			interactionSessionId: "session-local",
		});
		const remoteAgent = chatAgent(sharedId, {
			displayName: "Investigator",
			projectId: "proj-remote",
			branch: "fix/remote",
			backendProfileId: "backend-build",
			interactionSessionId: "session-remote",
		});

		const plan = planChatMessageSearch({
			agents: [localAgent, remoteAgent],
			projects: [LOCAL_PROJECT, REMOTE_PROJECT],
			sshHosts: [BUILD_HOST],
			backendProfiles: [REMOTE_PROFILE],
			accounts: [],
			agentTitles: new Map([
				[chatMessageAgentKey("local", sharedId), "Investigator"],
				[chatMessageAgentKey("backend-build", sharedId), "Investigator"],
			]),
			localComputerLabel: "This computer",
		});

		expect(
			plan.presentations.get(chatMessageAgentKey("local", sharedId)),
		).toMatchObject({
			agentName: "Investigator",
			projectName: "dure",
			computerName: "This computer",
			disambiguator: "fix/local",
		});
		expect(
			plan.presentations.get(chatMessageAgentKey("backend-build", sharedId)),
		).toMatchObject({
			agentName: "Investigator",
			projectName: "api-server",
			computerName: "Build box",
			disambiguator: "fix/remote",
		});

		const output = await searchChatMessages(plan, "ECONNREFUSED", {
			search: async (profileId) => ({
				kind: "ok",
				result: {
					hits: [
						{
							interactionSessionId:
								profileId === "local" ? "session-local" : "session-remote",
							agentId: sharedId,
							providerId: "claude",
							timelineEpoch: "timeline-1",
							sequence: profileId === "local" ? 2 : 5,
							itemId: `msg-${profileId}`,
							role: "assistant",
							excerpt: `Hit ECONNREFUSED on ${profileId}`,
							exactPhrase: true,
							createdAtMs:
								profileId === "local" ? 1_700_000_100_000 : 1_700_000_200_000,
						},
					],
					truncated: false,
					incompleteSessionIds: [],
					unsearchedSessionIds: [],
				},
			}),
		});

		expect(output.items).toHaveLength(2);
		expect(output.items[0]?.messageMeta).toMatchObject({
			agentName: "Investigator",
			projectName: "api-server",
			computerName: "Build box",
			disambiguator: "fix/remote",
		});
		expect(output.items[1]?.messageMeta).toMatchObject({
			agentName: "Investigator",
			projectName: "dure",
			computerName: "This computer",
			disambiguator: "fix/local",
		});
	});

	it("finds an older reply across computers, enforces access scope, and reports unsearched computers and histories", async () => {
		const workAccount: AccountProfile = {
			id: "acc-work",
			provider: "claude",
			name: "Work",
			dir: "/tmp/claude-work",
		};
		const olderEnded = chatAgent("agent-old", {
			displayName: "DB investigator",
			executionProfile: {
				kind: "credential_reference",
				reference_id: "acc-work",
				credential_generation: null,
			},
		});
		const removedAccountAgent = chatAgent("agent-previous-account", {
			displayName: "Previous account",
			executionProfile: {
				kind: "credential_reference",
				reference_id: "acc-old",
				credential_generation: null,
			},
		});
		const remoteAgent = chatAgent("agent-remote", {
			displayName: "Builder",
			projectId: "proj-remote",
			backendProfileId: "backend-build",
		});
		const terminalAgent = agentFixture({
			id: "agent-term",
			name: "Terminal",
			projectId: "proj-1",
		});

		const plan = planChatMessageSearch({
			agents: [olderEnded, removedAccountAgent, remoteAgent, terminalAgent],
			projects: [LOCAL_PROJECT, REMOTE_PROJECT],
			sshHosts: [BUILD_HOST],
			backendProfiles: [REMOTE_PROFILE],
			accounts: [workAccount],
			agentTitles: new Map([
				[olderEnded.id, "DB investigator"],
				[remoteAgent.id, "Builder"],
			]),
			localComputerLabel: "This computer",
		});

		// Previous-account agent must not even be sent to the backend.
		const localBackend = plan.backends.find((b) => b.profileId === "local");
		expect(localBackend?.targets.map((t) => t.agentId)).toEqual(["agent-old"]);

		const search = vi.fn(async (profileId: string) => {
			if (profileId === "backend-build") {
				return { kind: "unreachable" as const, message: "connection refused" };
			}
			return {
				kind: "ok" as const,
				result: {
					hits: [
						{
							interactionSessionId: "session-agent-old",
							agentId: "agent-old",
							providerId: "claude",
							timelineEpoch: "timeline-1",
							sequence: 4,
							itemId: "msg-4",
							role: "assistant" as const,
							excerpt: "Found ECONNREFUSED on port 5432 yesterday.",
							exactPhrase: true,
							createdAtMs: 1_700_000_000_000,
						},
						// Out-of-scope hit injected by a misbehaving store must be dropped.
						{
							interactionSessionId: "session-agent-previous-account",
							agentId: "agent-previous-account",
							providerId: "claude",
							timelineEpoch: "timeline-1",
							sequence: 9,
							itemId: "msg-9",
							role: "assistant" as const,
							excerpt: "Leaked ECONNREFUSED from previous account.",
							exactPhrase: true,
							createdAtMs: 1_700_000_500_000,
						},
					],
					truncated: false,
					incompleteSessionIds: ["session-agent-old"],
					unsearchedSessionIds: [],
				},
			};
		});

		const output = await searchChatMessages(plan, "ECONNREFUSED", { search });
		expect(output.items).toHaveLength(1);
		expect(output.items[0]?.messageMeta).toMatchObject({
			agentName: "DB investigator",
			projectName: "dure",
			computerName: "This computer",
			createdAtMs: 1_700_000_000_000,
		});
		expect(output.unsearched).toEqual([
			{
				id: "unreachable:backend-build",
				label: "Build box",
				reason: "unreachable",
			},
			{
				id: "terminal-only",
				label: "",
				reason: "terminal_only",
				count: 1,
			},
			{
				id: "incomplete-history",
				label: "",
				reason: "incomplete_history",
				count: 1,
			},
		]);
	});

	it("changes account scope key when active account or workspace changes", () => {
		const accountA = chatMessageSearchAccountScopeKey({
			accounts: [{ id: "acc-a", provider: "claude" }],
			activeAccounts: { claude: "acc-a" },
			personalWorkspace: { organization: "org-1", person: "p-1" },
		});
		const accountB = chatMessageSearchAccountScopeKey({
			accounts: [{ id: "acc-b", provider: "claude" }],
			activeAccounts: { claude: "acc-b" },
			personalWorkspace: { organization: "org-1", person: "p-1" },
		});
		expect(accountA).not.toBe(accountB);
	});

	it("highlights exact phrases and scattered tokens cleanly", () => {
		expect(
			highlightExcerptSegments(
				"Hit ECONNREFUSED on port 5432 during startup",
				"econnrefused on port",
			),
		).toEqual([
			{ text: "Hit ", matched: false },
			{ text: "ECONNREFUSED on port", matched: true },
			{ text: " 5432 during startup", matched: false },
		]);
		expect(
			highlightExcerptSegments(
				"Migration failed then pool timed out",
				"migration timed",
			),
		).toEqual([
			{ text: "Migration", matched: true },
			{ text: " failed then pool ", matched: false },
			{ text: "timed", matched: true },
			{ text: " out", matched: false },
		]);
	});
});
