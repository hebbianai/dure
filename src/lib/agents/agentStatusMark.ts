// How an agent's display state looks and what it is called: one table every
// client draws from. The desktop's ActivityDot and AgentActivityGlyph and the
// phone's session marks all read it; agent-status-mark.css turns the data
// attributes it returns into colour and motion, so no surface spells a
// state's look or its name.

import type { AgentDisplayState } from "@/lib/agents/agentStateModel";

/** What a state's colour means. Each stylesheet maps it to a status token:
 *  `live` is working (green), `attention` asks for the person (the accent the
 *  Needs you pill uses), `danger` is failure, `rest` is a finished turn and
 *  `neutral` is a state the mark can only report. */
type AgentStatusTone = "live" | "attention" | "danger" | "rest" | "neutral";

/** `breathe` is the one ongoing motion, for work in progress; `pulse` is a
 *  transition that ends by itself. `held` is a breath at rest: the ring stays
 *  where a breath begins, so a working mark that can't move still differs from
 *  the others by more than its colour. Reduced motion holds the breath and
 *  stills the pulse. */
type AgentStatusMotion = "breathe" | "held" | "pulse" | "still";

export interface AgentStatusMark {
	readonly tone: AgentStatusTone;
	/** Hollow says the agent runs nothing: its session is gone, or its
	 *  account is signed out; half says it is on its way, which keeps
	 *  connecting apart from unknown when reduced motion stills its pulse. */
	readonly fill: "solid" | "half" | "hollow";
	readonly motion: Exclude<AgentStatusMotion, "held">;
	/** Whether the mark rides on an agent's glyph as a corner badge. A
	 *  finished turn is the ordinary resting state and draws none. */
	readonly onGlyph: boolean;
	/** The translation key that names the state, the same on both apps. */
	readonly labelKey: string;
}

export const AGENT_STATUS_MARK: Readonly<
	Record<AgentDisplayState, AgentStatusMark>
> = {
	working: {
		tone: "live",
		fill: "solid",
		motion: "breathe",
		onGlyph: true,
		labelKey: "common.working",
	},
	waiting: {
		tone: "rest",
		fill: "solid",
		motion: "still",
		onGlyph: false,
		labelKey: "agents.status.awaitingResponse",
	},
	input: {
		tone: "attention",
		fill: "solid",
		motion: "still",
		onGlyph: true,
		labelKey: "agents.status.awaitingInput",
	},
	blocked: {
		tone: "attention",
		fill: "solid",
		motion: "still",
		onGlyph: true,
		labelKey: "agents.status.approvalRequired",
	},
	// Needs the person, and runs nothing until someone signs it in.
	signedOut: {
		tone: "attention",
		fill: "hollow",
		motion: "still",
		onGlyph: true,
		labelKey: "agents.status.signedOut",
	},
	// Stopped at its account's usage or rate limit: waits for the person's
	// choice rather than indicating a failure.
	limit: {
		tone: "attention",
		fill: "solid",
		motion: "still",
		onGlyph: true,
		labelKey: "agents.status.limitReached",
	},
	error: {
		tone: "danger",
		fill: "solid",
		motion: "still",
		onGlyph: true,
		labelKey: "agents.status.error",
	},
	connecting: {
		tone: "neutral",
		fill: "half",
		motion: "pulse",
		onGlyph: true,
		labelKey: "common.connecting",
	},
	exited: {
		tone: "neutral",
		fill: "hollow",
		motion: "still",
		onGlyph: true,
		labelKey: "common.exited",
	},
	unknown: {
		tone: "neutral",
		fill: "solid",
		motion: "still",
		onGlyph: true,
		labelKey: "agents.status.unknown",
	},
};

/** The attributes an element carries to draw a state's mark with the
 *  shared stylesheet. Spread onto a React element, or set one by one. A
 *  `still` mark — a summary standing for several agents — keeps the colour
 *  and drops the motion and the ring. A `held` one only waits to move on. */
export interface AgentStatusMarkData {
	readonly "data-agent-tone": AgentStatusTone;
	readonly "data-agent-fill": AgentStatusMark["fill"];
	readonly "data-agent-motion": AgentStatusMotion;
}

export function agentStatusMarkData(
	state: AgentDisplayState,
	{ still = false, held = false }: { still?: boolean; held?: boolean } = {},
): AgentStatusMarkData {
	const mark = AGENT_STATUS_MARK[state];
	return {
		"data-agent-tone": mark.tone,
		"data-agent-fill": mark.fill,
		"data-agent-motion": still
			? "still"
			: held
				? HELD_MOTION[mark.motion]
				: mark.motion,
	};
}

/** What each motion becomes while nothing may move. */
const HELD_MOTION: Readonly<Record<AgentStatusMark["motion"], AgentStatusMotion>> =
	{ breathe: "held", pulse: "still", still: "still" };

/** One breath of a working mark, in milliseconds. */
export const AGENT_BREATH_MS = 2800;

/** The inline style that locks a breathing mark to a clock all marks share:
 *  its animation starts `nowMs % AGENT_BREATH_MS` into a breath, so a mark
 *  drawn at any moment joins the breath already under way. A list rebuilt on
 *  every poll then does not restart it, and every working mark breathes
 *  together. `nowMs` is the time when the mark starts breathing: the document
 *  timeline's (`performance.now()`), or how long ago the window's marks, held
 *  while it was behind, began to breathe again. */
export function agentBreathStyle(nowMs: number): Record<string, string> {
	return {
		"--agent-status-breath-period": `${AGENT_BREATH_MS}ms`,
		"--agent-status-breath-delay": `${-Math.round(nowMs % AGENT_BREATH_MS)}ms`,
	};
}
