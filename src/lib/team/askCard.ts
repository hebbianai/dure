// What the card under an agent's question shows (#2651): how its question
// was settled, what the person may send, and the one note beside it. The
// host keeps the question's state; this only reads it.
import type { TeamAnswerGiven, TeamAnswerValue, TeamAsk, TeamAskField, TeamMessage } from "@/lib/team/teamModel";

/** The most bytes one field's answer may be (`dure_team::ask`). */
export const FIELD_ANSWER_BYTES = 1024;

const encoder = new TextEncoder();

/** How the person settled the question at `seq`: with what they chose or
 * filled in for it, or in their own words. Unknown until the message that
 * settled it is in the conversation's messages, and once that message is
 * deleted, since the host then forgets what it answered. */
export function settledAnswer(
	ask: TeamAsk,
	seq: number,
	messages: readonly Pick<TeamMessage, "seq" | "answers" | "deletedAtMs">[] | undefined,
): TeamAnswerValue | "words" | undefined {
	if (ask.state !== "answered" || ask.settledBy === undefined) return undefined;
	const settling = messages?.find((message) => message.seq === ask.settledBy);
	if (!settling || settling.deletedAtMs !== undefined) return undefined;
	return (settling.answers?.seq === seq && settling.answers.value) || "words";
}

/** `value` cut to the bytes one field's answer may be, never inside a
 * character, so the box takes no more than the host would. */
export function withinFieldBytes(value: string): string {
	if (encoder.encode(value).length <= FIELD_ANSWER_BYTES) return value;
	let kept = "";
	let bytes = 0;
	for (const character of value) {
		bytes += encoder.encode(character).length;
		if (bytes > FIELD_ANSWER_BYTES) break;
		kept += character;
	}
	return kept;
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
	if (ask.state === "withdrawn") return "team.question.withdrawn";
	if (ask.state === "passed") return "team.question.passed";
	if (settled === "words") return "team.question.answeredInWords";
	if (ask.response?.kind === "unknown" && ask.state !== "answered") return "team.question.newerDure";
	return undefined;
}

/** The project the person may keep this question's answer for (#2846):
 * one they chose or filled in on its card, to a question that names its
 * project and asks no leave. Their own words may say more than it asked. */
export function keptFor(ask: TeamAsk, settled: TeamAnswerValue | "words" | undefined): string | undefined {
	if (ask.state !== "answered" || ask.permission || settled === undefined || settled === "words") return undefined;
	return settled.kind === "unknown" ? undefined : ask.project;
}
