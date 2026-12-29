import { describe, expect, it } from "vitest";
import {
	answerTimes,
	localMinute,
	askNoteKey,
	askOtherwise,
	askTakesAnswer,
	FIELD_ANSWER_BYTES,
	fieldsAnswer,
	keptFor,
	messageDisplayBody,
	pastesLines,
	secretCardView,
	secretSourceText,
	secretValueProblem,
	secretLabelProblem,
	settledAnswer,
	withinFieldBytes,
} from "@/lib/team/askCard";
import type { TeamAnswerValue, TeamAsk, TeamHeldSecret } from "@/lib/team/teamModel";
import { teamEnglishTranslations } from "@/locales/en/team";
import { team as teamKoreanTranslations } from "@/locales/ko/team";

it("shares source wording for computer, named and unnamed phone cards", () => {
	const words = (key: string, vars?: Record<string, string>) => vars?.phone ?? key;
	expect(secretSourceText(undefined, words)).toBe("team.secret.fromComputer");
	expect(secretSourceText("Phone", words)).toBe("team.secret.fromUnnamedPhone");
	expect(secretSourceText("Study phone", words)).toBe("Study phone");
});

const choices: TeamAsk["response"] = {
	kind: "select",
	options: [
		{ id: "o1", label: "Yes" },
		{ id: "o2", label: "No" },
	],
	minSelections: 1,
	maxSelections: 1,
};

describe("the card under a question", () => {
	it("says by when and what the agent goes on with, and once it passed what it went on with (#2843)", () => {
		const otherwise = "I'll keep the old tokens, and ask again on Monday if that fails";
		const open: TeamAsk = { response: choices, state: "open", otherwise, byMs: 1_800_000_000_000 };
		expect(askOtherwise(open)).toEqual({ key: "team.question.otherwise", byMs: 1_800_000_000_000, otherwise });
		expect(askOtherwise({ ...open, state: "passed" })).toEqual({ key: "team.question.wentOnWith", otherwise });
		for (const state of ["answered", "withdrawn"] as const) expect(askOtherwise({ ...open, state })).toBeUndefined();
		expect(askOtherwise({ response: choices, state: "open" })).toBeUndefined();
		expect(askOtherwise({ response: choices, state: "open", byMs: 1 })).toBeUndefined();
		// One that passed still takes the person's choice; one settled does not.
		expect(askTakesAnswer(open)).toBe(true);
		expect(askTakesAnswer({ ...open, state: "passed" })).toBe(true);
		for (const state of ["answered", "withdrawn", "unknown"] as const) expect(askTakesAnswer({ ...open, state })).toBe(false);
	});

	it("reads the phone's explicit reply only for its own answered request", () => {
		const ask: TeamAsk = { response: { kind: "secretElsewhere" }, state: "answered" };
		const reply = { seq: 4, answers: { seq: 3, value: { kind: "secret" as const, given: false } } };
		expect(settledAnswer(ask, 3, [reply])).toEqual(reply.answers.value);
		expect(settledAnswer(ask, 2, [reply])).toBeUndefined();
		expect(settledAnswer(ask, 3, [{ ...reply, deletedAtMs: 5 }])).toBeUndefined();
		expect(settledAnswer({ ...ask, state: "open" }, 3, [reply])).toBeUndefined();
	});

	it("knows how the question was settled once the settling message is there", () => {
		const answered: TeamAsk = { response: choices, state: "answered", settledBy: 4 };
		const chose = { seq: 4, answers: { seq: 3, value: { kind: "select" as const, optionIds: ["o2"] } } };
		expect(settledAnswer(answered, 3, [{ seq: 3 }, chose])).toEqual({ kind: "select", optionIds: ["o2"] });
		expect(settledAnswer(answered, 3, [{ seq: 3 }, { seq: 4 }])).toBe("words");
		// What answered another question is not this one's choice.
		expect(settledAnswer({ ...answered }, 2, [chose])).toBe("words");
		// Not loaded yet, or deleted since: it says nothing rather than guess.
		expect(settledAnswer(answered, 3, [{ seq: 3 }])).toBeUndefined();
		expect(settledAnswer(answered, 3, [{ seq: 4, deletedAtMs: 1 }])).toBeUndefined();
		expect(settledAnswer({ response: choices, state: "open" }, 3, [chose])).toBeUndefined();
	});

	it("sends fields trimmed, with at least one filled in and none over the limit", () => {
		const fields = [
			{ id: "when", label: "When?", value: "Tomorrow" },
			{ id: "who", label: "Who?" },
		];
		expect(fieldsAnswer(fields, {})).toEqual({
			kind: "fields",
			values: [
				{ id: "when", value: "Tomorrow" },
				{ id: "who", value: "" },
			],
		});
		expect(fieldsAnswer(fields, { when: "  Monday ", who: " Ana" })).toEqual({
			kind: "fields",
			values: [
				{ id: "when", value: "Monday" },
				{ id: "who", value: "Ana" },
			],
		});
		expect(fieldsAnswer(fields, { when: "   " })).toBeUndefined();
		// Bytes, as the host counts them: 343 three-byte characters are over.
		expect(fieldsAnswer(fields, { who: "가".repeat(Math.ceil(FIELD_ANSWER_BYTES / 3) + 1) })).toBeUndefined();
		expect(fieldsAnswer(fields, { who: "a".repeat(FIELD_ANSWER_BYTES) })).toBeDefined();
	});

	it("takes into a field no more bytes than the host would, never half a character", () => {
		expect(withinFieldBytes("Ana")).toBe("Ana");
		const cut = withinFieldBytes("가".repeat(400));
		expect(cut).toBe("가".repeat(Math.floor(FIELD_ANSWER_BYTES / 3)));
		expect(fieldsAnswer([{ id: "who", label: "Who?" }], { who: cut })).toBeDefined();
	});

	it("says a form it can't draw is answered in a newer Dure, and never asks for words", () => {
		const unknown: TeamAsk = { response: { kind: "unknown" }, state: "open" };
		expect(askNoteKey(unknown, undefined)).toBe("team.question.newerDure");
		// Once it is settled, how it was settled is the note.
		expect(askNoteKey({ ...unknown, state: "answered" }, "words")).toBe("team.question.answeredInWords");
		expect(askNoteKey({ ...unknown, state: "answered" }, { kind: "unknown" })).toBeUndefined();
		expect(askNoteKey({ ...unknown, state: "withdrawn" }, undefined)).toBe("team.question.withdrawn");
		expect(askNoteKey({ response: choices, state: "withdrawn" }, undefined)).toBe("team.question.withdrawn");
		expect(askNoteKey({ response: choices, state: "passed" }, undefined)).toBe("team.question.passed");
		expect(askNoteKey({ response: choices, state: "answered" }, "words")).toBe("team.question.answeredInWords");
		expect(askNoteKey({ response: choices, state: "answered" }, { kind: "select", optionIds: ["o1"] })).toBeUndefined();
		expect(askNoteKey({ response: choices, state: "open" }, undefined)).toBeUndefined();
	});

	it("offers to keep only an answer chosen or filled in, to a question that names its project and asks no leave (#2846)", () => {
		const project = "/work/dure/.git";
		const answered: TeamAsk = { response: choices, state: "answered", project };
		const chosen: TeamAnswerValue = { kind: "select", optionIds: ["o1"] };
		expect(keptFor(answered, chosen)).toBe(project);
		expect(keptFor(answered, { kind: "fields", values: [{ id: "f1", value: "Monday" }] })).toBe(project);
		// The person's own words may say more than it asked.
		expect(keptFor(answered, "words")).toBeUndefined();
		expect(keptFor(answered, { kind: "unknown" })).toBeUndefined();
		// Not settled yet, or the settling message is not read.
		expect(keptFor(answered, undefined)).toBeUndefined();
		expect(keptFor({ ...answered, state: "open" }, chosen)).toBeUndefined();
		expect(keptFor({ ...answered, state: "passed" }, chosen)).toBeUndefined();
		// Leave is given each time.
		expect(keptFor({ ...answered, permission: true }, chosen)).toBeUndefined();
		// A backend from before names no project.
		expect(keptFor({ response: choices, state: "answered" }, chosen)).toBeUndefined();
	});
});

describe("the card of a value an agent's command asks for (#2843)", () => {
	it("uses the trimmed visible label and counts Unicode characters", () => {
		expect(secretLabelProblem("   ")).toBe("empty");
		expect(secretLabelProblem(` ${"🗝".repeat(80)} `)).toBeUndefined();
		expect(secretLabelProblem("🗝".repeat(81))).toBe("long");
	});

	const secret: TeamAsk["response"] = {
		kind: "secret",
		label: "npm token",
		name: "NPM_TOKEN",
		command: "npm publish",
		folder: "/work/app",
	};
	const open: TeamAsk = { response: secret, state: "open", project: "app" };
	const answered: TeamAsk = { response: secret, state: "answered", settledBy: 4, project: "app" };
	it.each([
		["en", teamEnglishTranslations, "Given once", "Declined"],
		["ko", teamKoreanTranslations, "한 번 줬습니다", "거절했습니다"],
	] as const)("formats secret replies from the structured answer and known ending in %s", (_, catalog, accepted, declined) => {
		const t = (key: string) => catalog[key];
		const reply = (body: string, given: boolean) => ({ body, answers: { seq: 3, value: { kind: "secret" as const, given } } });
		expect(messageDisplayBody(reply("npm token: given, once", true), t)).toBe(`npm token: ${accepted}`);
		expect(messageDisplayBody(reply("npm token: not given", false), t)).toBe(`npm token: ${declined}`);
		expect(messageDisplayBody(reply("prod: npm token: given, once", true), t)).toBe(`prod: npm token: ${accepted}`);
		// Without a structured answer value, keep the original words.
		expect(messageDisplayBody({ body: "npm token: given, once", answers: { seq: 3 } }, t)).toBe("npm token: given, once");
		// Mismatched or unknown ending, blank label, or edited/deleted replies stay as written.
		for (const unchanged of [
			reply("npm token: not given", true),
			reply("npm token: given, once", false),
			reply("arbitrary text", true),
			reply(": given, once", true),
			reply("   : not given", false),
			{ ...reply("npm token: given, once", true), deletedAtMs: 1 },
			{ ...reply("npm token: given, once", true), editedAtMs: 1 },
		]) {
			expect(messageDisplayBody(unchanged, t)).toBe(unchanged.body);
		}
	});

	const held = (state: TeamHeldSecret["state"]): TeamHeldSecret => ({
		seq: 3,
		givenAtMs: 1_000,
		untilMs: 3_601_000,
		state,
	});

	it("takes one line of 4 to 4,096 bytes without a control character, as the backend does", () => {
		expect(secretValueProblem("tok-3141")).toBeUndefined();
		expect(secretValueProblem("abc")).toBe("short");
		// Bytes, not characters: these two are four bytes.
		expect(secretValueProblem("éé")).toBeUndefined();
		expect(secretValueProblem("a".repeat(4096))).toBeUndefined();
		expect(secretValueProblem("a".repeat(4097))).toBe("long");
		expect(secretValueProblem("line one\nline two")).toBe("lines");
		expect(secretValueProblem("tok\r")).toBe("lines");
		expect(secretValueProblem("tok\tab")).toBe("control");
	});

	it("tells a paste of several lines from one with a line break at its end", () => {
		expect(pastesLines("tok-3141\n")).toBe(false);
		expect(pastesLines("tok-3141\r\n")).toBe(false);
		expect(pastesLines("tok-3141")).toBe(false);
		expect(pastesLines("-----BEGIN KEY-----\nabc\n-----END KEY-----\n")).toBe(true);
	});

	it("asks for the value only where this computer's backend takes it", () => {
		expect(secretCardView(open, undefined, undefined, true, 0)).toEqual({ view: "give" });
		expect(secretCardView(open, undefined, "none", true, 0)).toEqual({ view: "give" });
		expect(secretCardView(open, undefined, undefined, false, 0)).toEqual({ view: "elsewhere" });
		expect(secretCardView({ ...open, state: "withdrawn" }, undefined, "none", true, 0)).toEqual({ view: "closed" });
	});

	it("shows where a value given stands, as the backend holds it", () => {
		const given: TeamAnswerValue = { kind: "secret", given: true };
		expect(secretCardView(answered, given, held("held"), true, 2_000)).toEqual({ view: "held", untilMs: 3_601_000 });
		// Past its hour it is gone, though the backend has not said so yet.
		expect(secretCardView(answered, given, held("held"), true, 3_601_000)).toEqual({ view: "timeUp" });
		expect(secretCardView(answered, given, held("used"), true, 2_000)).toEqual({ view: "used" });
		expect(secretCardView(answered, given, { ...held("used"), endedAtMs: 1_500 }, true, 2_000, "once")).toEqual({
			view: "released",
			atMs: 1_500,
		});
		expect(secretCardView(answered, given, held("taken_back"), true, 2_000)).toEqual({ view: "takenBack" });
		expect(secretCardView(answered, given, held("time_up"), true, 2_000)).toEqual({ view: "timeUp" });
		expect(secretCardView(answered, given, held("unknown"), true, 2_000)).toEqual({ view: "given" });
		// Held by no backend any more, as after it restarted; not read yet,
		// or read where it isn't held, it was given all the same.
		expect(secretCardView(answered, given, "none", true, 2_000)).toEqual({ view: "gone" });
		expect(secretCardView(answered, given, undefined, true, 2_000)).toEqual({ view: "given" });
		expect(secretCardView(answered, given, undefined, false, 2_000)).toEqual({ view: "given" });
		expect(secretCardView(answered, { kind: "secret", given: false }, "none", true, 2_000)).toEqual({
			view: "declined",
		});
	});

	it("never offers to keep a value as decided for the project", () => {
		expect(keptFor(answered, { kind: "secret", given: true })).toBeUndefined();
		expect(keptFor(answered, { kind: "secret", given: false })).toBeUndefined();
	});
});

it("limits local choices to the backend's next seven days", () => {
	const now = new Date(2026, 0, 1, 9, 30).getTime();
	const last = now + 7 * 24 * 3_600_000;
	const { initial, min, max } = answerTimes(now);
	expect(initial).toBe("2026-01-01T10:30");
	expect(min).toBe("2026-01-01T09:31");
	expect(max).toBe(localMinute(last));
	expect(answerTimes(now, max).deadline).toBe(last);
	for (const choice of ["", localMinute(now), localMinute(last + 60_000), "2026-01-04T24:00"])
		expect(answerTimes(now, choice).deadline).toBeUndefined();
});
