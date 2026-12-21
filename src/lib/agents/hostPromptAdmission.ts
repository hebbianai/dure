// Whether the provider's prompt takes a person's message, as far as its
// Host's attention, the provider's turn and the program's own word go — the
// rules the desktop composer and the phone's Chat both read. They mirror the
// Host's prompt admission (`runtime_agent_prompt_admission` in hmux-host), so
// a composer neither stays closed over a wait the Host admits through nor
// offers Send over one it refuses; the Host still admits or refuses each
// prompt. Whether the turn runs is the state model's (`hostTurnRuns`), and
// whether the prompt takes input during a turn is decided apart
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

/** Whether the running program itself reports being at rest at its prompt
 * (neither working nor blocked on a dialog): OSC 7501 `idle`, `done` or
 * `error`. After a person interrupts a turn with Escape, Claude Code runs no
 * hook so the Host keeps `activity` at `working`, while the program reports
 * `idle` and the Host widens its own prompt admission. */
export function hostProgramAtRest(
	programState: string | undefined,
): boolean {
	return (
		programState === "idle" ||
		programState === "done" ||
		programState === "error"
	);
}
