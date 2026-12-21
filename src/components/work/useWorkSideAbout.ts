import {
	useCallback,
	useEffect,
	useMemo,
	useState,
	useSyncExternalStore,
} from "react";
import { useAgentServerName } from "@/components/agents/useAgentRowFacts";
import { useProviderCatalog } from "@/components/agents/useProviderCatalog";
import { useEndedSessionRecovery } from "@/components/sessions/useEndedSessionRecovery";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentManagerBackendProfileId } from "@/lib/agents/agentChangeWatch";
import { agentRuntimeTransitionBackendProfileId } from "@/lib/agents/agentRuntimeProfileSwitch";
import { revealAgent } from "@/lib/agents/nextUpNavigation";
import { agentProviderCatalogSource } from "@/lib/agents/providerModelCatalogSource";
import { t } from "@/lib/i18n";
import type { DureAgentRuntimeLaunchSelectionV1 } from "@/lib/ipc/dureAgentRuntime";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import {
	readWorkClaims,
	workClaimUnsupported,
	type WorkClaimV1,
} from "@/lib/ipc/dureWorkClaims";
import { checkForAppUpdatesInSettings } from "@/lib/platform/updater";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import {
	type AboutLaunchFacts,
	inspectAgentLaunchSelection,
	resolveAboutLaunchFacts,
	resolveAboutSummary,
	updateAgentLaunchSelection,
} from "@/lib/work/workSideAbout";
import { matchClaimToAgent } from "@/lib/work/workSideTeam";
import {
	parseClaimIssueNumber,
	workTeamGithubCache,
} from "@/lib/work/workTeamGithub";
import { useStore } from "@/store";
import type { Agent } from "@/types";

type WorkSideAgentRunState = "working" | "resting" | "ended";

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

/** Model and Effort rows for About, driven directly by the owning backend's
 * runtime selection change (`transitionAgentRuntime`) and provider catalog —
 * works whether or not the agent has an open pane in Spaces. */
export function useWorkSideAboutLaunch(agent: Agent): {
	readonly facts: AboutLaunchFacts;
	readonly error?: string;
	readonly errorTitle?: string;
	readonly onOpenCatalog: () => void;
	readonly onSelectField: (
		field: "model" | "effort",
		value: string | null,
	) => Promise<void>;
	readonly onCheckUpdates: () => void;
} {
	const project = useStore((state) =>
		state.projects.find((each) => each.id === agent.projectId),
	);
	const accounts = useStore((state) => state.accounts);
	const storedSelection = useStore(
		(state) => state.agentRuntimeLaunchPresentation[agent.id]?.launchSelection,
	);
	const profileId = agentRuntimeTransitionBackendProfileId(agent, project);
	const editable = profileId !== undefined;

	const [inspectedSelection, setInspectedSelection] = useState<
		DureAgentRuntimeLaunchSelectionV1 | undefined
	>(undefined);
	const [switching, setSwitching] = useState(false);
	const [failure, setFailure] = useState<{
		error?: string;
		errorTitle?: string;
	}>({});

	useEffect(() => {
		setInspectedSelection(undefined);
		setFailure({});
		if (!profileId) return;
		let cancelled = false;
		void inspectAgentLaunchSelection(agent.id, profileId)
			.then((selection) => {
				if (!cancelled && selection) setInspectedSelection(selection);
			})
			.catch(() => {
				// Best-effort read; stored selection or Auto still applies.
			});
		return () => {
			cancelled = true;
		};
	}, [agent.id, profileId]);

	const catalogSource = useMemo(
		() =>
			editable ? agentProviderCatalogSource(agent, project, accounts) : undefined,
		[editable, agent, project, accounts],
	);
	const catalog = useProviderCatalog(catalogSource);

	const selection = storedSelection ?? inspectedSelection;
	const facts = useMemo(
		() =>
			resolveAboutLaunchFacts({
				provider: agent.provider,
				selection,
				catalog: catalog.catalog,
				catalogLoading: catalog.loading,
				catalogError: catalog.error,
				editable,
				busy: switching,
			}),
		[
			agent.provider,
			selection,
			catalog.catalog,
			catalog.loading,
			catalog.error,
			editable,
			switching,
		],
	);

	const onOpenCatalog = () => {
		void catalog.refresh();
	};

	const onSelectField = useCallback(
		async (field: "model" | "effort", value: string | null) => {
			if (!editable || switching) return;
			setSwitching(true);
			setFailure({});
			const outcome = await updateAgentLaunchSelection(agent.id, field, value);
			setSwitching(false);
			if (outcome.error) {
				setFailure(outcome);
			} else if (profileId) {
				void inspectAgentLaunchSelection(agent.id, profileId)
					.then((next) => {
						if (next) setInspectedSelection(next);
					})
					.catch(() => {});
			}
		},
		[agent.id, editable, switching, profileId],
	);

	const onCheckUpdates = useCallback(() => {
		void checkForAppUpdatesInSettings();
	}, []);

	return {
		facts,
		error: failure.error,
		errorTitle: failure.errorTitle,
		onOpenCatalog,
		onSelectField,
		onCheckUpdates,
	};
}

/** Whether the agent is actively working (Stop asks once), resting (Stop runs
 * at once), or ended (Resume takes Stop's place). */
export function useWorkSideAgentRunState(agent: Agent): WorkSideAgentRunState {
	const displayState = useAgentAttention(
		(state) => state.displayStates[agent.id],
	);
	const lifecycle = useStore(
		(state) => state.sessionAgentRuntimeState[agent.sessionId]?.lifecycle,
	);
	if (displayState === "exited" || lifecycle === "exited") return "ended";
	if (displayState === "working") return "working";
	return "resting";
}

/** Existing resume action for an ended/stopped agent, working with or without
 * an open pane. */
export function useWorkSideResume(agent: Agent): () => Promise<void> {
	const selectConversation = useWorkConversationStore((state) => state.select);
	const profile = agentManagerBackendProfileId(agent) ?? LOCAL_BACKEND_PROFILE;
	const { recovery } = useEndedSessionRecovery(agent, {
		showAgent: (id) => selectConversation(`${profile}\n${id}`),
		signIn: () => void revealAgent(agent.id),
		close: () => {},
	});
	return recovery.resume;
}
