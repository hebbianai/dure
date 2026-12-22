import type { listUnlistedAgent as ListUnlistedAgent } from "@/lib/agents/unlistedAgentListing";
import { t } from "@/lib/i18n";
import { hmux } from "@/lib/ipc";
import { readSessionAgentId } from "@/lib/ipc/dureSessionAgents";
import { showErrorToast, type ToastAction } from "@/lib/toast";
import { openAgentPanelOnDesktop } from "@/lib/workspace/dock";
import { mountedDockviewEntries } from "@/lib/workspace/dock/dockRegistry";
import { agentPaneLocations } from "@/lib/workspace/layout/agentPaneLocations";
import { currentWindowRole } from "@/lib/workspace/window/windowRole";
import { revealPaneInOwningWindow } from "@/lib/workspace/window/workspacePaneReveal";
import { useStore } from "@/store";
import type { Agent, Provider } from "@/types";

export interface OpenLiveConversationWriterInput {
	readonly providerId: Provider;
	readonly conversationId: string;
	readonly desktopId?: string;
}

export interface OpenLiveConversationWriterDeps {
	readWriter: typeof hmux.conversationWriter;
	readSessionAgentId: typeof readSessionAgentId;
	listUnlistedAgent: typeof ListUnlistedAgent;
	findExistingPane: (
		agentId: string,
	) => { desktopId: string; panelId: string } | undefined;
	revealPane: (desktopId: string, panelId: string) => Promise<boolean>;
	currentPopoutDesktopId: () => string | null;
	openAgentPanelOnDesktop: typeof openAgentPanelOnDesktop;
}

const defaultDeps: OpenLiveConversationWriterDeps = {
	readWriter: hmux.conversationWriter,
	readSessionAgentId,
	listUnlistedAgent: async (...args) => {
		const { listUnlistedAgent } = await import(
			"@/lib/agents/unlistedAgentListing"
		);
		return listUnlistedAgent(...args);
	},
	findExistingPane: (agentId) =>
		agentPaneLocations(
			useStore.getState().layouts,
			mountedDockviewEntries(),
		).find((pane) => pane.agentId === agentId),
	revealPane: (desktopId, panelId) =>
		revealPaneInOwningWindow(desktopId, panelId),
	currentPopoutDesktopId: () => {
		const role = currentWindowRole();
		return role.kind === "popout" ? role.desktopId : null;
	},
	openAgentPanelOnDesktop,
};

function findListedWriterAgent(
	agents: readonly Agent[],
	sessionId: string,
	workspaceId: string,
): Agent | undefined {
	return agents.find(
		(candidate) =>
			candidate.runtimeBinding?.runtime === "hmux_managed_v1" &&
			candidate.runtimeBinding.source === "local" &&
			candidate.runtimeBinding.sessionId === sessionId &&
			candidate.runtimeBinding.workspaceId === workspaceId,
	);
}

/** Resolves the live local session holding `conversationId` via Hmux's writer
 * ledger and the backend's `agent_runtime.native_session.resolve.v1` read,
 * lists its Agent if app state lost it, and focuses or opens its pane without
 * restarting or creating a second writer (#253). */
export async function openLiveConversationWriter(
	input: OpenLiveConversationWriterInput,
	deps: OpenLiveConversationWriterDeps = defaultDeps,
): Promise<boolean> {
	const conversationId = input.conversationId.trim();
	if (!conversationId) return false;
	const writer = await deps.readWriter({
		providerId: input.providerId,
		conversationId,
	});
	if (!writer) return false;

	let holder = findListedWriterAgent(
		useStore.getState().agents,
		writer.sessionId,
		writer.workspaceId,
	);
	if (!holder) {
		const resolvedAgentId = await deps.readSessionAgentId(
			writer.sessionId,
			writer.workspaceId,
		);
		if (!resolvedAgentId) return false;
		const listed = await deps.listUnlistedAgent(resolvedAgentId, {
			accepts: (runtime) =>
				runtime.interactionProfile === "native_cli" &&
				runtime.sessionId === writer.sessionId &&
				runtime.providerId === input.providerId &&
				runtime.providerConversationRef === conversationId,
		});
		if (!listed) return false;
		holder = useStore
			.getState()
			.agents.find((candidate) => candidate.id === resolvedAgentId);
	}
	if (!holder) return false;

	const existing = deps.findExistingPane(holder.id);
	if (existing) {
		return deps.revealPane(existing.desktopId, existing.panelId);
	}
	const popoutDesktopId = deps.currentPopoutDesktopId();
	const targetDesktopId =
		input.desktopId?.trim() ||
		popoutDesktopId ||
		useStore.getState().activeSpaceId.trim();
	if (!targetDesktopId) return false;
	if (popoutDesktopId && targetDesktopId !== popoutDesktopId) return false;
	deps.openAgentPanelOnDesktop(targetDesktopId, holder);
	return true;
}

/** Shared toast action for `hmux_managed_conversation_writer_conflict` paths
 * (Recent Sessions, drag-import, Refresh) so the user can jump straight to
 * the live session holding the conversation. */
export function openLiveConversationWriterToastAction(
	input: OpenLiveConversationWriterInput & { readonly paneId?: string },
): ToastAction {
	return {
		label: t("sessions.recovery.openLiveSession"),
		run: () => {
			void openLiveConversationWriter(input)
				.then((opened) => {
					if (!opened) {
						showErrorToast(
							t("sessions.recovery.openLiveSessionUnavailable"),
							input.paneId ? { paneId: input.paneId } : undefined,
						);
					}
				})
				.catch(() => {
					showErrorToast(
						t("sessions.recovery.openLiveSessionUnavailable"),
						input.paneId ? { paneId: input.paneId } : undefined,
					);
				});
		},
	};
}
