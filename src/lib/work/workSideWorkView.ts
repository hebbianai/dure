// Pure view-mode, header-control, and attention-routing logic for the Work
// side panel's Work tab (#2651). Keeps session presentation decisions
// (conversation vs in-place terminal vs structured chat, which view-switch and
// large-window controls apply, and where clicking an attention mark opens) out
// of React components so every case has direct behavior tests.
import {
	type AgentDisplayState,
	isFailedDisplayState,
} from "@/lib/agents/agentStateModel";
import { AGENT_STATUS_MARK } from "@/lib/agents/agentStatusMark";
import type { NativeAgentViewV1 } from "@/lib/agents/chatHandover";
import { questionBackendOf } from "@/lib/agents/chat/nativeAgentQuestionAnswering";
import { nativeAgentRequests } from "@/lib/agents/chat/nativeAgentRequests";
import {
	nativeConversationRecord,
	nativeConversationViewAvailability,
} from "@/lib/agents/nativeConversationView";
import { supportsStructuredChat } from "@/lib/agents/providers";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import {
	type AgentSessionWindowTarget,
	agentSessionWindowTarget,
} from "@/lib/workspace/window/agentSessionWindowTarget";
import type { Agent } from "@/types";

export type WorkSideWorkSurface =
	| {
			readonly kind: "chat";
			readonly target: Extract<AgentSessionWindowTarget, { kind: "chat" }>;
			readonly canOpenLargeWindow: true;
			readonly canSwitchToTerminal: boolean;
			readonly showsTerminal: false;
	  }
	| {
			readonly kind: "terminal";
			readonly target: Extract<AgentSessionWindowTarget, { kind: "terminal" }>;
			readonly canOpenLargeWindow: true;
			readonly presentedView: NativeAgentViewV1;
			readonly conversationOffered: boolean;
			readonly conversationAvailable: boolean;
			readonly chatAvailable: boolean;
			readonly canSwitchView: boolean;
			/** True when the Work tab should render the live terminal in place
			 * instead of the native conversation transcript. */
			readonly showsTerminal: boolean;
			/** True when the Work tab explicitly prefers the terminal over an
			 * available native conversation transcript. */
			readonly forceTerminal: boolean;
	  }
	| {
			readonly kind: "unavailable";
			readonly canOpenLargeWindow: false;
			readonly showsTerminal: false;
			readonly forceTerminal: false;
	  };

/** Resolves which session surface and header view-switch controls apply in the
 * Work side panel's Work tab for `agent`.
 *
 * - Structured Chat agents show their Chat transcript + composer and offer the
 *   existing Chat → Terminal runtime profile switch when their provider
 *   supports structured chat.
 * - Local managed native terminal agents default to their readable Conversation
 *   transcript + composer when available, unless the person switched to
 *   Terminal in Work (`workView === "terminal"`) or explicitly saved
 *   `agent.nativeView === "terminal"`.
 * - Exited native sessions keep their ended conversation record and Resume bar
 *   rather than mounting a dead terminal.
 * - Terminal-only agents (no conversation view and no structured chat) show
 *   their terminal directly with no redundant view switch, while still offering
 *   Open in a large window when they have a valid session target. */
export function resolveWorkSideWorkSurface({
	agent,
	runtime,
	state,
	observed,
	workView,
	transitioning = false,
}: {
	agent: Agent;
	runtime: HmuxAgentRuntimeState | undefined;
	state: AgentDisplayState;
	observed: boolean;
	workView: NativeAgentViewV1 | undefined;
	transitioning?: boolean;
}): WorkSideWorkSurface {
	const target = agentSessionWindowTarget(agent);
	if (!target) {
		return {
			kind: "unavailable",
			canOpenLargeWindow: false,
			showsTerminal: false,
			forceTerminal: false,
		};
	}
	if (target.kind === "chat") {
		return {
			kind: "chat",
			target,
			canOpenLargeWindow: true,
			canSwitchToTerminal: supportsStructuredChat(agent.provider),
			showsTerminal: false,
		};
	}
	const effectiveState: AgentDisplayState = observed ? state : "unknown";
	const conversationView = nativeConversationViewAvailability(
		agent,
		runtime,
		transitioning,
	);
	const backendManaged = target.binding.runtime === "hmux_managed_v1";
	const chatAvailable =
		backendManaged && supportsStructuredChat(agent.provider);
	const record = nativeConversationRecord(agent, runtime, effectiveState);
	const preferTerminal =
		workView === "terminal" ||
		(workView === undefined && agent.nativeView === "terminal");
	const forceTerminal = effectiveState !== "exited" && preferTerminal;
	const showsTerminal =
		effectiveState !== "exited" && (preferTerminal || !record);
	const presentedView: NativeAgentViewV1 =
		conversationView.available && !preferTerminal ? "conversation" : "terminal";
	return {
		kind: "terminal",
		target,
		canOpenLargeWindow: true,
		presentedView,
		conversationOffered: conversationView.offered,
		conversationAvailable: conversationView.available,
		chatAvailable,
		canSwitchView: chatAvailable || conversationView.offered,
		showsTerminal,
		forceTerminal,
	};
}

/** The Work tab's local view override right after a Chat → Terminal runtime
 * switch completes, so the panel stays on the requested terminal in place
 * instead of falling back to the default Conversation view. */
export function workViewAfterSwitchToTerminal(): NativeAgentViewV1 {
	return "terminal";
}

/** Whether `display` is an attention mark that asks the person to act:
 * approval (`blocked`), input/question (`input`), or sign-in (`signedOut`). */
export function isWorkAttentionState(display: AgentDisplayState): boolean {
	return AGENT_STATUS_MARK[display].tone === "attention";
}

/** Where clicking an agent's attention mark (approval, input, sign-in) in Work
 * opens so the person can always act on it — never a read-only view. */
export type WorkAttentionRoute =
	/** Work can answer this request with its interactive card
	 * (`#3091` / `#3085`): open the side panel's Work tab with that card and its
	 * action buttons pinned at the top. */
	| { readonly kind: "work_card" }
	/** Work cannot answer this request with a card (terminal-only approval,
	 * trust prompt, free-text question, sign-in dialog, or Host without
	 * structured choices): open the agent's live terminal view in place inside
	 * the side panel, focused on the terminal input. */
	| { readonly kind: "terminal" }
	/** Sign-in or an unanswered attention state on an agent that has no live
	 * in-place terminal here (for example a structured Chat agent or an exited
	 * signed-out agent): reveal the agent's pane where Sign in / recovery lives. */
	| { readonly kind: "reveal_pane" }
	/** A failed turn of a Chat agent: its work beside has the whole of it. */
	| { readonly kind: "show_work" }
	/** No interactive surface can answer this state: keep the status line
	 * non-clickable and never open a read-only view. */
	| { readonly kind: "none" };

/** Routes clicking an attention mark (`blocked` = approval, `input` = question
 * or input, `signedOut` = sign-in) in Work to a surface where the person can
 * actually answer it. */
export function resolveWorkAttentionRoute({
	agent,
	runtime,
	display,
	pendingChatRequestCount,
}: {
	agent: Agent | undefined;
	runtime: HmuxAgentRuntimeState | undefined;
	display: AgentDisplayState;
	/** When known for a structured Chat agent, how many interactive pending
	 * request cards the session holds. `undefined` while not yet read. */
	pendingChatRequestCount?: number;
}): WorkAttentionRoute {
	if (!agent || !(isWorkAttentionState(display) || display === "error")) {
		return { kind: "none" };
	}
	const target = agentSessionWindowTarget(agent);
	if (!target) {
		return { kind: "none" };
	}
	if (isFailedDisplayState(display)) {
		if (target.kind === "chat") return { kind: "show_work" };
		return { kind: runtime?.lifecycle === "exited" ? "none" : "terminal" };
	}
	// Sign-in is never answered by Work's approval/question card. Open the
	// live terminal in place when this
	// agent runs one; otherwise reveal its pane where sign-in controls live.
	if (display === "signedOut") {
		if (target.kind === "terminal" && runtime?.lifecycle !== "exited") {
			return { kind: "terminal" };
		}
		return { kind: "reveal_pane" };
	}
	// Approval or input on a structured Chat agent: answered by the Chat
	// pending-request card pinned at the top of the side panel when present.
	if (target.kind === "chat") {
		if (pendingChatRequestCount === 0) {
			return { kind: "reveal_pane" };
		}
		return { kind: "work_card" };
	}
	// Approval or input on a native terminal agent: if Work's #3091/#3085 card
	// can answer it directly, open the card at the top of the side panel.
	const requests = nativeAgentRequests(
		runtime,
		undefined,
		questionBackendOf(agent),
	);
	if (requests.answersHere) {
		return { kind: "work_card" };
	}
	// Otherwise open the agent's live terminal in place, focused on the dialog.
	if (runtime?.lifecycle === "exited") {
		return { kind: "none" };
	}
	return { kind: "terminal" };
}
