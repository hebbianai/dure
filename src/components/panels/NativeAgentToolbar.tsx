import type { ComponentProps, ReactNode } from "react";
import type { AgentForkPresenter } from "@/components/agents/AgentContextMenu";
import { AgentConversationHistoryControl } from "@/components/agents/AgentConversationHistoryControl";
import { AgentCredentialSwitcher } from "@/components/agents/AgentCredentialSwitcher";
import {
	type AgentAccountPort,
	useAgentAccountSwitch,
} from "@/components/agents/useAgentAccountSwitch";
import { AgentProjectMove } from "@/components/agents/AgentProjectMove";
import { AgentViewControl } from "@/components/agents/AgentViewControl";
import { NativeAgentLaunchControls } from "@/components/agents/NativeAgentLaunchControls";
import {
	AgentToolbarSurfaceProvider,
	useAgentToolbarControls,
	useAgentToolbarGroupPresentation,
} from "@/components/agents/useAgentToolbarControls";
import { AgentPanelToolbarFrame } from "@/components/panels/AgentPanelToolbarFrame";
import { AgentPanelWindowActions } from "@/components/panels/AgentPanelWindowActions";
import { useNativeAgentToolbarState } from "@/components/panels/useAgentPanelState";
import type { AgentLaunchSelectionSurface } from "@/lib/agents/agentLaunchSelectionSurface";
import { readAgentProjectMoveRefusal } from "@/lib/agents/agentProjectMoveRefusalRead";
import {
	agentProjectMoveWaits,
	offersAgentProjectMove,
} from "@/lib/agents/agentProjectMovePort";
import type { AgentProjectMovePort } from "@/lib/agents/agentProjectMoveTypes";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import { agentWaitingChange } from "@/lib/agents/agentRuntimeAtRest";
import type { NativeAgentViewPort } from "@/lib/agents/chatHandover";
import { useWaitingChatMove } from "@/lib/agents/chatHandoverRuntime";
import { nativeConversationViewAvailability } from "@/lib/agents/nativeConversationView";
import { supportsStructuredChat } from "@/lib/agents/providers";
import { t } from "@/lib/i18n";
import {
	isHmuxPaneBinding,
	type TerminalPaneBindingV1,
} from "@/lib/terminal/terminalBinding";
import type { AgentToolbarSurface } from "@/lib/workspace/pane/agentToolbarControls";
import type { Agent } from "@/types";

const WINDOW_ACTION_CONTROL_IDS = [
	"diff-window",
	"source-control-window",
] as const;

/** What differs between the surfaces that render one Agent's toolbar: where
 * its actions execute and the pane-owned state they report. Which controls
 * render, in which order and under which capability and policy checks is
 * decided once, below, for every surface. */
export interface NativeAgentToolbarRuntime {
	readonly surface: AgentToolbarSurface;
	readonly paneId?: string;
	/** Set when the window that owns this Agent's runtime cannot be reached;
	 * every control that runs there is disabled with this title. */
	readonly sourceUnavailableTitle?: string;
	/** A runtime transition this surface started (or the pane owns) is running. */
	readonly transitioning: boolean;
	setTransitioning(busy: boolean): void;
	/** The response view's own lock (attach or stale-input recovery). */
	readonly conversationViewDisabled: boolean;
	readonly presentFork: AgentForkPresenter;
	readonly account: AgentAccountPort;
	readonly view: NativeAgentViewPort;
	readonly projectMove: AgentProjectMovePort;
	/** The launch pills: the pane's own, or its source pane's in a large
	 * window. Absent while there is nothing to present. The toolbar shows
	 * them over the terminal; the Conversation's composer, in their place. */
	readonly launchSelection?: AgentLaunchSelectionSurface;
	/** Pane-only until AGENT_TOOLBAR_CONTROLS offers it on the large window. */
	readonly history?: Omit<
		ComponentProps<typeof AgentConversationHistoryControl>,
		"agent" | "binding"
	>;
	/** Pane presence indicators that are not toolbar controls. */
	readonly paneStatus?: ReactNode;
}

/** The one toolbar of a native-terminal Agent, rendered by its pane and by
 * its large window (#624). */
export function NativeAgentToolbar(props: {
	agent: Agent;
	binding: TerminalPaneBindingV1;
	runtime: NativeAgentToolbarRuntime;
}) {
	return (
		<AgentToolbarSurfaceProvider value={props.runtime.surface}>
			<NativeAgentToolbarControls {...props} />
		</AgentToolbarSurfaceProvider>
	);
}

function NativeAgentToolbarControls({
	agent,
	binding,
	runtime,
}: {
	agent: Agent;
	binding: TerminalPaneBindingV1;
	runtime: NativeAgentToolbarRuntime;
}) {
	const runtimeOwnerKey = agentRuntimePresentationOwnerKey(agent);
	const waitingChat = useWaitingChatMove(agent);
	const { project, agentRuntimeState } = useNativeAgentToolbarState(agent);
	const toolbarControls = useAgentToolbarControls();
	const windowActionsPresentation = useAgentToolbarGroupPresentation(
		WINDOW_ACTION_CONTROL_IDS,
	);
	const { transitioning, setTransitioning, sourceUnavailableTitle } = runtime;
	const sourceUnavailable = sourceUnavailableTitle !== undefined;
	const backendManaged = binding.runtime === "hmux_managed_v1";
	const structuredRuntimeActionsAvailable =
		backendManaged && supportsStructuredChat(agent.provider);
	// --- Account ---
	const account = useAgentAccountSwitch({
		agent,
		binding,
		port: runtime.account,
		transitioning,
		setTransitioning,
		sourceUnavailableTitle,
	});

	// --- View ---
	const conversationView = nativeConversationViewAvailability(
		agent,
		agentRuntimeState,
		transitioning || runtime.conversationViewDisabled,
	);
	const presentedView =
		conversationView.available && agent.nativeView === "conversation"
			? "conversation"
			: "terminal";

	const projectMove = offersAgentProjectMove(agent) && (
		<AgentProjectMove
			key={`project-move:${runtimeOwnerKey}`}
			menuId={runtime.surface === "pane" ? runtime.paneId ?? `agent:${agent.id}` : undefined}
			port={runtime.projectMove}
			disabled={transitioning || sourceUnavailable || agentProjectMoveWaits(agent)}
			disabledTitle={sourceUnavailableTitle}
			readRefusal={() => readAgentProjectMoveRefusal(agent, project)}
			onBusyChange={setTransitioning}
		/>
	);
	return (
		<>
			<AgentPanelToolbarFrame
				agent={agent}
				hmux={isHmuxPaneBinding(binding)}
				presentFork={runtime.presentFork}
			>
				{runtime.paneStatus}
				{/* The pane's own account: only this Agent changes, and its
				    conversation resumes on the new account. */}
				{account.switcher &&
					toolbarControls.visible("account", { mustShow: account.mustShow }) &&
					toolbarControls.slot(
						"account",
						<AgentCredentialSwitcher
							{...account.switcher}
							model={runtime.launchSelection?.presentation.loaded ? runtime.launchSelection.presentation.model : null}
						/>,
					)}
				{backendManaged &&
					runtime.launchSelection &&
					presentedView === "terminal" && (
						<NativeAgentLaunchControls
							agent={agent}
							surface={runtime.launchSelection}
							transitioning={transitioning}
						/>
					)}
				{(structuredRuntimeActionsAvailable || conversationView.offered) &&
					toolbarControls.visible("view-switch", {
						mustShow: waitingChat !== undefined,
					}) &&
					toolbarControls.slot(
						"view-switch",
						<AgentViewControl
							key={`runtime-profile:${runtimeOwnerKey}`}
							agentId={agent.id}
							view={presentedView}
							pending={waitingChat}
							conversationOffered={conversationView.offered}
							conversationAvailable={conversationView.available}
							chatAvailable={structuredRuntimeActionsAvailable}
							disabled={transitioning || sourceUnavailable}
							disabledTitle={
								sourceUnavailableTitle ??
								(transitioning ? t("common.loading") : undefined)
							}
							chatDisabledTitle={
								agentWaitingChange(agent)?.owner === "app"
									? t("agents.runtime.finishCredentialSwitchFirst")
									: undefined
							}
							port={runtime.view}
							onSwitchingChange={setTransitioning}
						/>,
					)}
				{runtime.surface === "pane"
					? projectMove
					: projectMove && toolbarControls.visible("project-move") && toolbarControls.slot("project-move", projectMove)}
				<AgentPanelWindowActions
					agent={agent}
					project={project}
					presentation={windowActionsPresentation}
				/>
				{runtime.history &&
					toolbarControls.visible("conversation-history") &&
					toolbarControls.slot(
						"conversation-history",
						<AgentConversationHistoryControl
							key={`conversation-history:${runtimeOwnerKey}`}
							{...runtime.history}
							agent={agent}
							binding={binding}
						/>,
					)}
			</AgentPanelToolbarFrame>
			{account.confirmation && (
				<div className="border-b border-border px-2 py-1.5">
					{account.confirmation}
				</div>
			)}
			{account.dialog}
		</>
	);
}
