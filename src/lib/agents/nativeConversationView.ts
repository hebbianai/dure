import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { hostProgramAtRest } from "@/lib/agents/hostPromptAdmission";
import type { HmuxAgentRuntimeState } from "@/lib/ipc";
import { recordedConversationEpoch } from "@/lib/terminal/terminalBinding";
import type { Agent } from "@/types";
import {
	type NativeAgentTranscriptSource,
	nativeAgentTranscriptSource,
	recordedAgentTranscriptSource,
} from "../../../cli/lib/agent-transcript.mjs";

/** The providers whose terminal Agents show their conversation in place of the
 * terminal. Fewer than the ones whose transcript this desktop can read
 * (`nativeAgentTranscriptSource`): an Antigravity Agent's can be copied and
 * exported, while Work gives the person a box to write to it first (#3111). */
const CONVERSATION_VIEW_PROVIDERS: ReadonlySet<string> = new Set([
	"claude",
	"codex",
	"pi",
]);

export interface NativeConversationViewAvailabilityV1 {
	/** This pane can offer the observer Conversation at all: a local
	 * Claude, Codex or Pi terminal, judged from what is known at mount rather
	 * than from the runtime binding a freshly launched Agent records later. */
	offered: boolean;
	/** The Conversation can be shown now: a live managed terminal whose
	 * recorded conversation belongs to the running generation. */
	available: boolean;
}

/** The one place the conversation an Agent's record names, and whether a
 * view can show it, is read: the exact source, whether the Conversation is
 * offered at all, and whether its running generation is the recorded one. */
function conversationView(
	agent: Agent,
	runtime: HmuxAgentRuntimeState | undefined,
	disabled: boolean,
) {
	const binding = agent.runtimeBinding;
	const source = nativeAgentTranscriptSource(agent, binding);
	const offered =
		CONVERSATION_VIEW_PROVIDERS.has(agent.provider) &&
		(source.kind === "local" || source.kind === "identity_unavailable") &&
		binding?.runtime !== "hmux_standalone_v1";
	const live =
		offered &&
		source.kind === "local" &&
		binding?.runtime === "hmux_managed_v1" &&
		!disabled &&
		runtime?.lifecycle === "running" &&
		recordedConversationEpoch(binding) === runtime.terminalEpoch
			? { source, runtime }
			: undefined;
	return { offered, live };
}

/** One authority for the pane's View menu and the view it presents, in Basic
 * and Pro alike. The Conversation never switches the runtime. */
export function nativeConversationViewAvailability(
	agent: Agent,
	runtime: HmuxAgentRuntimeState | undefined,
	disabled = false,
): NativeConversationViewAvailabilityV1 {
	const { offered, live } = conversationView(agent, runtime, disabled);
	return { offered, available: live !== undefined };
}

/** The conversation a native terminal Agent's record shows. */
export type NativeConversationRecordV1 =
	| {
			/** The running session's conversation, which follows the terminal
			 * and takes input. It is read again when the Host completes a turn
			 * and when work starts or stops. */
			kind: "live";
			source: NativeAgentTranscriptSource;
			runtime: HmuxAgentRuntimeState;
			terminalEpoch: string;
			working: boolean;
	  }
	| {
			/** The last conversation an ended session recorded: read once and
			 * only read. Its generation, when the record names one. */
			kind: "ended";
			source: NativeAgentTranscriptSource;
			terminalEpoch?: string;
	  };

export type LiveNativeConversationRecordV1 = Extract<
	NativeConversationRecordV1,
	{ kind: "live" }
>;

/** Which conversation a native terminal Agent shows: the live one when the
 * pane's Conversation view could show it, or, once the Agent reads Exited,
 * the last conversation it recorded, from its provider's own history.
 * Nothing for a remote session, an unsupported provider, or one with no
 * recorded conversation. The pane shows only the live one; a view outside
 * the pane (the Work view) shows both. */
export function nativeConversationRecord(
	agent: Agent,
	runtime: HmuxAgentRuntimeState | undefined,
	state: AgentDisplayState,
	disabled = false,
): NativeConversationRecordV1 | undefined {
	const { offered, live } = conversationView(agent, runtime, disabled);
	if (live) {
		return {
			kind: "live",
			source: live.source,
			runtime: live.runtime,
			terminalEpoch: live.runtime.terminalEpoch,
			working:
				state === "working" &&
				!hostProgramAtRest(live.runtime.programStatus?.state),
		};
	}
	if (!offered || state !== "exited") return undefined;
	const source = recordedAgentTranscriptSource(agent);
	if (source.kind !== "local") return undefined;
	const terminalEpoch = recordedConversationEpoch(agent.runtimeBinding);
	return {
		kind: "ended",
		source,
		...(terminalEpoch === undefined ? {} : { terminalEpoch }),
	};
}
