// What an agent asked the person in the Channels QA fixture's direct
// conversation (#2651): one question in each state its card shows.
import type { PrincipalId, TeamAsk, TeamMessage } from "@/lib/team/teamModel";

const CONVERSATION = "d-atlas";
const AGENT = "a-atlas";

/** Atlas's questions to `viewer` after the conversation's first two messages,
 * at times `at(hour, minute)` gives: answered with a choice, answered in
 * words, withdrawn, a form this build can't draw, and choices and fields
 * still open. */
export function atlasAsks(at: (hour: number, minute: number) => number, viewer: PrincipalId): TeamMessage[] {
	const message = (seq: number, author: PrincipalId, createdAtMs: number, body: string, extra: Partial<TeamMessage> = {}) => ({
		id: `${CONVERSATION}:${seq}`,
		conversation: CONVERSATION,
		seq,
		author,
		body,
		mentions: [],
		clientId: `fixture-ask-${seq}`,
		createdAtMs,
		replies: 0,
		...extra,
	});
	const select = (most: number, ...labels: string[]): TeamAsk["response"] => ({
		kind: "select",
		options: labels.map((label, index) => ({ id: `o${index + 1}`, label })),
		minSelections: 1,
		maxSelections: most,
	});
	return [
		message(3, AGENT, at(9, 10), "Two ways to fix the dropped refresh token. Which one?", {
			ask: {
				response: select(1, "Keep the old tokens for a week", "Start fresh"),
				state: "answered",
				settledBy: 4,
				settledAtMs: at(9, 12),
			},
		}),
		message(4, viewer, at(9, 12), "Start fresh", {
			answers: { seq: 3, value: { kind: "select", optionIds: ["o2"] } },
		}),
		message(5, AGENT, at(9, 30), "Is the old sign-in page still used anywhere?", {
			ask: { response: select(1, "Yes", "No"), state: "answered", settledBy: 6, settledAtMs: at(9, 33) },
		}),
		message(6, viewer, at(9, 33), "Only by the admin tools, I think. Check there first."),
		message(7, AGENT, at(9, 50), "Should I also clean up the session table?", {
			ask: { response: select(1, "Yes", "Not now"), state: "withdrawn" },
		}),
		message(8, AGENT, at(10, 5), "The npm token for publishing, please.", {
			ask: { response: { kind: "unknown" }, state: "open" },
		}),
		message(9, AGENT, at(10, 20), "Which checks should run before the release?", {
			ask: { response: select(3, "Unit tests", "The layout smoke", "A full native run"), state: "open" },
		}),
		message(10, AGENT, at(10, 21), "And when should it go out?", {
			ask: {
				response: {
					kind: "fields",
					fields: [
						{ id: "when", label: "When should it go out?", value: "Tomorrow, 9:00 AM" },
						{ id: "who", label: "Who signs it off?" },
					],
				},
				state: "open",
			},
		}),
	];
}
