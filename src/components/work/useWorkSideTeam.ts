import { useEffect, useMemo, useState, useSyncExternalStore } from "react";
import { useShallow } from "zustand/react/shallow";
import { useAgentsActivityAt } from "@/components/agents/useAgentActivityAt";
import { useAgentRelations } from "@/components/agents/useAgentRelations";
import {
	useAgentRowTitles,
	useAgentsOnServers,
} from "@/components/agents/useAgentRowFacts";
import { useNeedsPerson } from "@/components/agents/useNeedsPerson";
import { useLocalDayTick } from "@/components/spaces/useNowTick";
import { useWorkAgentProject } from "@/components/work/useWorkConversations";
import { listedDisplayStates, useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentManagerBackendProfileId } from "@/lib/agents/agentChangeWatch";
import { useLeadProgress } from "@/lib/agents/agentUnfinishedStore";
import { pendingApproval } from "@/lib/agents/approvalRequest";
import { pendingQuestion } from "@/lib/agents/questionRequest";
import { unmanagedServerAgents } from "@/lib/agents/relations/agentManagerOptions";
import { type PullRequestReview, readTeamAgentRun } from "@/lib/ipc/dureRunLaunch";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import {
	readWorkClaims,
	workClaimUnsupported,
	type WorkClaimRecordV1,
} from "@/lib/ipc/dureWorkClaims";
import { useReadAtBackendStart } from "@/lib/platform/previousBackend";
import { createKeyedConcurrencyLimit } from "@/lib/scheduling/keyedConcurrencyLimit";
import { projectIndexFor } from "@/lib/spaces/projectIndex";
import { useDirectConversations } from "@/lib/team/direct/appDirectConversations";
import type { DirectConversation } from "@/lib/team/direct/directConversations";
import { readerMessageUnconfirmed, waitsForPerson } from "@/lib/team/recentConversations";
import { sessionOfState, unconfirmedWaits } from "@/lib/work/conversationList";
import {
	buildWorkTeamJobs,
	collectTeamGithubTargets,
	matchClaimsByAgent,
	type TeamAgentFact,
	type TeamJobsView,
} from "@/lib/work/workSideTeam";
import {
	TEAM_GITHUB_REFRESH_MS,
	workTeamGithubCache,
} from "@/lib/work/workTeamGithub";
import { useStore } from "@/store";
import type { Agent } from "@/types";

function backendProfileOf(agent: Agent): string {
	return agentManagerBackendProfileId(agent) ?? LOCAL_BACKEND_PROFILE;
}

function directAgentId(direct: DirectConversation): string | undefined {
	return direct.with.find((party) => party.kind === "agent" && party.agentId)
		?.agentId;
}

/** The servers' agents a Team tab that lists nobody offers to put under
 * `leadAgentId`, in start order (`unmanagedServerAgents`). */
export function useTeamUnmanagedServerAgents(
	leadAgentId: string,
): readonly string[] {
	const agents = useStore((state) => state.agents);
	const projects = useStore((state) => state.projects);
	const relations = useAgentRelations();
	const displayStates = useAgentAttention(listedDisplayStates);
	return useMemo(
		() =>
			unmanagedServerAgents(
				leadAgentId,
				agents,
				relations,
				displayStates,
				agentManagerBackendProfileId,
				projectIndexFor(projects).repositoryId,
			).map((agent) => agent.id),
		[leadAgentId, agents, projects, relations, displayStates],
	);
}

/** Reads the lead agent's direct managed agents, their backend work claims
 * (`work_claim.list`), and cached desktop `gh` issue/PR metadata, returning
 * the Team tab's grouped job rows. */
export function useWorkSideTeam(lead: Agent): TeamJobsView {
	const relations = useAgentRelations();
	const managedIds = relations.managedBy(lead.id);
	const profile = backendProfileOf(lead);
	const items = useLeadProgress(profile, lead.id);
	const project = useWorkAgentProject(lead);
	const titles = useAgentRowTitles(managedIds);
	const places = useAgentsOnServers(managedIds);
	const needsPerson = useNeedsPerson();
	const displayStates = useAgentAttention(listedDisplayStates);
	const direct = useDirectConversations();
	// Re-evaluates relative times and the 7-day finished cutoff on day rollovers.
	const dayStart = useLocalDayTick();

	const managedAgents = useStore(
		useShallow((state) => {
			const byId = new Map(state.agents.map((each) => [each.id, each]));
			return managedIds
				.map((id) => byId.get(id))
				.filter((each): each is Agent => each !== undefined);
		}),
	);
	const projectPaths = useStore(
		useShallow((state) => {
			const map = new Map<string, string>();
			for (const project of state.projects) {
				if (project.kind === "local" && project.path) {
					map.set(project.id, project.path);
				}
			}
			return map;
		}),
	);
	const runtimeBySession = useStore((state) => state.sessionAgentRuntimeState);
	const activityTimes = useAgentsActivityAt(managedAgents);

	const profileKey = useMemo(() => {
		const profiles = new Set<string>();
		for (const agent of managedAgents) profiles.add(backendProfileOf(agent));
		return [...profiles].sort().join("\0");
	}, [managedAgents]);

	const [claimsByProfile, setClaimsByProfile] = useState<
		Readonly<Record<string, readonly WorkClaimRecordV1[]>>
	>({});
	const [localClaimsFailed, setLocalClaimsFailed] = useState(false);
	const [reads, setReads] = useState(0);
	useReadAtBackendStart(LOCAL_BACKEND_PROFILE, localClaimsFailed, () => setReads((read) => read + 1));

	useEffect(() => {
		setLocalClaimsFailed(false);
		if (!profileKey) {
			setClaimsByProfile({});
			return;
		}
		const profiles = profileKey.split("\0");
		let cancelled = false;
		void Promise.all(
			profiles.map(async (profile) => {
				try {
					const result = await readWorkClaims(profile);
					return [profile, result.claims] as const;
				} catch (error) {
					if (!cancelled && profile === LOCAL_BACKEND_PROFILE && !workClaimUnsupported(error)) setLocalClaimsFailed(true);
					return [profile, []] as const;
				}
			}),
		).then((entries) => {
			if (cancelled) return;
			const next: Record<string, readonly WorkClaimRecordV1[]> = {};
			for (const [profile, claims] of entries) next[profile] = claims;
			setClaimsByProfile(next);
		});
		return () => {
			cancelled = true;
		};
	}, [profileKey, managedIds.length, reads]);

	const allClaims = useMemo(
		() => Object.entries(claimsByProfile).flatMap(([profile, claims]) =>
			claims.map((record) => ({ ...record, profile }))),
		[claimsByProfile],
	);

	const agentFacts = useMemo<readonly TeamAgentFact[]>(() => {
		const directByAgent = new Map<string, DirectConversation>();
		for (const row of direct.rows) {
			const id = directAgentId(row);
			if (!id) continue;
			const key = `${row.source.profile}\n${id}`;
			if (!directByAgent.has(key)) directByAgent.set(key, row);
		}
		const titleById = new Map<string, string>();
		const placeById = new Map<string, string>();
		for (let i = 0; i < managedIds.length; i += 1) {
			const title = titles[i];
			if (title) titleById.set(managedIds[i], title);
			const place = places[i];
			if (place) placeById.set(managedIds[i], place);
		}

		return managedAgents.map((agent): TeamAgentFact => {
			const profile = backendProfileOf(agent);
			const selectKey = `${profile}\n${agent.id}`;
			const conversation = directByAgent.get(selectKey);
			const runtime = runtimeBySession[agent.sessionId];
			const question = pendingQuestion(runtime);
			const approval = pendingApproval(runtime);
			const convWaits = conversation !== undefined && waitsForPerson(conversation);
			// Nobody knows whether it has the person's message (#4301): the panel
			// says so, and it waits as its row in Work's list does, which a stopped
			// one's doesn't.
			const unconfirmed = conversation !== undefined && readerMessageUnconfirmed(conversation);
			const waits = needsPerson.has(agent.id) || convWaits
				|| unconfirmedWaits({ session: sessionOfState(displayStates[agent.id]) }, conversation);
			const waitingWords =
				question?.request.questions[0]?.question ??
				(approval
					? (approval.request.summary ?? approval.request.toolName)
					: undefined) ??
				(convWaits && !unconfirmed ? conversation.newest.text : undefined);
			const atMs =
				conversation?.newest.atMs ?? activityTimes.get(agent);
			const localRepoPath =
				agent.worktreePath && projectPaths.has(agent.projectId)
					? agent.worktreePath
					: projectPaths.get(agent.projectId);
			const runsOn = placeById.get(agent.id);
			return {
				id: agent.id,
				profile,
				selectKey,
				title: titleById.get(agent.id) ?? agent.name,
				provider: agent.provider,
				sessionId: agent.sessionId,
				...(agent.worktreePath ? { worktreePath: agent.worktreePath } : {}),
				...(localRepoPath ? { localRepoPath } : {}),
				displayState: displayStates[agent.id],
				waits,
				...(waitingWords ? { waitingWords } : {}),
				...(unconfirmed ? { unconfirmed: true as const } : {}),
				...(atMs === undefined ? {} : { atMs }),
				...(runsOn ? { runsOn } : {}),
			};
		});
	}, [
		managedAgents,
		managedIds,
		titles,
		places,
		direct.rows,
		runtimeBySession,
		needsPerson,
		activityTimes,
		projectPaths,
		displayStates,
	]);

	const githubTargetsKey = useMemo(() => {
		const matched = matchClaimsByAgent(allClaims, agentFacts);
		return JSON.stringify(collectTeamGithubTargets(matched, agentFacts));
	}, [allClaims, agentFacts]);

	const [refreshTick, setRefreshTick] = useState(0);
	const [runFacts, setRunFacts] = useState<{
		failedChecks: ReadonlySet<string>;
		reviews: ReadonlyMap<string, PullRequestReview>;
	}>();
	// Joining or leaving a job reuses this interval's answers, including pending reads.
	const runReads = useMemo(() => new Map<string, ReturnType<typeof readTeamAgentRun>>(), [refreshTick]);

	// Poll at most every 5 minutes while the Team tab is mounted and visible;
	// nothing runs when the tab is hidden or unmounted.
	useEffect(() => {
		const timer = setInterval(() => {
			if (
				typeof document !== "undefined" &&
				document.visibilityState === "hidden"
			) {
				return;
			}
			setRefreshTick((tick) => tick + 1);
		}, TEAM_GITHUB_REFRESH_MS);
		return () => clearInterval(timer);
	}, []);

	useEffect(() => {
		const targets = JSON.parse(githubTargetsKey) as ReturnType<
			typeof collectTeamGithubTargets
		>;
		for (const group of targets.issuesByRepo) {
			void workTeamGithubCache.ensureIssues(group.repoPath, group.numbers);
		}
		let current = true;
		const limit = createKeyedConcurrencyLimit(2);
		const failed = new Set<string>();
		const cleared = new Set<string>();
		const reviews = new Map<string, PullRequestReview>();
		void Promise.all(targets.branches.map(async ({ repoPath, branch, profile, id, repository }) => {
			const pr = await workTeamGithubCache.ensurePullRequest(repoPath, branch);
			if (!current || pr?.state !== "open" || !pr.url) return;
			const { url } = pr;
			if (pr.checks?.failed === 0) cleared.add(url);
			const key = JSON.stringify([profile, id, repository, url]);
			let read = runReads.get(key);
			if (!read) {
				read = limit(profile, () => readTeamAgentRun(id, profile, repository).catch(() => undefined));
				runReads.set(key, read);
			}
			const run = await read;
			if (run?.failedChecks?.includes(url)) failed.add(url);
			const review = run?.reviews?.get(url);
			if (review) reviews.set(url, review);
		})).then(() => {
			for (const url of cleared) failed.delete(url);
			if (current) setRunFacts({ failedChecks: failed, reviews });
		});
		return () => {
			current = false;
		};
	}, [githubTargetsKey, runReads]);

	const githubVersion = useSyncExternalStore(
		workTeamGithubCache.subscribe,
		workTeamGithubCache.getVersion,
		workTeamGithubCache.getVersion,
	);

	return useMemo(() => {
		void githubVersion;
		void dayStart;
		return buildWorkTeamJobs({
			agents: agentFacts,
			claims: allClaims,
			progress: items && { profile, items, project },
			...runFacts,
			github: {
				issue: (repoPath, number) =>
					workTeamGithubCache.peekIssue(repoPath, number),
				pullRequest: (repoPath, branch) =>
					workTeamGithubCache.peekPullRequest(repoPath, branch),
			},
			nowMs: Date.now(),
		});
	}, [agentFacts, allClaims, githubVersion, dayStart, runFacts, profile, items, project]);
}
