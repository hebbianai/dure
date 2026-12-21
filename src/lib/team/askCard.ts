// What the card under an agent's question shows (#2651): how its question
// was settled, what the person may send, and the one note beside it. The
// host keeps the question's state; this only reads it.
import type { TeamAnswerGiven, TeamAnswerValue, TeamAsk, TeamAskField, TeamMessage } from "@/lib/team/teamModel";

/** The most bytes one field's answer may be (`dure_team::ask`). */
export const FIELD_ANSWER_BYTES = 1024;

const encoder = new TextEncoder();

/** How the person settled the question: with what they chose or filled in,
 * or in their own words. Unknown until the message that settled it is in
 * the conversation's messages. */
export function settledAnswer(
	ask: TeamAsk,
	messages: readonly Pick<TeamMessage, "seq" | "answers">[] | undefined,
): TeamAnswerValue | "words" | undefined {
	if (ask.state !== "answered" || ask.settledBy === undefined) return undefined;
	const settling = messages?.find((message) => message.seq === ask.settledBy);
	if (!settling) return undefined;
	return settling.answers?.value ?? "words";
}

/** The fields' answer as the person filled them in, each trimmed, when it
 * can be sent: no value over the limit, and at least one not empty. */
export function fieldsAnswer(
	fields: readonly TeamAskField[],
	typed: Readonly<Record<string, string>>,
): Extract<TeamAnswerGiven, { kind: "fields" }> | undefined {
	const values = fields.map((field) => ({ id: field.id, value: (typed[field.id] ?? field.value ?? "").trim() }));
	if (values.every((entry) => entry.value === "")) return undefined;
	if (values.some((entry) => encoder.encode(entry.value).length > FIELD_ANSWER_BYTES)) return undefined;
	return { kind: "fields", values };
}

/** The one line beside a question that is not open, or that this build can't
 * draw. A form it can't draw is answered in a newer Dure, and never in
 * words: words would carry a secret typed into the box. */
export function askNoteKey(ask: TeamAsk, settled: TeamAnswerValue | "words" | undefined): string | undefined {
	if (ask.response?.kind === "unknown") return "team.question.newerDure";
	if (ask.state === "withdrawn") return "team.question.withdrawn";
	if (ask.state === "passed") return "team.question.passed";
	if (settled === "words") return "team.question.answeredInWords";
	return undefined;
}
