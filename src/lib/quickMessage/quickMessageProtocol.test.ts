import { describe, expect, it } from "vitest";
import {
	QUICK_MESSAGE_HIDDEN_EVENT,
	QUICK_MESSAGE_IN_BOX_EVENT,
	type QuickMessageIntent,
	type QuickMessageState,
	readQuickMessageInBox,
	readQuickMessageIntent,
	readQuickMessageState,
} from "@/lib/quickMessage/quickMessageProtocol";

const state: QuickMessageState = {
	host: "host-1",
	rev: 3,
	recipients: [
		{ id: "local\nlead", name: "Lead", detail: "This computer", provider: "claude", waits: true, kind: "message", files: true },
		{ id: "local\nray", name: "Ray", waits: false, kind: "opensInDure", files: false },
	],
	chosen: "local\nlead",
	draft: {
		body: "Ship it",
		files: [{ id: "file-1", fileName: "a.txt", mediaType: "text/plain", bytes: 4 }],
		sending: false,
		notice: { reason: "rate_limited", untilMs: 10 },
		quote: { is: "words", name: "Lead", words: "Shall I?" },
	},
	applied: { from: "box-1", seq: 7 },
};

/** The state the box's words were taken from when it said something. */
const ON = { host: "host-1", rev: 3 };

describe("readQuickMessageState", () => {
	it("reads a state as it was sent", () => {
		expect(readQuickMessageState(JSON.parse(JSON.stringify(state)))).toEqual(state);
		expect(readQuickMessageState({ ...state, chosen: null, draft: null })).toEqual({
			...state,
			chosen: null,
			draft: null,
		});
	});

	it("reads what an agent's own composer says of its draft", () => {
		const prompt: QuickMessageState = {
			...state,
			recipients: [{ id: "local\ncodex", name: "Codex", waits: false, kind: "prompt", files: true }],
			chosen: "local\ncodex",
			draft: {
				body: "Ship it",
				files: [],
				sending: false,
				held: "",
				failure: { message: "The backend did not answer.", detail: "backend_unreachable", cause: "timed out", atMs: 5, over: true },
			},
		};
		expect(readQuickMessageState(JSON.parse(JSON.stringify(prompt)))).toEqual(prompt);
		// A hold that is of the draft's own words says so, and only a hold does.
		const ofWords = { ...prompt, draft: { ...prompt.draft!, body: "/clear", heldForWords: "/clear" } };
		expect(readQuickMessageState(JSON.parse(JSON.stringify(ofWords)))).toEqual(ofWords);
		const { held: _, ...open } = ofWords.draft;
		expect(readQuickMessageState({ ...prompt, draft: open })?.draft).not.toHaveProperty("heldForWords");
		for (const draft of [
			{ ...prompt.draft, held: 3 },
			{ ...prompt.draft, heldForWords: true },
			{ ...prompt.draft, heldForWords: 3 },
			{ ...prompt.draft, failure: "failed" },
			{ ...prompt.draft, failure: { detail: "backend_unreachable" } },
			{ ...prompt.draft, failure: { message: "Failed.", over: false } },
		]) {
			expect(readQuickMessageState({ ...prompt, draft })).toBeUndefined();
		}
	});

	it("reads a draft that takes no edit now, and words the main window could not write", () => {
		const fixed: QuickMessageState = {
			...state,
			draft: { body: "Ship", files: [], sending: false, readOnly: true },
			applied: { from: "box-1", seq: 8, unwritten: true },
		};
		expect(readQuickMessageState(JSON.parse(JSON.stringify(fixed)))).toEqual(fixed);
		expect(readQuickMessageState({ ...fixed, draft: { ...fixed.draft, readOnly: false } })).toBeUndefined();
		expect(readQuickMessageState({ ...fixed, applied: { ...fixed.applied, unwritten: "no" } })).toBeUndefined();
	});

	it("reads the line of what only Dure can do, with Send on or off, and a draft that has none", () => {
		const waits: QuickMessageState = {
			...state,
			recipients: [{ id: "local\nclaude", name: "Claude", waits: true, kind: "prompt", files: true }],
			chosen: "local\nclaude",
			draft: { body: "Go on", files: [], sending: false, inDure: "Permission required" },
		};
		expect(readQuickMessageState(JSON.parse(JSON.stringify(waits)))).toEqual(waits);
		const ended: QuickMessageState = { ...waits, draft: { ...waits.draft!, held: "", inDure: "This session ended." } };
		expect(readQuickMessageState(JSON.parse(JSON.stringify(ended)))).toEqual(ended);
		// A main window from before the line sends none, and the box shows none:
		// the same draft, with Send as `held` says.
		const { inDure: _, ...before } = ended.draft!;
		expect(readQuickMessageState({ ...ended, draft: before })).toEqual({ ...ended, draft: before });
		expect(readQuickMessageState({ ...ended, draft: before })?.draft).not.toHaveProperty("inDure");
		// No words are no line, and anything but words is not a draft.
		expect(readQuickMessageState({ ...ended, draft: { ...before, inDure: "" } })?.draft).not.toHaveProperty("inDure");
		for (const inDure of [true, 3, { words: "Permission required" }, null]) {
			expect(readQuickMessageState({ ...ended, draft: { ...before, inDure } })).toBeUndefined();
		}
	});

	it("reads that the main window wrote none of an edit's words for another's change, and drops a state that does not say so plainly", () => {
		const refused = { ...state, applied: { from: "box-1", seq: 4, refused: true as const } };
		expect(readQuickMessageState(JSON.parse(JSON.stringify(refused)))?.applied).toEqual(refused.applied);
		expect(readQuickMessageState(state)?.applied).not.toHaveProperty("refused");
		expect(readQuickMessageState({ ...state, applied: { from: "box-1", seq: 4, refused: "yes" } })).toBeUndefined();
	});

	it("reads the showing a state names, and one that names none", () => {
		const named: QuickMessageState = { ...state, opening: { from: "box-1", count: 3 } };
		expect(readQuickMessageState(JSON.parse(JSON.stringify(named)))).toEqual(named);
		expect(readQuickMessageState(JSON.parse(JSON.stringify(state)))).not.toHaveProperty("opening");
		for (const opening of [3, {}, { from: "box-1" }, { from: "box-1", count: "3" }, { count: 3 }]) {
			expect(readQuickMessageState({ ...state, opening })).toBeUndefined();
		}
	});

	it("leaves out a provider it does not know, and drops what does not read", () => {
		const unknown = { ...state, recipients: [{ ...state.recipients[0], provider: "made-up" }] };
		expect(readQuickMessageState(unknown)?.recipients[0]?.provider).toBeUndefined();
		for (const bad of [
			null,
			[],
			{ ...state, rev: -1 },
			{ ...state, recipients: [{ ...state.recipients[0], kind: "other" }] },
			{ ...state, draft: { ...state.draft, files: [{ id: "file-1" }] } },
			{ ...state, draft: { ...state.draft, quote: { is: "words" } } },
			{ ...state, applied: {} },
			{ ...state, chosen: 3 },
		]) {
			expect(readQuickMessageState(bad)).toBeUndefined();
		}
	});
});

describe("QUICK_MESSAGE_HIDDEN_EVENT", () => {
	it("is the name the native side says it by", () => {
		expect(QUICK_MESSAGE_HIDDEN_EVENT).toBe("quick-message:hidden");
	});
});

describe("readQuickMessageInBox", () => {
	it("reads where the person is by the names the native side sends", () => {
		expect(QUICK_MESSAGE_IN_BOX_EVENT).toBe("quick-message:in-box");
		expect(readQuickMessageInBox({ inBox: true })).toBe(true);
		expect(readQuickMessageInBox({ inBox: false })).toBe(false);
	});

	it("drops what says neither", () => {
		for (const said of [undefined, null, {}, { inBox: "yes" }, { in_box: true }, true])
			expect(readQuickMessageInBox(said)).toBeUndefined();
	});
});

describe("readQuickMessageIntent", () => {
	it.each<QuickMessageIntent>([
		{ from: "box-1", on: ON, kind: "opened", opening: 2 },
		{ from: "box-1", on: ON, kind: "closed" },
		{ from: "box-1", on: ON, kind: "choose", seq: 1, id: "local\nlead" },
		{ from: "box-1", on: ON, kind: "write", seq: 2, to: "local\nlead", body: "Ship" },
		// Words to go after whatever the draft holds.
		{ from: "box-1", on: ON, kind: "write", seq: 2, to: "local\nlead", body: "Ship", after: true },
		{ from: "box-1", on: ON, kind: "send", seq: 3, to: "local\nlead", body: "Ship it" },
		{
			from: "box-1",
			on: ON,
			kind: "attach",
			seq: 4,
			to: "local\nlead",
			files: [{ id: "box-1:4:0", fileName: "a.txt", mediaType: "text/plain", bytes: 4, dataB64: "dGVzdA==" }],
		},
		{ from: "box-1", on: ON, kind: "detach", to: "local\nlead", id: "file-1" },
		{ from: "box-1", on: ON, kind: "unquote", to: "local\nlead" },
		{ from: "box-1", on: ON, kind: "dismiss", to: "local\nlead" },
		{ from: "box-1", on: ON, kind: "openInDure", id: "local\nray" },
		{ from: "box-1", on: ON, kind: "newAgent" },
	])("reads $kind as it was sent", (intent) => {
		expect(readQuickMessageIntent(JSON.parse(JSON.stringify(intent)))).toEqual(intent);
	});

	it("reads what a box says before it heard any main window: it names no state, and still opens", () => {
		const first: QuickMessageIntent = { from: "box-1", on: { host: "", rev: 0 }, kind: "opened", opening: 1 };
		expect(readQuickMessageIntent(JSON.parse(JSON.stringify(first)))).toEqual(first);
	});

	it("drops what does not read", () => {
		for (const bad of [
			undefined,
			{ on: ON, kind: "opened", opening: 1 },
			// That it opened, for no showing it counts.
			{ from: "box-1", on: ON, kind: "opened" },
			{ from: "box-1", on: ON, kind: "opened", opening: -1 },
			{ from: "box-1", on: ON, kind: "send", seq: 1, to: "local\nlead" },
			{ from: "box-1", on: ON, kind: "write", seq: 1.5, to: "local\nlead", body: "" },
			// A write that does not say plainly whether it goes after the draft.
			{ from: "box-1", on: ON, kind: "write", seq: 1, to: "local\nlead", body: "Ship", after: "yes" },
			{ from: "box-1", on: ON, kind: "write", seq: 1, to: "local\nlead", body: "Ship", after: false },
			{ from: "box-1", on: ON, kind: "attach", to: "local\nlead", files: [{ fileName: "a.txt" }] },
			// A file the box names no id for, or an attach it did not number.
			{
				from: "box-1",
				on: ON,
				kind: "attach",
				seq: 4,
				to: "local\nlead",
				files: [{ fileName: "a.txt", mediaType: "text/plain", bytes: 4, dataB64: "dGVzdA==" }],
			},
			{
				from: "box-1",
				on: ON,
				kind: "attach",
				to: "local\nlead",
				files: [{ id: "box-1:4:0", fileName: "a.txt", mediaType: "text/plain", bytes: 4, dataB64: "dGVzdA==" }],
			},
			{ from: "box-1", on: ON, kind: "post" },
			// One that does not say which state it was done on, or not a whole one.
			{ from: "box-1", kind: "write", seq: 2, to: "local\nlead", body: "Ship" },
			{ from: "box-1", on: { host: "host-1" }, kind: "write", seq: 2, to: "local\nlead", body: "Ship" },
			{ from: "box-1", on: { rev: 3 }, kind: "opened", opening: 1 },
		]) {
			expect(readQuickMessageIntent(bad)).toBeUndefined();
		}
	});
});
