/** Owns pane-header Host replacement actions. Refresh resumes an exact
 * conversation on a new Host. A local agent on an older Dure updates through
 * Update agents' guarded restart; an SSH agent or a plain terminal rehosts
 * through its shared workflow. */

import type { IDockviewPanelHeaderProps } from "dockview-react";
import type { MutableRefObject } from "react";
import { useCallback } from "react";
import { usePaneAgentUpdate } from "@/components/agents/useAgentUpdate";
import { usePaneActionPending } from "@/components/workspace/useNamedPaneAction";
import { usePaneActions } from "@/components/workspace/usePaneActions";
import { agentRuntimePaneActionOwnerKey } from "@/lib/agents/agentRuntimePaneAction";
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
import { definePaneAction } from "@/lib/workspace/pane/paneAction";
import {
	executeLocalHmuxPaneRehost,
	type LocalHmuxPaneParameters,
	localHmuxRehostWorkflow,
} from "@/lib/workspace/pane/paneHmuxRehostAction";
import { requestManagedRecovery } from "@/lib/workspace/pane/paneMenuSignals";
import {
	PaneAgentUpdateError,
	rehostPaneOnCurrentBuild,
	runPaneRehost,
	updatePaneAgent,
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
	const rehostBusy = usePaneActionPending(api.id, "rehost");
	const localPaneRehost = agent
		? undefined
		: localHmuxRehostWorkflow(hmuxBinding);
	const agentSource =
		agent && hmuxBinding?.runtime === "hmux_managed_v1"
			? managedAgentBuildRehostSource(agent)
			: undefined;
	const localAgent =
		agentSource !== undefined && hmuxBinding?.source === "local";
	// A local agent moves to the installed release through Update agents'
	// guarded restart, offered while it runs an older one and the run doesn't
	// have it in hand already; Refresh restarts it now. SSH agents and plain
	// terminals keep the build rehost.
	const { offer: updateOffer } = usePaneAgentUpdate(agent?.id);
	const updateCandidate = localAgent ? updateOffer : undefined;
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
		) => {
			// Both entry points replace the Host and share one pane progress owner.
			if (action === "refresh") {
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
				return;
			}
			if (updateCandidate) {
				await updatePaneAgent(updateCandidate, api.id);
				return;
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
				return;
			}
			if (!buildRehostSource) {
				throw new Error("Hmux pane rehost action is unavailable");
			}
			await rehostPaneOnCurrentBuild(buildRehostSource, api.id);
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
			updateCandidate,
		],
	);

	const runFromUi = useCallback(
		async (action: "rehost" | "refresh") => {
			try {
				await executeRehost(action);
				showToast(
					action === "refresh"
						? t("workspace.refresh.success")
						: updateCandidate
							? t("agents.update.paneUpdated", {
									version: updateCandidate.toVersion,
								})
							: t("workspace.rehost.success"),
					{ paneId: api.id },
				);
			} catch (error) {
				if (error instanceof PaneAgentUpdateError) {
					// A failed start shows the pane's repair strip; one that waits
					// runs on as it was.
					if (error.state.kind === "start_failed") {
						requestManagedRecovery(api.id);
					}
					(error.state.kind === "waiting" ? showToast : showErrorToast)(
						error.message,
						{ paneId: api.id },
					);
					return;
				}
				// Refresh already has an exact conversation target. A failed launch
				// does not invalidate that choice or request another history picker.
				showErrorToast(
					action === "refresh"
						? refreshFailureMessage(error)
						: t("workspace.rehost.failed", { error: String(error) }),
					{ paneId: api.id },
				);
			}
		},
		[api.id, executeRehost, updateCandidate],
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
		(rehostAvailable || refreshAvailable) && !rehostBusy ? {
			paneId: api.id,
			actions: {
				...(rehostAvailable ? { rehost: () => executeRehost() } : {}),
				...(refreshAvailable && conversationId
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
									await executeRehost(
										"refresh",
										timing ? { brokerTiming: true, timing } : undefined,
									);
									timing?.mark("action.complete");
									return {
										outcome: "applied",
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
		rehostAvailable,
		rehostBusy,
		rehostLabel: updateCandidate
			? t("agents.update.paneAction", { version: updateCandidate.toVersion })
			: t("workspace.rehost.action"),
		rehostToCurrentBuild: () => void runFromUi("rehost"),
		refreshConversation: refreshAvailable
			? () => void runFromUi("refresh")
			: undefined,
		refreshDisabled: !conversationId,
	};
}
