import type {
	ChatMoveOutcome,
	NativeAgentViewPort,
	NativeAgentViewV1,
} from "@/lib/agents/chatHandover";

export const NATIVE_VIEWS: readonly NativeAgentViewV1[] = ["terminal", "conversation"];
export const CHAT_HANDOVER_STEPS = ["request", "apply_now", "cancel"] as const;
export type AgentSessionChatHandoverStep = (typeof CHAT_HANDOVER_STEPS)[number];

/** The View control's moves, executed where the source pane owns the runtime. */
export type AgentSessionViewCommand =
	| { action: "set_native_view"; view: NativeAgentViewV1 }
	| { action: "chat_handover"; step: AgentSessionChatHandoverStep };

export type AgentSessionViewCommandResult =
	| { kind: "view_set" }
	| {
			kind: "chat_handover";
			outcome: ChatMoveOutcome | "applied" | "cancelled";
	  };

/** A large window's View control. `send` delivers each move to the window
 * that owns the source pane, which runs it through the same handover runtime
 * the pane itself uses; this window then follows the durable Agent the source
 * commits. */
export function agentSessionViewPort(
	send: (
		command: AgentSessionViewCommand,
	) => Promise<AgentSessionViewCommandResult>,
): NativeAgentViewPort {
	return {
		setView: async (view) => {
			await send({ action: "set_native_view", view });
		},
		requestChat: async () => {
			const result = await send({ action: "chat_handover", step: "request" });
			// A move that waits and an Agent too busy for one are said so; every
			// other answer is the move done.
			return result.kind === "chat_handover" &&
				(result.outcome === "scheduled" || result.outcome === "busy")
				? result.outcome
				: "completed";
		},
		applyChatNow: async () => {
			await send({ action: "chat_handover", step: "apply_now" });
		},
		cancelChat: async () => {
			await send({ action: "chat_handover", step: "cancel" });
		},
	};
}
