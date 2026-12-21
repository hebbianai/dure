import { useEffect, useMemo, useState, useSyncExternalStore } from "react";
import { useAgentServerName } from "@/components/agents/useAgentRowFacts";
import { useAgentRevealTargets } from "@/components/agents/useNextUp";
import { useAgentPaneLaunchSelection } from "@/components/workspace/useAgentSessionWindowLaunchSelection";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentManagerBackendProfileId } from "@/lib/agents/agentChangeWatch";
import { t } from "@/lib/i18n";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import {
	readWorkClaims,
	workClaimUnsupported,
	type WorkClaimV1,
} from "@/lib/ipc/dureWorkClaims";
import {
	type AboutLaunchFacts,
	resolveAboutLaunchFacts,
	resolveAboutSummary,
} from "@/lib/work/workSideAbout";
import { matchClaimToAgent } from "@/lib/work/workSideTeam";
import {
	parseClaimIssueNumber,
	workTeamGithubCache,
} from "@/lib/work/workTeamGithub";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** This computer, or the server the agent runs on by its name. */
export function useWorkSideRunsOn(agent: Agent): string {
	const server = useAgentServerName(agent.id);
	const onServer = useStore((state) => {
		const backend = agentManagerBackendProfileId(agent);
		return (
			state.projects.find((project) => project.id === agent.projectId)
				?.sshHostId !== undefined ||
			(backend !== undefined && backend !== LOCAL_BACKEND_PROFILE)
		);
	});
	return onServer && server ? server : t("common.backend.thisComputer");
}

/** One-line task summary for About: the agent's claimed issue title (sharing
 * Team's 5-minute GitHub cache) or its claim note; absent when unknown. */
export function useWorkSideAboutSummary(agent: Agent): string | undefined {
	const profile = agentManagerBackendProfileId(agent) ?? LOCAL_BACKEND_PROFILE;
	const localRepoPath = useStore((state) => {
		const project = state.projects.find((each) => each.id === agent.projectId);
		if (project?.kind !== "local" || !project.path) return undefined;
		return agent.worktreePath || project.path;
	});

	const { sessionId, worktreePath } = agent;
	const [claim, setClaim] = useState<WorkClaimV1 | undefined>(undefined);

	useEffect(() => {
		let cancelled = false;
		setClaim(undefined);
		const target = {
			sessionId,
			...(worktreePath ? { worktreePath } : {}),
		};
		void readWorkClaims(profile)
			.then((result) => {
				if (cancelled) return;
				let best: { claim: WorkClaimV1; updatedAtMs: number } | undefined;
				for (const record of result.claims) {
					if (!matchClaimToAgent(record.claim, [target])) continue;
					if (!best || record.updatedAtMs >= best.updatedAtMs) {
						best = { claim: record.claim, updatedAtMs: record.updatedAtMs };
					}
				}
				setClaim(best?.claim);
			})
			.catch((error) => {
				if (cancelled || workClaimUnsupported(error)) return;
				setClaim(undefined);
			});
		return () => {
			cancelled = true;
		};
	}, [profile, sessionId, worktreePath]);

	const issueNumber = parseClaimIssueNumber(claim?.issue);

	useEffect(() => {
		if (!localRepoPath || issueNumber === undefined) return;
		void workTeamGithubCache.ensureIssues(localRepoPath, [issueNumber]);
	}, [localRepoPath, issueNumber]);

	const githubVersion = useSyncExternalStore(
		workTeamGithubCache.subscribe,
		workTeamGithubCache.getVersion,
		workTeamGithubCache.getVersion,
	);

	return useMemo(() => {
		void githubVersion;
		const issue =
			localRepoPath && issueNumber !== undefined
				? workTeamGithubCache.peekIssue(localRepoPath, issueNumber)
				: undefined;
		return resolveAboutSummary({ claim, issue });
	}, [claim, localRepoPath, issueNumber, githubVersion]);
}

/** Model and Effort rows for About: interactive pickers when the agent's pane
 * is open in this window, plain text from the store's last committed launch
 * selection otherwise, and omitted when unknown. */
export function useWorkSideAboutLaunch(agent: Agent): {
	readonly facts: AboutLaunchFacts;
	readonly run:
		| NonNullable<ReturnType<typeof useAgentPaneLaunchSelection>>["run"]
		| undefined;
	readonly catalogOffered: boolean;
} {
	const agentIds = useMemo(() => [agent.id], [agent.id]);
	const target = useAgentRevealTargets(agentIds).get(agent.id);
	const paneId = target?.kind === "pane" ? target.panelId : undefined;
	const surface = useAgentPaneLaunchSelection(paneId);
	const fallbackSelection = useStore(
		(state) => state.agentRuntimeLaunchPresentation[agent.id]?.launchSelection,
	);

	const facts = useMemo(
		() =>
			resolveAboutLaunchFacts({
				presentation: surface?.presentation,
				fallbackSelection,
			}),
		[surface?.presentation, fallbackSelection],
	);

	return {
		facts,
		run: surface?.run,
		catalogOffered: surface?.presentation.catalog.offered === true,
	};
}

/** True when the agent's session is live and can be stopped-and-kept. */
export function useWorkSideCanStop(agent: Agent): boolean {
	const displayState = useAgentAttention(
		(state) => state.displayStates[agent.id],
	);
	const lifecycle = useStore(
		(state) => state.sessionAgentRuntimeState[agent.sessionId]?.lifecycle,
	);
	return displayState !== "exited" && lifecycle !== "exited";
}
