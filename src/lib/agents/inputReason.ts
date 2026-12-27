/** Why the Host itself waits on the person when no provider asked: a dialog
 * open in the agent's terminal, which the program reports or the person's
 * Enter opened, agent prompts the person's unsent text has held long
 * enough, the one-time question Claude draws before it starts, whether to
 * turn on Code Mode, or an agent that has reported nothing since it started,
 * where nobody can name what holds it. Each is resolved in that terminal. */
const AGENT_INPUT_REASONS = [
	"terminal_dialog",
	"held_prompts",
	"first_run_prompt",
	"start_held",
] as const;

export type AgentInputReason = (typeof AGENT_INPUT_REASONS)[number];

const REASONS: ReadonlySet<string> = new Set<string>(AGENT_INPUT_REASONS);

/** The reasons only the person resolves, in that terminal. Any other wait may
 * be its lead's to answer first (#4149). */
const PERSON_ONLY_REASONS: ReadonlySet<string> = new Set<AgentInputReason>([
	"terminal_dialog",
	"held_prompts",
	"first_run_prompt",
]);

export function onlyPersonResolves(reason: string | undefined): boolean {
	return reason !== undefined && PERSON_ONLY_REASONS.has(reason);
}

/** The reason one Host record gives for its input wait. It rides only beside
 * `input_required`, and the held-prompts wait only beside the prompts it
 * counts; anything else is absent, a plain input wait, so a newer Host's
 * reason never invalidates the Host's semantic state. */
export function parseInputReason(
	runtime: Readonly<Record<string, unknown>>,
	heldPrompts: unknown,
): AgentInputReason | undefined {
	const reason = runtime.inputReason;
	if (
		runtime.attention !== "input_required" ||
		typeof reason !== "string" ||
		!REASONS.has(reason) ||
		(reason === "held_prompts" && heldPrompts === undefined)
	) {
		return undefined;
	}
	return reason as AgentInputReason;
}

/** The waits something in the agent's own terminal causes, which only an
 * answer there ends. */
type AgentTerminalWaitReason = Exclude<AgentInputReason, "held_prompts">;

/** The wait the Host raised itself, for a surface that says what it waits
 * on: a dialog in the agent's terminal, Claude's one-time Code Mode question,
 * a start that something in the terminal holds, or the messages its unsent
 * text holds. Each is resolved in that terminal, never with a reply. */
export type AgentHostWait =
	| { readonly reason: AgentTerminalWaitReason }
	| { readonly reason: "held_prompts"; readonly count: number };

/** The wait a running agent's Host raised itself, if any. The desktop and
 * the phone read it the same way. */
export function hostWaitOf(
	runtime:
		| {
				readonly lifecycle: string;
				readonly inputReason?: AgentInputReason;
				readonly heldPrompts?: { readonly count: number };
		  }
		| undefined,
): AgentHostWait | undefined {
	if (runtime?.lifecycle !== "running") return undefined;
	switch (runtime.inputReason) {
		case "terminal_dialog":
		case "first_run_prompt":
		case "start_held":
			return { reason: runtime.inputReason };
		case "held_prompts":
			return runtime.heldPrompts
				? { reason: "held_prompts", count: runtime.heldPrompts.count }
				: undefined;
		default:
			return undefined;
	}
}

/** Whether the wait is something the agent's terminal shows, answered there and
 * not with a reply. */
export function waitsInTerminal(wait: AgentHostWait | undefined): boolean {
	return wait !== undefined && wait.reason !== "held_prompts";
}
