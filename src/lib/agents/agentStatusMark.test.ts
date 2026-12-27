import { describe, expect, it } from "vitest";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import {
	AGENT_BREATH_MS,
	AGENT_STATUS_MARK,
	agentBreathStyle,
	agentStatusMarkData,
} from "@/lib/agents/agentStatusMark";

const STATES = Object.keys(AGENT_STATUS_MARK) as AgentDisplayState[];
const statesWhere = (match: (state: AgentDisplayState) => boolean) =>
	STATES.filter(match).sort();

describe("agent status mark", () => {
	it("makes working the one green state and the one that breathes", () => {
		expect(
			statesWhere((state) => AGENT_STATUS_MARK[state].tone === "live"),
		).toEqual(["working"]);
		expect(
			statesWhere((state) => AGENT_STATUS_MARK[state].motion === "breathe"),
		).toEqual(["working"]);
	});

	it("spends the accent only on what waits for the person, and red on failure", () => {
		expect(
			statesWhere((state) => AGENT_STATUS_MARK[state].tone === "attention"),
		).toEqual(["blocked", "input", "limit", "signedOut"]);
		expect(
			statesWhere((state) => AGENT_STATUS_MARK[state].tone === "danger"),
		).toEqual(["error"]);
		expect(AGENT_STATUS_MARK.limit).toMatchObject({
			tone: "attention",
			fill: "solid",
			motion: "still",
			onGlyph: true,
			labelKey: "agents.status.limitReached",
		});
	});

	it("keeps a finished turn quiet, connecting a passing pulse, exited and signed out hollow", () => {
		expect(AGENT_STATUS_MARK.waiting).toMatchObject({
			tone: "rest",
			fill: "solid",
			motion: "still",
			onGlyph: false,
		});
		expect(AGENT_STATUS_MARK.connecting.motion).toBe("pulse");
		// Half-filled, so reduced motion still tells it from unknown.
		expect(AGENT_STATUS_MARK.connecting.fill).toBe("half");
		expect(AGENT_STATUS_MARK.unknown.fill).toBe("solid");
		// Hollow runs nothing; its tone tells a gone session from one that
		// waits for a sign-in.
		expect(
			statesWhere((state) => AGENT_STATUS_MARK[state].fill === "hollow"),
		).toEqual(["exited", "signedOut"]);
		expect(AGENT_STATUS_MARK.signedOut.tone).not.toBe(AGENT_STATUS_MARK.exited.tone);
		expect(AGENT_STATUS_MARK.unknown.tone).toBe("neutral");
	});

	it("puts every state but the resting one on an agent's glyph", () => {
		expect(statesWhere((state) => !AGENT_STATUS_MARK[state].onGlyph)).toEqual([
			"waiting",
		]);
	});

	it("names every state, each with its own words", () => {
		const keys = STATES.map((state) => AGENT_STATUS_MARK[state].labelKey);
		expect(new Set(keys).size).toBe(STATES.length);
		expect(AGENT_STATUS_MARK.unknown.labelKey).toBe("agents.status.unknown");
	});

	it("stills a summary mark without changing its colour", () => {
		expect(agentStatusMarkData("working", { still: true })).toEqual({
			"data-agent-tone": "live",
			"data-agent-fill": "solid",
			"data-agent-motion": "still",
		});
	});

	it("holds a breath that can't move, so working keeps a shape of its own", () => {
		const motion = (state: AgentDisplayState) =>
			agentStatusMarkData(state, { held: true })["data-agent-motion"];
		expect(STATES.filter((state) => motion(state) === "held")).toEqual([
			"working",
		]);
		// Every other state stands still, as connecting does half-filled.
		expect(new Set(STATES.map(motion))).toEqual(new Set(["held", "still"]));
		// A summary stands for several agents: no ring, held or not.
		expect(
			agentStatusMarkData("working", { still: true, held: true })[
				"data-agent-motion"
			],
		).toBe("still");
	});

	it("locks a breath to the document clock", () => {
		expect(agentBreathStyle(AGENT_BREATH_MS * 3 + 700)).toEqual({
			"--agent-status-breath-period": `${AGENT_BREATH_MS}ms`,
			"--agent-status-breath-delay": "-700ms",
		});
	});

	it("hands the stylesheet the mark as data attributes", () => {
		expect(agentStatusMarkData("working")).toEqual({
			"data-agent-tone": "live",
			"data-agent-fill": "solid",
			"data-agent-motion": "breathe",
		});
		expect(agentStatusMarkData("exited")).toEqual({
			"data-agent-tone": "neutral",
			"data-agent-fill": "hollow",
			"data-agent-motion": "still",
		});
	});
});
