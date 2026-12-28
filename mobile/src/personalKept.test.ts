import { beforeEach, describe, expect, it } from "vitest";
import { type Draft, forgetLeftItems, keepWorkChoices, keptWorkChoices, keepDraft, keepLists, keepTalk, keptDraft, keptLists, keptTalk, putBack, type Unsent } from "./personalKept";

const page = (...bodies: string[]) => ({
	answer: "messages",
	with: { messages: bodies.map((body, index) => ({ seq: index + 1, body })), more: false },
});
const bodies = (answer: unknown) =>
	(answer as ReturnType<typeof page>).with.messages.map((message) => message.body.slice(0, 3));

describe("personalKept", () => {
	const list = { readAtMs: 1, answer: { answer: "recent" } };
	const paired = new Set(["hub-1", "hub-2", "hub-3"]);

	beforeEach(() => {
		localStorage.clear();
		keepLists(localStorage, new Map([["hub-1", list], ["hub-2", list]]), paired);
	});

	it("bounds the declined starts hidden on this phone and forgets them with the rest", async () => {
		const hidden = Object.fromEntries(Array.from({ length: 260 }, (_, i) => [`hub\nagent-${i}`, `["dm",1]@${i + 1}`]));
		keepWorkChoices(localStorage, { ...keptWorkChoices(localStorage), hidden });
		const read = keptWorkChoices(localStorage);
		expect(Object.keys(read.hidden)).toHaveLength(256);
		expect(read.hidden["hub\nagent-0"]).toBeUndefined();
		expect(read.hidden["hub\nagent-259"]).toBe(hidden["hub\nagent-259"]);
		const { forgetEverything } = await import("./phoneForget");
		forgetEverything();
		expect(keptWorkChoices(localStorage).hidden).toEqual({});
	});

	it("gives back each list and conversation as it was kept", () => {
		const talk = { readAtMs: 2, answer: page("Hi.") };
		keepTalk(localStorage, "hub-1", "cnv-1", talk);
		expect(keptLists(localStorage).get("hub-1")).toEqual(list);
		expect(keptTalk(localStorage, "hub-1", "cnv-1")).toMatchObject(talk);
		expect(keptTalk(localStorage, "hub-2", "cnv-1")).toBeUndefined();
	});

	it("keeps the ten conversations opened last", () => {
		for (let talk = 1; talk <= 12; talk += 1) {
			keepTalk(localStorage, "hub-1", `cnv-${talk}`, { readAtMs: talk, answer: page("Hi.") });
			// This one is opened again and again.
			keepTalk(localStorage, "hub-1", "cnv-1", { readAtMs: 100 + talk, answer: page("Hi.") });
		}
		const kept = Array.from({ length: 12 }, (_, index) => index + 1).filter((talk) =>
			keptTalk(localStorage, "hub-1", `cnv-${talk}`),
		);
		expect(kept).toEqual([1, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
	});

	it("keeps the newest messages of a long conversation, and says that older ones lie before", () => {
		const long = "x".repeat(30 * 1024);
		keepTalk(localStorage, "hub-1", "cnv-1", { readAtMs: 1, answer: page(`1: ${long}`, `2: ${long}`, `3: ${long}`) });
		const kept = keptTalk(localStorage, "hub-1", "cnv-1")?.answer;
		expect(bodies(kept)).toEqual(["2: ", "3: "]);
		expect(kept).toMatchObject({ with: { more: true } });
	});

	it("lets a computer's conversations go with its list", () => {
		keepTalk(localStorage, "hub-1", "cnv-1", { readAtMs: 1, answer: page("Hi.") });
		keepTalk(localStorage, "hub-2", "cnv-2", { readAtMs: 1, answer: page("Hi.") });
		keepLists(localStorage, new Map([["hub-2", list]]), paired);
		expect(keptTalk(localStorage, "hub-1", "cnv-1")).toBeUndefined();
		expect(keptTalk(localStorage, "hub-2", "cnv-2")).toBeDefined();
	});

	it("keeps what the person left in a field until it is empty, or its computer goes", () => {
		const draft = { text: "B, please.", answer: { text: "B, please.", clientId: "answer-1" } };
		keepDraft(localStorage, "hub-1", "cnv-1", draft);
		keepDraft(localStorage, "hub-2", "cnv-1", { text: "Later." });
		expect(keptDraft(localStorage, "hub-1", "cnv-1")).toMatchObject(draft);
		keepDraft(localStorage, "hub-1", "cnv-1", { text: " " });
		expect(keptDraft(localStorage, "hub-1", "cnv-1")).toBeUndefined();
		keepLists(localStorage, new Map(), new Set());
		// Its conversation may still be open, and is left only now.
		keepDraft(localStorage, "hub-2", "cnv-1", { text: "Later." });
		keepTalk(localStorage, "hub-2", "cnv-1", { readAtMs: 1, answer: page("Later.") });
		expect(JSON.stringify({ ...localStorage })).not.toContain("Later.");
	});

	it("keeps the files left in a field while the app runs, and only with it", () => {
		const items = [{ id: "c-1", name: "plan.pdf", file: new Blob(["plan"]) }];
		const answer = { text: "", clientId: "answer-1", files: ["c-1"] };
		keepDraft(localStorage, "hub-1", "cnv-1", { text: "", answer, items });
		keepDraft(localStorage, "hub-1", "cnv-2", { text: "Here.", items });
		expect(keptDraft(localStorage, "hub-1", "cnv-1")).toMatchObject({ text: "", answer, items });
		putBack(localStorage, "hub-1", "cnv-2", { text: "B." });
		expect(keptDraft(localStorage, "hub-1", "cnv-2")).toMatchObject({ text: "B.\nHere.", items });
		expect(JSON.stringify({ ...localStorage })).not.toContain("plan.pdf");

		forgetLeftItems();
		// The app was started again: the words are there, and that there were files.
		expect(keptDraft(localStorage, "hub-1", "cnv-1")).toEqual({ text: "", answer, filesLost: ["c-1"] });
		expect(keptDraft(localStorage, "hub-1", "cnv-2")).toEqual({ text: "B.\nHere.", filesLost: ["c-1"] });
		putBack(localStorage, "hub-1", "cnv-2", { text: "A." });
		expect(keptDraft(localStorage, "hub-1", "cnv-2")).toEqual({ text: "A.\nB.\nHere.", filesLost: ["c-1"] });

		keepDraft(localStorage, "hub-1", "cnv-2", { text: "Here.", items });
		keepDraft(localStorage, "hub-1", "cnv-2", { text: "" });
		keepDraft(localStorage, "hub-1", "cnv-2", { text: "Here." });
		expect(keptDraft(localStorage, "hub-1", "cnv-2")).toEqual({ text: "Here." });
	});

	it("keeps a draft before the first list lands and stops keeping it when the pairing goes", () => {
		const hasPlace = (id: string) => paired.has(id);
		keepDraft(localStorage, "hub-3", "cnv-1", { text: "First note" }, hasPlace);
		expect(keptDraft(localStorage, "hub-3", "cnv-1")?.text).toBe("First note");
		keepLists(localStorage, new Map(), new Set());
		keepDraft(localStorage, "hub-3", "cnv-1", { text: "Late edit" }, () => false);
		expect(keptDraft(localStorage, "hub-3", "cnv-1")).toBeUndefined();
	});

	it("puts an answer back for a paired computer whose list this phone doesn't have yet", () => {
		putBack(localStorage, "hub-3", "cnv-1", { text: "B, please.", clientId: "alert-1" });
		keepLists(localStorage, new Map([["hub-1", list]]), paired);
		expect(keptDraft(localStorage, "hub-3", "cnv-1")).toMatchObject({
			text: "B, please.",
			answer: { text: "B, please.", clientId: "alert-1" },
		});
		keepLists(localStorage, new Map([["hub-1", list]]), new Set(["hub-1"]));
		expect(keptDraft(localStorage, "hub-3", "cnv-1")).toBeUndefined();
	});

	it("puts an answer back before what is in the field, but after one that may have arrived", () => {
		const back = (conversation: string, left: Draft, unsent: Unsent) => {
			keepDraft(localStorage, "hub-1", conversation, left);
			putBack(localStorage, "hub-1", conversation, unsent);
			const { text, answer } = keptDraft(localStorage, "hub-1", conversation) ?? {};
			return { text, answer };
		};
		expect(back("cnv-1", { text: "And tell me." }, { text: "B.", clientId: "alert-1" })).toEqual({
			text: "B.\nAnd tell me.",
			answer: { text: "B.", clientId: "alert-1" },
		});
		const answer = { text: "A.", clientId: "answer-1" };
		expect(back("cnv-2", { text: "A.", answer }, { text: "B." })).toEqual({ text: "A.\nB.", answer });
		expect(back("cnv-3", { text: "A.", answer }, { text: "B.", clientId: "alert-1" })).toEqual({
			text: "A.\nB.",
			answer,
		});
	});

	it("keeps a reply target alongside text and unconfirmed answers, and drops invalid ones", () => {
		const draft: Draft = {
			text: "Yes, ship that.",
			replyTo: 4,
			answer: { text: "Yes, ship that.", clientId: "answer-7", replyTo: 4 },
		};
		keepDraft(localStorage, "hub-1", "cnv-1", draft);
		expect(keptDraft(localStorage, "hub-1", "cnv-1")).toEqual(draft);

		// A reply target alone stays until cleared.
		keepDraft(localStorage, "hub-1", "cnv-2", { text: "", replyTo: 2 });
		expect(keptDraft(localStorage, "hub-1", "cnv-2")).toEqual({ text: "", replyTo: 2 });
		keepDraft(localStorage, "hub-1", "cnv-2", { text: "" });
		expect(keptDraft(localStorage, "hub-1", "cnv-2")).toBeUndefined();

		localStorage.setItem(
			"dure.phone.personal.drafts.v1",
			JSON.stringify([{ hubId: "hub-1", conversation: "cnv-3", text: "Hi", replyTo: 0 }]),
		);
		expect(keptDraft(localStorage, "hub-1", "cnv-3")).toBeUndefined();
	});

	it("reads a store it can't use as an empty one", () => {
		for (const broken of ["{", "7", "[7]", JSON.stringify({ "hub-1": { readAtMs: "soon" } })]) {
			localStorage.setItem("dure.phone.personal.v1", broken);
			localStorage.setItem("dure.phone.personal.talks.v1", broken);
			localStorage.setItem("dure.phone.personal.drafts.v1", broken);
			expect(keptLists(localStorage).size).toBe(0);
			expect(keptTalk(localStorage, "hub-1", "cnv-1")).toBeUndefined();
			expect(keptDraft(localStorage, "hub-1", "cnv-1")).toBeUndefined();
		}
	});
});
