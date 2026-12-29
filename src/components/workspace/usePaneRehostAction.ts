/** Owns pane-header Host replacement actions. Refresh resumes an exact
 * conversation on a new Host. An agent on an older Dure than its backend's,
 * on this computer or a server, is handed to the Update agents run, which
 * restarts it between turns; another SSH agent or a plain terminal rehosts
 * through its shared workflow. */

import { isActiveProvider } from "@/lib/agents/providerCatalog";
import type { IDockviewPanelHeaderProps } from "dockview-react";
import type { MutableRefObject } from "react";
import { useCallback } from "react";
import { usePaneAgentUpdate } from "@/components/agents/useAgentUpdate";
import { usePaneActionPending } from "@/components/workspace/useNamedPaneAction";
import { usePaneActions } from "@/components/workspace/usePaneActions";
import { useFinishAgentRestart } from "@/components/agents/useFinishAgentRestart";
import { refreshAfterFailedRehost } from "@/lib/agents/terminalLaunchPresentation";
import { clearRestartToast, sayRestart } from "@/lib/agents/agentRestartToast";
import { agentRuntimePaneActionOwnerKey } from "@/lib/agents/agentRuntimePaneAction";
import { agentUpdateStateValue } from "@/lib/agents/agentUpdate";
import { agentUpdateBackend } from "@/lib/agents/agentUpdateBackend";
import { agentPaneRowText } from "@/lib/agents/agentUpdateText";
import { addAgentUpdate } from "@/lib/agents/agentUpdateRun";
import {
	isConversationHeldElsewhere,
	ManagedCreateRetrySameError,
} from "@/lib/hmux/managed/managedCreateResolution";
import {
	createManagedRefreshTiming,
	type ManagedCreateDiagnostics,
} from "@/lib/hmux/managed/managedRefreshTiming";
import { t } from "@/lib/i18n";
import { managedAgentBuildRehostSource } from "@/lib/sessions/managed/managedBuildRehostAuthority";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import { recoverManagedConversationPane } from "@/lib/sessions/managed/managedConversationRecovery";
import { hmuxPaneConversationId, type TerminalPaneBindingV1 } from "@/lib/terminal/terminalBinding";
import { terminalRuntimePresentationOwnerKey } from "@/lib/terminal/terminalRuntimePresentationOwner";
import { showErrorToast, showToast } from "@/lib/toast";
import {
	definePaneAction,
	type PaneActionExecution,
} from "@/lib/workspace/pane/paneAction";
import {
	executeLocalHmuxPaneRehost,
	type LocalHmuxPaneParameters,
	localHmuxRehostWorkflow,
} from "@/lib/workspace/pane/paneHmuxRehostAction";
import {
	rehostPaneOnCurrentBuild,
	runPaneRehost,
} from "@/lib/workspace/pane/paneRehost";
import { type Agent, PROVIDERS } from "@/types";

export interface PaneRehostAction {
	/** 이 pane에 재호스트 경로가 하나라도 있는가 — 메뉴 항목의 존재 조건. */
	rehostAvailable: boolean;
	rehostBusy: boolean;
	/** "Update to <release>" for a local agent, else Rehost on current build. */
	rehostLabel: string;
	rehostToCurrentBuild: () => void;
	refreshConversation: (() => void) | undefined;
	refreshDisabled: boolean;
}

/** `retry_same` promises that replaying the exact request is safe: the backend
 * ledger resolves the same idempotent identity. Refresh derives that request
 * from the unchanged pane, so the user can simply run it again. The code alone
 * cannot tell a busy store from a source Host that refuses attach, so the
 * backend's detail travels with it. */
function refreshFailureMessage(error: unknown): string {
	if (isConversationHeldElsewhere(error)) {
		return t("terminal.recovery.heldElsewhere");
	}
	return error instanceof ManagedCreateRetrySameError
		? t("workspace.refresh.retryable", { cause: retrySameCause(error) })
		: t("workspace.refresh.failed", { error: String(error) });
}

function retrySameCause(error: ManagedCreateRetrySameError): string {
	const code = error.backendCode;
	const detail = error.message.trim();
	if (!detail || detail === code) return code;
	return detail.startsWith(code) ? detail : `${code}: ${detail}`;
}

export function usePaneRehostAction<Params extends LocalHmuxPaneParameters>({
	agent,
	api,
	commitWorkspaceLayout,
	hmuxBinding,
	paneParamsRef,
}: {
	agent: Agent | undefined;
	api: IDockviewPanelHeaderProps["api"];
	commitWorkspaceLayout: (() => boolean) | undefined;
	hmuxBinding: TerminalPaneBindingV1 | undefined;
	paneParamsRef: MutableRefObject<Params>;
}): PaneRehostAction {
	const active = !agent || isActiveProvider(agent.provider);
	const restart = useFinishAgentRestart(active ? agent : undefined);
	const rehostBusy = usePaneActionPending(api.id, "rehost") && !restart;
	const localPaneRehost = agent
		? undefined
		: localHmuxRehostWorkflow(hmuxBinding);
	const agentSource =
		active && agent && hmuxBinding?.runtime === "hmux_managed_v1"
			? managedAgentBuildRehostSource(agent)
			: undefined;
	const localAgent =
		agentSource !== undefined && hmuxBinding?.source === "local";
	// An agent moves to the release its backend installed through the Update
	// agents run, offered while it runs an older one and the run doesn't have
	// it in hand already; Refresh restarts a local one now. The named action
	// still answers with the row while the run has it. An SSH agent the run
	// refused has no Refresh, so it keeps the build rehost, as other SSH
	// agents and plain terminals do.
	const paneUpdate = usePaneAgentUpdate(agent?.id);
	const handoff =
		active && (localAgent || paneUpdate.refused === undefined)
			? (paneUpdate.offer ?? paneUpdate.held)
			: undefined;
	const updateCandidate = handoff && paneUpdate.offer;
	// While the run restarts it, Refresh would race that restart.
	const runRestarts = paneUpdate.held?.state.kind === "updating";
	const buildRehostSource = localAgent
		? undefined
		: agent
			? agentSource
			: hmuxBinding?.runtime === "hmux_managed_v1" &&
					hmuxBinding.source === "ssh"
				? hmuxBinding
				: undefined;
	const refreshAvailable = Boolean(
		agent && localAgent && PROVIDERS[agent.provider].resumeId,
	);
	const conversationId = agent ? managedConversationId(agent) : undefined;

	const persistLocalRehostParameters = useCallback(
		(next: LocalHmuxPaneParameters) => {
			paneParamsRef.current = next as Params;
			api.updateParameters(next);
			return Boolean(commitWorkspaceLayout?.());
		},
		[api, commitWorkspaceLayout, paneParamsRef],
	);

	const executeRehost = useCallback(
		async (
			action: "rehost" | "refresh" = "rehost",
			diagnostics?: ManagedCreateDiagnostics,
			reportRefresh?: (outcome: PaneActionExecution["outcome"] | "fallback") => void,
		): Promise<PaneActionExecution> => {
			// Both entry points replace the Host and share one pane progress owner.
			if (action === "refresh") {
				if (restart) {
					const result = await restart.refresh();
					if (result) {
						reportRefresh?.(result.outcome);
						return result;
					}
					// The held operation cleared on this same session. Honor
					// Refresh normally, without announcing the stale operation.
					if (!refreshAvailable || !conversationId || runRestarts)
						return { outcome: "unchanged" };
					reportRefresh?.("fallback");
				}
				if (!refreshAvailable || !agent || !conversationId) {
					throw new Error("managed exact resume launch target is unavailable");
				}
				await runPaneRehost(api.id, () =>
					recoverManagedConversationPane(
						agent.id,
						api.id,
						conversationId,
						diagnostics,
					),
				);
				if (!restart) reportRefresh?.("applied");
				return { outcome: "applied" };
			}
			if (handoff) {
				// The run is the only sender of the restart: the agent still runs
				// the old release when this answers.
				return {
					outcome: "pending",
					value: agentUpdateStateValue(
						addAgentUpdate(handoff, agentUpdateBackend),
					),
				};
			}
			if (localPaneRehost && hmuxBinding) {
				await runPaneRehost(api.id, () =>
					executeLocalHmuxPaneRehost({
						panelId: api.id,
						component: api.component,
						binding: hmuxBinding,
						readParameters: () => paneParamsRef.current,
						persistParameters: persistLocalRehostParameters,
					}),
				);
				return { outcome: "applied" };
			}
			if (!buildRehostSource) {
				throw new Error("Hmux pane rehost action is unavailable");
			}
			try {
				await rehostPaneOnCurrentBuild(buildRehostSource, api.id);
			} catch (error) {
				if (agent) refreshAfterFailedRehost(agent);
				throw error;
			}
			return { outcome: "applied" };
		},
		[
			agent,
			api.id,
			api.component,
			buildRehostSource,
			conversationId,
			hmuxBinding,
			localPaneRehost,
			persistLocalRehostParameters,
			refreshAvailable,
			runRestarts,
			restart,
			handoff,
		],
	);

	const runFromUi = useCallback(
		async (action: "rehost" | "refresh") => {
			let restarting = action === "rehost" || !!restart;
			try {
				if (action === "rehost" && handoff) {
					// What the run's row says when it takes the agent.
					const handed = addAgentUpdate(handoff, agentUpdateBackend);
					showToast(
						handed.kind === "waiting"
							? agentPaneRowText(handoff, handed)
							: t("agents.update.betweenTurns"),
						{ paneId: api.id },
					);
					return;
				}
				if (action === "refresh") {
					const refreshed = await executeRehost(action, undefined, (outcome) => {
						if (outcome === "fallback") {
							restarting = false;
							return;
						}
						if (outcome === "unchanged" || !agent) return;
						const text = outcome === "pending"
							? restart?.text ?? t("agents.restart.restarting")
							: t("workspace.refresh.success");
						if (restart) sayRestart(agent.id, text, api.id);
						else showToast(text, { paneId: api.id });
					});
					// The agent runs again without the restart: what an earlier press
					// said of it no longer holds.
					if (refreshed.outcome === "applied" && !restarting && agent)
						clearRestartToast(agent.id);
					return;
				}
				await executeRehost(action);
				if (agent) clearRestartToast(agent.id);
				showToast(t("workspace.rehost.success"), { paneId: api.id });
			} catch (error) {
				// Refresh already has an exact conversation target. A failed launch
				// does not invalidate that choice or request another history picker.
				const message = restarting
					? t("agents.restart.finishFailed", { error: String(error) })
					: refreshFailureMessage(error);
				if (restarting && agent)
					sayRestart(agent.id, message, api.id, true);
				else showErrorToast(message, { paneId: api.id });
			}
		},
		[agent, api.id, executeRehost, handoff, restart],
	);

	const rehostAvailable =
		Boolean(localPaneRehost) ||
		Boolean(buildRehostSource) ||
		Boolean(updateCandidate);
	usePaneActions(
		agent
			? agentRuntimePaneActionOwnerKey(agent)
			: hmuxBinding ? JSON.stringify([
				terminalRuntimePresentationOwnerKey(hmuxBinding),
				hmuxPaneConversationId(hmuxBinding),
			]) : undefined,
		(restart || rehostAvailable || handoff || refreshAvailable) && !rehostBusy ? {
			paneId: api.id,
			actions: {
				...(!restart && (rehostAvailable || handoff)
					? {
							rehost: definePaneAction(
								{
									description:
										"Move the pane to a Host on the installed Dure. An agent on an older Dure than its backend's is handed to Update agents, which restarts it between turns; the answer is pending, with its state.",
									parameters: {},
								},
								() => executeRehost(),
							),
						}
					: {}),
				...(restart || (refreshAvailable && conversationId && !runRestarts)
					? {
							refresh: definePaneAction(
								{
									description: "Resume the exact conversation on a new Host.",
									parameters: {
										brokerTiming: {
											type: "boolean",
											description:
												"Return bounded frontend timing and record runtime broker timing for this request (local Unix only).",
										},
									},
								},
								async (input) => {
									const timing =
										input.brokerTiming === true
											? createManagedRefreshTiming()
											: undefined;
									const result = await executeRehost(
										"refresh",
										timing ? { brokerTiming: true, timing } : undefined,
									);
									timing?.mark("action.complete");
									return {
										...result,
										...(timing ? { value: { timing: timing.snapshot() } } : {}),
									};
								},
							),
						}
					: {}),
			},
		} : undefined,
	);

	return {
		rehostAvailable: !restart && rehostAvailable,
		rehostBusy,
		rehostLabel: updateCandidate
			? t("agents.update.paneAction", { version: updateCandidate.toVersion })
			: t("workspace.rehost.action"),
		rehostToCurrentBuild: () => void runFromUi("rehost"),
		refreshConversation: restart || refreshAvailable
			? () => void runFromUi("refresh")
			: undefined,
		refreshDisabled: !restart && (!conversationId || runRestarts),
	};
}
