import {
	useCallback,
	useEffect,
	useMemo,
	useState,
	useSyncExternalStore,
} from "react";
import { useAgentServerName } from "@/components/agents/useAgentRowFacts";
import { useAgentRuntimeReplacing } from "@/components/work/useAgentRuntimeReplacing";
import { useProviderCatalog } from "@/components/agents/useProviderCatalog";
import { agentLoginAccount } from "@/lib/agents/agentAccountChoices";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import {
	AmbiguousAgentRuntimeTargetError,
	agentTargetBackendProfileId,
} from "@/lib/agents/agentBackendProfile";
import { agentManagerBackendProfileId } from "@/lib/agents/agentChangeWatch";
import {
	applyWaitingChangeNow,
	removeFromWaitingChange,
	type WaitingChangeTarget,
} from "@/lib/agents/agentRuntimeAtRestActions";
import { pendingLaunchSelectionChange } from "@/lib/agents/agentRuntimeLaunchSelectionChange";
import { agentRuntimeLaunchFailure } from "@/lib/agents/agentRuntimeLaunchSelection";
import { agentRuntimeTransitionBackendProfileId } from "@/lib/agents/agentRuntimeProfileSwitch";
import { agentProviderCatalogSource } from "@/lib/agents/providerModelCatalogSource";
import { t } from "@/lib/i18n";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import {
	readWorkClaims,
	workClaimUnsupported,
	type WorkClaimV1,
} from "@/lib/ipc/dureWorkClaims";
import { useBackendStart, useReadAtBackendStart } from "@/lib/platform/previousBackend";
import { appKeepsRemoteSession } from "@/lib/sessions/launch/managedAgentFirstStart";
import { stopManagedAgentProvider } from "@/lib/sessions/managed/managedAgentStop";
import { checkForAppUpdatesInSettings } from "@/lib/platform/updater";
import {
	type AboutComputerChoice,
	type AboutLaunchFacts,
	type InspectedAgentLaunchSelection,
	inspectAgentLaunchSelection,
	resolveAboutActionTarget,
	resolveAboutLaunchFacts,
	resolveAboutSummary,
	stopAndKeepAgent,
	updateAgentLaunchSelection,
} from "@/lib/work/workSideAbout";
import { matchClaimToAgent } from "@/lib/work/workSideTeam";
import {
	parseClaimIssueNumber,
	workTeamGithubCache,
} from "@/lib/work/workTeamGithub";
import { useStore } from "@/store";
import type { AccountProfile, Agent } from "@/types";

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
	const projects = useStore((state) => state.projects);
	const profile = agentTargetBackendProfileId(agent, projects);
	const localRepoPath = useMemo(() => {
		const project = projects.find((each) => each.id === agent.projectId);
		if (project?.kind !== "local" || !project.path) return undefined;
		return agent.worktreePath || project.path;
	}, [projects, agent.projectId, agent.worktreePath]);

	const { sessionId, worktreePath } = agent;
	const [claim, setClaim] = useState<WorkClaimV1 | undefined>(undefined);
	const [claimFailed, setClaimFailed] = useState(false);
	const [reads, setReads] = useState(0);
	useReadAtBackendStart(profile, claimFailed, () => setReads((read) => read + 1));

	useEffect(() => {
		let cancelled = false;
		setClaim(undefined);
		setClaimFailed(false);
		if (!profile) return;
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
				setClaimFailed(true);
			});
		return () => {
			cancelled = true;
		};
	}, [profile, sessionId, worktreePath, reads]);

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

export type AboutLaunchSelectResult =
	| { readonly kind: "done" }
	| {
			readonly kind: "choose_computer";
			readonly choices: readonly AboutComputerChoice[];
	  };

/** Model and Effort rows for About, driven by the launch selection change the
 * pane's pills share and the owning backend's provider catalog — works whether
 * or not the agent has an open pane in Spaces. A working agent's change is
 * kept until it rests: `kept` is that change, `onCancelKept` drops it and
 * `onApplyKept` applies it at once, as the pane's two acts for it do. */
export function useWorkSideAboutLaunch(
	agent: Agent,
	selectedBackendProfileId?: string,
): {
	readonly facts: AboutLaunchFacts;
	readonly currentModel: string | null;
	readonly computerChoices?: readonly AboutComputerChoice[];
	readonly duplicateTarget: boolean;
	readonly kept?: ReturnType<typeof pendingLaunchSelectionChange>;
	readonly onApplyKept: () => void;
	readonly onCancelKept: () => void;
	/** An act on the kept change runs, or the change is being applied. */
	readonly keptBusy: boolean;
	readonly error?: string;
	readonly errorTitle?: string;
	readonly onOpenCatalog: () => void;
	readonly signInAccount?: AccountProfile;
	readonly onSelectField: (
		field: "model" | "effort",
		value: string | null,
		overrideBackendProfileId?: string,
	) => Promise<AboutLaunchSelectResult>;
	readonly onCheckUpdates: () => void;
} {
	const agents = useStore((state) => state.agents);
	const projects = useStore((state) => state.projects);
	const sshHosts = useStore((state) => state.sshHosts);
	const project = useMemo(
		() => projects.find((each) => each.id === agent.projectId),
		[projects, agent.projectId],
	);
	const accounts = useStore((state) => state.accounts);
	const profileId =
		selectedBackendProfileId ??
		agentRuntimeTransitionBackendProfileId(agent, project);
	const launchTarget = useMemo(
		() =>
			resolveAboutActionTarget({
				agent,
				agents,
				projects,
				sshHosts,
				overrideBackendProfileId: selectedBackendProfileId,
				requireTransitionRoute: true,
			}),
		[agent, agents, projects, sshHosts, selectedBackendProfileId],
	);
	const readTarget = useMemo(
		() =>
			resolveAboutActionTarget({
				agent,
				agents,
				projects,
				sshHosts,
				overrideBackendProfileId: selectedBackendProfileId,
				requireTransitionRoute: false,
			}),
		[agent, agents, projects, sshHosts, selectedBackendProfileId],
	);
	const resolvedProfileId =
		launchTarget.kind === "resolved" ? launchTarget.backendProfileId : undefined;
	const resolvedAgent = useMemo(() => {
		if (!resolvedProfileId) return agent;
		if (agentRuntimeTransitionBackendProfileId(agent, project) === resolvedProfileId) {
			return agent;
		}
		return (
			agents.find(
				(candidate) =>
					candidate.id === agent.id &&
					agentTargetBackendProfileId(candidate, projects) === resolvedProfileId,
			) ?? agent
		);
	}, [agent, agents, project, projects, resolvedProfileId]);
	const resolvedProject = useMemo(
		() => projects.find((each) => each.id === resolvedAgent.projectId),
		[projects, resolvedAgent.projectId],
	);
	// Preserve read-only cached facts on a unique non-editable target (matching
	// its own backend profile) without granting writes or exposing a namesake.
	const expectedProfileId =
		resolvedProfileId ??
		(readTarget.kind === "resolved" ? readTarget.backendProfileId : undefined);
	const storedSelection = useStore((state) => {
		const presentation = state.agentRuntimeLaunchPresentation[agent.id];
		if (!presentation || expectedProfileId === undefined) return undefined;
		if (presentation.routeAuthority.profileId !== expectedProfileId) {
			return undefined;
		}
		return presentation.launchSelection;
	});
	const editable =
		profileId !== undefined || launchTarget.kind === "choose_computer";

	const [inspected, setInspected] = useState<
		InspectedAgentLaunchSelection | undefined
	>(undefined);
	const [ownSwitching, setSwitching] = useState(false);
	const replacing = useAgentRuntimeReplacing(resolvedAgent);
	const switching = ownSwitching || replacing;
	const [failure, setFailure] = useState<{
		error?: string;
		errorTitle?: string;
	}>({});

	const [inspectFailed, setInspectFailed] = useState(false);
	const [inspections, setInspections] = useState(0);
	useReadAtBackendStart(resolvedProfileId, inspectFailed, () => setInspections((read) => read + 1));
	const start = useBackendStart(resolvedProfileId);
	// A backend that is up and fails this read leaves Auto and the choice.
	const unread = start === "starting" || start === "failed";
	useEffect(() => {
		setInspected(undefined);
		setInspectFailed(false);
		setFailure({});
		if (!resolvedProfileId) return;
		let cancelled = false;
		void inspectAgentLaunchSelection(agent.id, resolvedProfileId)
			.then((result) => {
				if (!cancelled && result) setInspected(result);
			})
			.catch(() => {
				// Best-effort read; stored selection or Auto still applies.
				if (!cancelled) setInspectFailed(true);
			});
		return () => {
			cancelled = true;
		};
	}, [agent.id, agent.sessionId, resolvedProfileId, inspections]);

	const catalogSource = useMemo(
		() =>
			resolvedProfileId !== undefined
				? agentProviderCatalogSource(resolvedAgent, resolvedProject, accounts)
				: undefined,
		[resolvedProfileId, resolvedAgent, resolvedProject, accounts],
	);
	const catalog = useProviderCatalog(catalogSource);

	const selection = storedSelection ?? inspected?.launchSelection;
	// The store's entry, whatever copy of the agent this surface was given.
	const storedAgent = useMemo(
		() =>
			agents.find(
				(each) =>
					each.id === resolvedAgent.id &&
					each.sessionId === resolvedAgent.sessionId,
			),
		[agents, resolvedAgent.id, resolvedAgent.sessionId],
	);
	const kept = useMemo(
		() => pendingLaunchSelectionChange(storedAgent, selection),
		[storedAgent, selection],
	);
	const signInAccount = useMemo(
		() => agentLoginAccount(resolvedAgent, resolvedProject, accounts),
		[resolvedAgent, resolvedProject, accounts],
	);
	const facts = useMemo(
		() =>
			resolveAboutLaunchFacts({
				provider: agent.provider,
				selection,
				kept: kept?.selection,
				catalog: catalog.catalog,
				catalogLoading: catalog.loading,
				catalogError: catalog.error,
				catalogFailure: catalog.failure,
				catalogRemote:
					resolvedProfileId !== undefined &&
					resolvedProfileId !== LOCAL_BACKEND_PROFILE,
				editable,
				busy: switching,
				unread,
			}),
		[
			agent.provider,
			selection,
			kept?.selection,
			catalog.catalog,
			catalog.loading,
			catalog.error,
			catalog.failure,
			resolvedProfileId,
			editable,
			switching,
			unread,
		],
	);

	const onOpenCatalog = () => {
		if (!resolvedProfileId) return;
		void catalog.refresh();
	};

	const onSelectField = useCallback(
		async (
			field: "model" | "effort",
			value: string | null,
			overrideBackendProfileId?: string,
		): Promise<AboutLaunchSelectResult> => {
			if (!editable || switching) return { kind: "done" };
			const state = useStore.getState();
			const target = resolveAboutActionTarget({
				agent,
				agents: state.agents,
				projects: state.projects,
				sshHosts: state.sshHosts,
				overrideBackendProfileId:
					overrideBackendProfileId ?? selectedBackendProfileId,
				requireTransitionRoute: true,
			});
			if (target.kind === "choose_computer") {
				setFailure({});
				return { kind: "choose_computer", choices: target.choices };
			}
			if (target.kind === "duplicate_target") {
				setFailure({
					error: t("work.side.about.duplicateTarget"),
					errorTitle: "client_agent_runtime_transition_conflict",
				});
				return { kind: "done" };
			}
			if (target.kind === "unavailable") {
				return { kind: "done" };
			}
			setSwitching(true);
			setFailure({});
			const expectedRouteAuthority =
				inspected?.routeAuthority.profileId === target.backendProfileId
					? inspected.routeAuthority
					: undefined;
			const outcome = await updateAgentLaunchSelection(agent.id, field, value, {
				backendProfileId: target.backendProfileId,
				...(expectedRouteAuthority ? { expectedRouteAuthority } : {}),
			});
			setSwitching(false);
			if (outcome.error) {
				setFailure(outcome);
			} else {
				void inspectAgentLaunchSelection(agent.id, target.backendProfileId)
					.then((next) => {
						if (next) setInspected(next);
					})
					.catch(() => {});
			}
			return { kind: "done" };
		},
		[
			agent,
			editable,
			switching,
			selectedBackendProfileId,
			inspected?.routeAuthority,
		],
	);

	const onCheckUpdates = useCallback(() => {
		void checkForAppUpdatesInSettings();
	}, []);

	const actOnKept = useCallback(
		(act: (target: WaitingChangeTarget) => Promise<unknown>) => {
			// One act at a time, and none while the change is being applied:
			// a second click asks for nothing.
			if (!kept || switching) return;
			setSwitching(true);
			setFailure({});
			void Promise.resolve()
				.then(() =>
					act({
						agentId: agent.id,
						...(resolvedProfileId !== undefined && {
							backendProfileId: resolvedProfileId,
						}),
					}),
				)
				.catch((error) => {
					const failure = agentRuntimeLaunchFailure(error);
					setFailure({ error: failure.message, errorTitle: failure.detail });
				})
				.finally(() => setSwitching(false));
		},
		[agent.id, kept, resolvedProfileId, switching],
	);
	const onCancelKept = useCallback(
		() => actOnKept((target) => removeFromWaitingChange(target, "settings")),
		[actOnKept],
	);
	const onApplyKept = useCallback(
		() => actOnKept((target) => applyWaitingChangeNow(target)),
		[actOnKept],
	);

	return {
		facts,
		currentModel: selection?.model ?? null,
		computerChoices:
			launchTarget.kind === "choose_computer"
				? launchTarget.choices
				: undefined,
		duplicateTarget:
			profileId !== undefined && launchTarget.kind === "duplicate_target",
		...(kept ? { kept } : {}),
		onApplyKept,
		onCancelKept,
		keptBusy: switching,
		error: failure.error,
		errorTitle: failure.errorTitle,
		onOpenCatalog,
		signInAccount,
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

export type AboutStopOutcome =
	| { readonly kind: "stopped"; readonly alreadyStopped: boolean }
	| {
			readonly kind: "choose_computer";
			readonly choices: readonly AboutComputerChoice[];
	  };

/** Stops an app-managed SSH session directly. For a backend agent, uses
 * its exact owning backend, returning `"choose_computer"`
 * when the agent is missing a backend profile and distinct candidate computers
 * exist, or throwing on a true same-computer duplicate without touching either
 * agent. */
export function useWorkSideStop(
	agent: Agent,
): (overrideBackendProfileId?: string) => Promise<AboutStopOutcome> {
	return useCallback(
		async (overrideBackendProfileId?: string): Promise<AboutStopOutcome> => {
			const state = useStore.getState();
			const target = resolveAboutActionTarget({
				agent,
				agents: state.agents,
				projects: state.projects,
				sshHosts: state.sshHosts,
				overrideBackendProfileId,
			});
			if (target.kind === "choose_computer") {
				return { kind: "choose_computer", choices: target.choices };
			}
			if (target.kind === "duplicate_target") {
				throw new AmbiguousAgentRuntimeTargetError();
			}
			if (target.kind === "unavailable") {
				// Only the app owns this session. Stop its exact SSH create
				// chain, leaving the registration in Work for Resume.
				if (appKeepsRemoteSession(agent) && state.agents.includes(agent)) {
					await stopManagedAgentProvider(agent);
					return { kind: "stopped", alreadyStopped: false };
				}
				throw new Error(t("work.side.about.stopFailed"));
			}
			const result = await stopAndKeepAgent(agent, undefined, {
				backendProfileId: target.backendProfileId,
			});
			return { kind: "stopped", alreadyStopped: result.alreadyStopped };
		},
		[agent],
	);
}
