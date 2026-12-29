// What the card under an agent's question shows (#2651): how its question
// was settled, what the person may send, and the one note beside it. The
// host keeps the question's state; this only reads it.
import type {
	TeamAnswerGiven,
	TeamAnswerValue,
	TeamAsk,
	TeamAskField,
	TeamHeldSecret,
	TeamMessage,
	TeamSecretActions,
} from "@/lib/team/teamModel";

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
	if (ask.state !== "answered") return undefined;
	if (ask.settledBy === undefined) {
		// The phone gets no settling sequence. An explicit reply still names the question.
		if (ask.response?.kind !== "secretElsewhere") return undefined;
		return messages?.find(({ answers, deletedAtMs }) =>
			deletedAtMs === undefined && answers?.seq === seq && answers.value?.kind === "secret",
		)?.answers?.value;
	}
	const settling = messages?.find((message) => message.seq === ask.settledBy);
	if (!settling || settling.deletedAtMs !== undefined) return undefined;
	return (settling.answers?.seq === seq && settling.answers.value) || "words";
}

const SECRET_GIVEN_ENDING = ": given, once";
const SECRET_DECLINED_ENDING = ": not given";

/** Localize a secret reply from its structured answer and known ending.
 * `answers.value.given` decides what is said; if the reply was edited or
 * deleted, or doesn't end with the matching ending, keep its words as they are. */
export function messageDisplayBody(
	message: Pick<TeamMessage, "body" | "answers" | "deletedAtMs" | "editedAtMs">,
	t: (key: string) => string,
): string {
	const { answers, body } = message;
	if (message.deletedAtMs !== undefined || message.editedAtMs !== undefined) return body;
	if (answers?.value?.kind !== "secret") return body;
	const { given } = answers.value;
	const ending = given ? SECRET_GIVEN_ENDING : SECRET_DECLINED_ENDING;
	if (!body.endsWith(ending)) return body;
	const label = body.slice(0, -ending.length);
	if (!label.trim()) return body;
	return `${label}: ${t(given ? "team.secret.given" : "team.secret.declined")}`;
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

/** The line of a question that says what its agent goes on with without an
 * answer (#2843): by when, and what, while it is open; what the agent went
 * on with once it passed. The agent's words are shown whole. */
export function askOtherwise(
	ask: TeamAsk,
): { key: "team.question.otherwise"; byMs: number; otherwise: string } | { key: "team.question.wentOnWith"; otherwise: string } | undefined {
	const { otherwise } = ask;
	if (!otherwise) return undefined;
	if (ask.state === "open" && ask.byMs !== undefined) return { key: "team.question.otherwise", byMs: ask.byMs, otherwise };
	if (ask.state === "passed") return { key: "team.question.wentOnWith", otherwise };
	return undefined;
}

/** Whether the person may still answer it: while it is open, and once it
 * passed, as the host takes a choice or the fields then (#2843). */
export function askTakesAnswer(ask: TeamAsk): boolean {
	return ask.state === "open" || ask.state === "passed";
}

/** The project the person may keep this question's answer for (#2846):
 * one they chose or filled in on its card, to a question that names its
 * project and asks no leave. Their own words may say more than it asked,
 * and a value given for one command holds for that command alone. */
export function keptFor(ask: TeamAsk, settled: TeamAnswerValue | "words" | undefined): string | undefined {
	if (ask.state !== "answered" || ask.permission || settled === undefined || settled === "words") return undefined;
	return settled.kind === "unknown" || settled.kind === "secret" ? undefined : ask.project;
}

/** Count characters as the host does for a visible card label. */
export function secretLabelProblem(label: string): "empty" | "long" | undefined {
	const name = label.trim();
	if (!name) return "empty";
	return Array.from(name).length > 80 ? "long" : undefined;
}

/** The fewest and the most bytes a value may be (`personal_secret.rs`). */
const SECRET_VALUE_BYTES = { fewest: 4, most: 4096 } as const;

/** Why a value can't be given, as this computer's backend would refuse it:
 * one line, 4 to 4,096 bytes, no control character. */
export function secretValueProblem(value: string): "lines" | "short" | "long" | "control" | undefined {
	if (/[\r\n\u2028\u2029]/.test(value)) return "lines";
	if (/\p{Cc}/u.test(value)) return "control";
	const encoded = encoder.encode(value);
	const bytes = encoded.length;
	encoded.fill(0);
	if (bytes < SECRET_VALUE_BYTES.fewest) return "short";
	if (bytes > SECRET_VALUE_BYTES.most) return "long";
	return undefined;
}

/** Whether pasted text holds more than one line, once one line break at
 * its end is left out: a box of one line would join the lines silently. */
export function pastesLines(pasted: string): boolean {
	return /[\r\n]/.test(pasted.replace(/\r?\n$/, ""));
}

/** What a secret's card shows (#2843):
 * - `give`: the box and its buttons, where this computer's backend takes
 *   the value;
 * - `elsewhere`: that it can't be given here;
 * - `held`: given, until `untilMs`, and the button that takes it back;
 * - `released`, `used`, `takenBack`, `timeUp`, `declined`: how it ended;
 * - `given`: given, where this client can't read what became of it;
 * - `gone`: given, and the backend that held it no longer knows it, as
 *   after it restarted;
 * - `closed`: the question ended another way, which its note says. */
export type SecretCardView =
	| { view: "give" }
	| { view: "elsewhere" }
	| { view: "held"; untilMs: number }
	| { view: "released"; atMs?: number }
	| { view: "used" | "takenBack" | "timeUp" | "expired" | "stopped" | "declined" | "given" | "gone" | "closed" };

/** Both clients get "Phone" from the holder for a device without a visible name. */
export function secretSourceText(phone: string | undefined, t: (key: string, vars?: Record<string, string>) => string): string {
	if (!phone) return t("team.secret.fromComputer");
	if (phone === "Phone") return t("team.secret.fromUnnamedPhone");
	return t("team.secret.givenFrom", { phone });
}

export function secretGiven(settled: TeamAnswerValue | "words" | undefined): boolean | undefined {
	return settled !== "words" && settled?.kind === "secret" ? settled.given : undefined;
}

/** The view of a secret's card, from the question, how it was settled, and
 * what this computer's backend holds of it. `held` is undefined where no
 * backend is asked or it has not answered yet, and an empty list where it
 * holds nothing of this card. A value held past its hour is gone: the
 * backend refuses to read it, though it may not have said so yet. */
export function secretCardView(
	ask: TeamAsk,
	settled: TeamAnswerValue | "words" | undefined,
	held: TeamHeldSecret | "none" | undefined,
	here: boolean,
	nowMs: number,
	release?: TeamSecretActions["release"],
): SecretCardView {
	const status = heldView(held, nowMs, release);
	if (status) return status;
	const given = secretGiven(settled);
	if (given !== undefined) {
		if (!given) return { view: "declined" };
		return held === "none" ? { view: "gone" } : { view: "given" };
	}
	if (ask.state === "open") return here ? { view: "give" } : { view: "elsewhere" };
	return { view: "closed" };
}

export function heldView(
	held: TeamHeldSecret | "none" | undefined, nowMs: number, release: TeamSecretActions["release"] | undefined,
): SecretCardView | undefined {
	if (held !== undefined && held !== "none") {
		if (held.state === "stopped") return { view: "stopped" };
		if (held.state === "held" && held.timed) return { view: "held", untilMs: held.untilMs };
		if (held.state === "held") return held.untilMs > nowMs ? { view: "held", untilMs: held.untilMs } : { view: "timeUp" };
		if (held.state === "used")
			return release === "once" ? { view: "released", atMs: held.endedAtMs } : { view: "used" };
		if (held.state === "taken_back") return { view: "takenBack" };
		if (held.state === "time_up") return { view: held.timed ? "expired" : "timeUp" };
		return { view: "given" };
	}
	return undefined;
}

/** The local minute a datetime-local input shows, with the offset at that
 * minute (the week can straddle a change of clocks). */
export function localMinute(ms: number): string {
	return new Date(ms - new Date(ms).getTimezoneOffset() * 60_000).toISOString().slice(0, 16);
}

export function answerTimes(nowMs: number, choice?: string, pickedAt = nowMs) {
	const hour = 3_600_000;
	const last = nowMs + 7 * 24 * hour;
	const initial = localMinute(nowMs + hour);
	let deadline = Date.parse(choice ?? "");
	// The clock can show the same minute twice. Use its second occurrence
	// only if the first was already past when the person picked it.
	if (deadline <= pickedAt) {
		const offset = (ms: number) => new Date(ms).getTimezoneOffset();
		const repeated = deadline + (offset(deadline + 24 * hour) - offset(deadline)) * 60_000;
		if (repeated > deadline && localMinute(repeated) === choice) deadline = repeated;
	}
	return {
		initial, min: localMinute(nowMs + 60_000), max: localMinute(last),
		// Reject a skipped hour: Date otherwise silently moves it ahead.
		deadline: deadline > nowMs && deadline <= last && localMinute(deadline) === choice ? deadline : undefined,
	};
}
