import type { RecoveryLimitReached } from "@/lib/agents/accountRecoveryContract";
import {
	type AgentDisplayState,
	hostTurnRuns,
} from "@/lib/agents/agentStateModel";
import type { NativeAgentChatPendingPrompt } from "@/lib/agents/chat/nativeAgentChat";
import {
	hostProgramAtRest,
	hostPromptTakesMessage,
} from "@/lib/agents/hostPromptAdmission";
import type { AgentInputReason } from "@/lib/agents/inputReason";
import type { AgentInputWhileWorking } from "@/lib/agents/providerInputWhileWorking";
import { terminalTurnFailure } from "@/lib/agents/terminalTurnFailure";
import { t } from "@/lib/i18n";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";

/** The composer of a native terminal Agent's conversation: whether Send is
 * open, how a message sent now goes in, and what a closed composer says. */

/** The Host's facts the composer reads. */
type ComposerRuntime = Pick<
	HmuxAgentRuntimeState,
	| "lifecycle"
	| "activity"
	| "attention"
	| "inputReason"
	| "programStatus"
	| "backgroundWork"
> &
	Partial<
		Pick<
			HmuxAgentRuntimeState,
			"terminalEpoch" | "attentionId" | "attentionSinceUnixMs" | "turnFailure"
		>
	>;

type NativeAgentChatComposerReason =
	| "sending"
	| "pending"
	| "unconfirmed"
	| "working"
	| "hostOutdated"
	| "unreported"
	| "attention"
	| "usageLimit"
	| "codeMode"
	| "startHeld"
	| "request"
	| "unavailable";

export type NativeAgentChatComposerState =
	| {
			readonly kind: "ready";
			/** A message sent now goes in during the provider's turn, which
			 * queues it or steers the turn with it. */
			readonly whileWorking?: true;
	  }
	| {
			readonly kind: "disabled";
			readonly reason: NativeAgentChatComposerReason;
	  };

/** Why a working turn keeps Send closed, by what the agent takes while it
 * works; `null` when its program's own word decides (`unreported`). */
const WORKING_TURN_REASON: Record<
	AgentInputWhileWorking,
	NativeAgentChatComposerReason | null
> = {
	idle_only: "working",
	host_predates: "hostOutdated",
	accepted: null,
};

/** What the composer makes of each display state: the provider's prompt,
 * which takes a message once nothing else holds it (an idle prompt, a
 * working turn, a turn that ended on a provider error), a wait for the
 * person that the Host shows, or no prompt to send to. */
const COMPOSER_BY_DISPLAY_STATE: Readonly<
	Record<AgentDisplayState, "prompt" | "attention" | "unavailable">
> = {
	waiting: "prompt",
	working: "prompt",
	error: "prompt",
	limit: "prompt",
	blocked: "attention",
	input: "attention",
	signedOut: "unavailable",
	connecting: "unavailable",
	unknown: "unavailable",
	exited: "unavailable",
};

/** Why the composer is closed for a wait the Host names, where the plain words
 * for a wait in the terminal would leave the person guessing. */
const COMPOSER_BY_INPUT_REASON: Readonly<
	Partial<Record<AgentInputReason, NativeAgentChatComposerReason>>
> = {
	first_run_prompt: "codeMode",
	start_held: "startHeld",
};

/** Input is offered while the Host reports a prompt that takes it
 * (`hostPromptTakesMessage`): an idle prompt, one a failed turn left or one
 * whose turn ended with only background work left running
 * (`hostTurnRuns`), or a working turn the program itself reports as working
 * when the provider's prompt takes typed input during a turn and its Host
 * negotiates that (`agentInputWhileWorking`). The Host still decides
 * admission; this only explains why the composer is closed: an approval or
 * question the chat shows answers is answered there and any other wait for
 * the person in the terminal; during a turn it names what keeps the message out (the
 * provider, a Host older than the capability, or the program not saying it
 * works). A prompt that starts a turn waits to be seen before the next. The
 * provider queues each message sent during a turn after the ones before it,
 * so those hold nothing, also once the turn is over, and the next goes in
 * behind them; only one that came back unconfirmed holds it. */
export function nativeAgentChatComposerState({
	runtime,
	state,
	sending,
	pending,
	inputWhileWorking = "idle_only",
	requestAnswersHere = false,
	limitReached,
}: {
	runtime: ComposerRuntime | undefined;
	state: AgentDisplayState;
	sending: boolean;
	/** The sent prompts the newest read has not shown yet. */
	pending: readonly Pick<
		NativeAgentChatPendingPrompt,
		"released" | "whileWorking" | "unconfirmed"
	>[];
	inputWhileWorking?: AgentInputWhileWorking;
	/** A card above shows the approval or question the agent waits on, and
	 * takes its answer. */
	requestAnswersHere?: boolean;
	/** The backend's current usage-limit reading for this agent, if any (#4592). */
	limitReached?: Pick<RecoveryLimitReached, "terminalEpoch" | "attentionId">;
}): NativeAgentChatComposerState {
	if (runtime?.lifecycle !== "running") {
		return { kind: "disabled", reason: "unavailable" };
	}
	if (sending) return { kind: "disabled", reason: "sending" };
	const shown = COMPOSER_BY_DISPLAY_STATE[state];
	if (
		shown === "attention" ||
		!hostPromptTakesMessage(runtime.attention, runtime.programStatus?.state)
	) {
		return {
			kind: "disabled",
			reason: requestAnswersHere
				? "request"
				: terminalTurnFailure(runtime, limitReached)?.reason === "usage_limit"
					? "usageLimit"
					: ((runtime.inputReason &&
							COMPOSER_BY_INPUT_REASON[runtime.inputReason]) ??
						"attention"),
		};
	}
	// During a turn, a program that reports itself at rest (for example after
	// interrupting a turn with Escape) sits at its prompt again; the Host still
	// decides admission. Otherwise only the program's own word that it is
	// working says its prompt, and no dialog, takes the text.
	const duringTurn =
		state === "working" &&
		hostTurnRuns(runtime) &&
		!hostProgramAtRest(runtime.programStatus?.state);
	if (duringTurn) {
		const reason =
			WORKING_TURN_REASON[inputWhileWorking] ??
			(runtime.programStatus?.state === "working" ? null : "unreported");
		if (reason) return { kind: "disabled", reason };
	}
	const waiting = pending.filter(({ released }) => !released);
	// The Host keeps `activity` working while queued prompts run, so a message
	// queues into the turn only while the Host reports that turn running.
	const whileWorking = duringTurn && inputWhileWorking === "accepted";
	if (waiting.some(({ unconfirmed }) => unconfirmed)) {
		return { kind: "disabled", reason: "unconfirmed" };
	}
	if (!whileWorking && waiting.some((prompt) => !prompt.whileWorking)) {
		return { kind: "disabled", reason: "pending" };
	}
	if (shown !== "prompt") return { kind: "disabled", reason: "unavailable" };
	return whileWorking
		? { kind: "ready", whileWorking: true }
		: { kind: "ready" };
}

/** How far the provider is done with what was sent to it. */
export interface NativeAgentChatRest {
	/** Its turn is over at a prompt that takes a message (idle, only background
	 * work left running, or the program at rest after an interrupted turn): the
	 * composer would be ready with nothing sent or in flight, whatever the
	 * provider does with input during a turn. */
	readonly idle: boolean;
	/** The turns the Host has completed by then. */
	readonly turnCompletedCount: string | undefined;
}

export function nativeAgentChatRest({
	runtime,
	state,
}: {
	runtime:
		| (ComposerRuntime & Pick<HmuxAgentRuntimeState, "turnCompletedCount">)
		| undefined;
	state: AgentDisplayState;
}): NativeAgentChatRest {
	const idle =
		runtime !== undefined &&
		nativeAgentChatComposerState({
			runtime,
			state,
			sending: false,
			pending: [],
		}).kind === "ready";
	return {
		idle,
		turnCompletedCount: runtime?.turnCompletedCount,
	};
}

/** What a closed composer says, and what it offers when one action opens
 * it: an agent whose Host predates the capability moves to the installed
 * Dure, as the strip offers.
 * An unconfirmed send says so itself, in its alert. */
interface ComposerReasonPresentation {
	readonly remedy?: "rehost";
}

const COMPOSER_REASON: Record<
	NativeAgentChatComposerReason,
	(ComposerReasonPresentation & { readonly copy: string }) | null
> = {
	sending: { copy: "agents.nativeChat.reason.sending" },
	pending: { copy: "agents.nativeChat.reason.pending" },
	unconfirmed: null,
	working: { copy: "agents.nativeChat.reason.working" },
	hostOutdated: {
		copy: "agents.nativeChat.reason.hostOutdated",
		remedy: "rehost",
	},
	unreported: { copy: "agents.nativeChat.reason.unreported" },
	attention: { copy: "agents.nativeChat.reason.attention" },
	usageLimit: { copy: "agents.chat.turnFailure.usageLimit" },
	codeMode: { copy: "agents.row.terminalWait.codeMode" },
	startHeld: { copy: "agents.row.terminalWait.start" },
	request: { copy: "agents.nativeChat.reason.request" },
	unavailable: { copy: "agents.nativeChat.reason.unavailable" },
};

export function nativeAgentChatComposerReason(
	state: NativeAgentChatComposerState,
): (ComposerReasonPresentation & { readonly text: string }) | null {
	const reason = state.kind === "ready" ? null : COMPOSER_REASON[state.reason];
	if (!reason) return null;
	const { copy, ...presentation } = reason;
	return { text: t(copy), ...presentation };
}
