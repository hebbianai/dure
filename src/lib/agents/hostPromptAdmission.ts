// Whether the provider's prompt takes a person's message, as far as its
// Host's attention, the provider's turn and the program's own word go — the
// rules the desktop composer and the phone's Chat both read. They mirror the
// Host's prompt admission (`runtime_agent_prompt_admission` in hmux-host), so
// a composer neither stays closed over a wait the Host admits through nor
// offers Send over one it refuses; the Host still admits or refuses each
// prompt. Whether the prompt takes input during a turn is decided apart
// (`agentInputWhileWorking`). The module imports no store, i18n or React, so
// the phone's build can share it.
import type { HmuxStateInput } from "@/lib/agents/agentStateModel";

/** Which Host attentions leave the provider at its own prompt. A turn that
 * failed (an API or network error, an overload, a rate or usage limit) is
 * over: the provider is back at its prompt and does not retry, so a message
 * is how its conversation continues. An approval or a question would take
 * the text as its answer, and an input wait is a startup gate such as the
 * sign-in or a dialog the Host raised, which holds the keys. */
const ATTENTION_LEAVES_PROMPT: Readonly<
	Record<HmuxStateInput["attention"], boolean>
> = {
	none: true,
	error: true,
	input_required: false,
	approval_required: false,
};

/** Whether nothing the Host or the program reports stands between a
 * person's message and the provider's prompt: no attention that takes the
 * text as its answer or holds the keys, and no dialog the program itself
 * reports open (OSC 7501 `blocked`), which would take typed text as its
 * answer whether or not its provider reported it. */
export function hostPromptTakesMessage(
	attention: HmuxStateInput["attention"],
	programState: string | undefined,
): boolean {
	return ATTENTION_LEAVES_PROMPT[attention] && programState !== "blocked";
}

/** What the Host reports about the provider's turn. */
export interface HostTurnInput {
	readonly activity: HmuxStateInput["activity"];
	/** The provider's turn ended, but background work it started (child
	 * agents, shells, monitors, scheduled wakeups) keeps it working. Older
	 * Hosts omit it. */
	readonly backgroundWork?: boolean;
}

/** Whether the provider's own turn runs. Background work it left running
 * after its turn ended keeps the agent working, often for hours, but its
 * turn is over: the Host grants that state only from the report that ended
 * the turn, drops it when a turn starts, and admits a prompt over it as at
 * an idle prompt, whatever the program last reported. During a turn the
 * prompt takes a message only by its provider's rule for input while it
 * works. */
export function hostTurnRuns(runtime: HostTurnInput): boolean {
	return runtime.activity === "working" && runtime.backgroundWork !== true;
}
