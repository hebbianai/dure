import { afterEach, describe, expect, it, vi } from "vitest";
import type { QuickConversations } from "@/lib/quickMessage/quickMessageConversation";
import { installQuickMessageHost } from "@/lib/quickMessage/quickMessageHost";
import type { QuickTarget } from "@/lib/quickMessage/quickMessageModel";
import type { QuickMessageIntent, QuickMessageState } from "@/lib/quickMessage/quickMessageProtocol";
import { draftAt, draftPlace, useComposerDrafts } from "@/lib/team/composerDrafts";
import { conversationKey, type TeamMessage, type TeamOutcome } from "@/lib/team/teamModel";
import { writeFirstPlace } from "@/lib/work/sendWriteFirst";

const LEAD_AT = { organization: "org-1", conversation: "cnv-lead" };
const LEAD_PLACE = draftPlace(conversationKey(LEAD_AT.organization, LEAD_AT.conversation));
const RAY_PLACE = writeFirstPlace("local", "agent-ray");

const lead: QuickTarget = {
	recipient: { id: "local\nagent-lead", name: "Lead", provider: "claude", waits: true, kind: "message", files: true },
	profile: "local",
	place: LEAD_PLACE,
	conversation: LEAD_AT,
	agentId: "agent-lead",
};
const ray: QuickTarget = {
	recipient: { id: "local\nagent-ray", name: "Ray", waits: false, kind: "first", files: false },
	profile: "local",
	place: RAY_PLACE,
	agentId: "agent-ray",
};
const pi: QuickTarget = {
	recipient: { id: "local\nagent-pi", name: "Pi", waits: false, kind: "opensInDure", files: false },
	profile: "local",
	agentId: "agent-pi",
};

const message = (seq: number, author: string, body: string): TeamMessage => ({
	id: `m-${seq}`,
	conversation: LEAD_AT.conversation,
	seq,
	author,
	body,
	mentions: [],
	clientId: `c-${seq}`,
	createdAtMs: seq,
	replies: 0,
	shownAs: "agent",
});

const file = (id: string, fileName: string) => ({ id, fileName, mediaType: "text/plain", bytes: 4, dataB64: "dGVzdA==" });

/** A host over fakes: the box's side is `tell`, what it was told `states`. */
function rig() {
	let targets: QuickTarget[] = [lead, ray, pi];
	let changed = () => {};
	let heard: (intent: QuickMessageIntent) => void = () => {};
	const states: QuickMessageState[] = [];
	const answers: ((outcome: TeamOutcome) => void)[] = [];
	const post = vi.fn(() => new Promise<TeamOutcome>((resolve) => answers.push(resolve)));
	const conversations: QuickConversations = {
		client: "client-1" as never,
		post,
		ready: vi.fn(async () => {}),
		messages: () => [message(4, "prn-lead", "Shall I ship it?")],
		author: (principal) =>
			principal === "prn-lead"
				? { kind: "agent", id: "prn-lead", name: "lead-backend-name", handle: "lead", owner: "prn-me" }
				: undefined,
		subscribe: () => () => {},
		stop: vi.fn(),
	};
	const deps = {
		available: () => true,
		publish: vi.fn(async (state: QuickMessageState) => {
			states.push(state);
		}),
		onIntent: async (listener: (intent: QuickMessageIntent) => void) => {
			heard = listener;
			return () => {};
		},
		hide: vi.fn(async () => {}),
		read: () => targets,
		follow: (listener: () => void) => {
			changed = listener;
			return () => {
				changed = () => {};
			};
		},
		conversations: vi.fn(() => conversations),
		clientOf: () => "client-1",
		sendFirst: vi.fn(async () => ({ taken: true, kept: false })),
		openRow: vi.fn(async () => {}),
		newAgent: vi.fn(async () => {}),
		defer: (run: () => void) => setTimeout(run, 0),
		host: "host-1",
	};
	const stop = installQuickMessageHost(deps);
	/** Lets what was deferred run, and what it started. */
	const flush = async () => {
		for (let turn = 0; turn < 3; turn += 1) await new Promise((resolve) => setTimeout(resolve, 0));
	};
	return {
		deps,
		post,
		conversations,
		states,
		stop,
		flush,
		last: () => states[states.length - 1] as QuickMessageState,
		tell: async (intent: { kind: string; [key: string]: unknown }) => {
			// Delivered after the listener is registered, as Tauri does.
			await Promise.resolve();
			heard({ ...intent, from: "box-1" } as QuickMessageIntent);
			await flush();
		},
		answer: (outcome: TeamOutcome) => answers.shift()?.(outcome),
		setTargets(next: QuickTarget[]) {
			targets = next;
			changed();
		},
		changed: () => changed(),
	};
}

afterEach(() => {
	useComposerDrafts.setState(useComposerDrafts.getInitialState());
});

describe("installQuickMessageHost", () => {
	it("tells the box nothing until it opens, then Work's rows with nobody chosen", async () => {
		const host = rig();
		await host.flush();
		expect(host.states).toEqual([]);
		await host.tell({ kind: "opened" });
		expect(host.last()).toMatchObject({ host: "host-1", rev: 1, chosen: null, draft: null });
		expect(host.last().recipients.map((each) => each.kind)).toEqual(["message", "first", "opensInDure"]);
	});

	it("brings back each recipient's own draft as it is chosen", async () => {
		useComposerDrafts.getState().change(LEAD_PLACE, () => ({ body: "For the lead" }));
		useComposerDrafts.getState().change(RAY_PLACE, () => ({ body: "For Ray" }));
		const host = rig();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: lead.recipient.id });
		expect(host.last()).toMatchObject({ chosen: lead.recipient.id, draft: { body: "For the lead" } });
		expect(host.last().applied).toEqual({ from: "box-1", seq: 1 });
		await host.tell({ kind: "choose", seq: 2, id: ray.recipient.id });
		expect(host.last()).toMatchObject({ chosen: ray.recipient.id, draft: { body: "For Ray" } });
		expect(draftAt(useComposerDrafts.getState(), LEAD_PLACE).body).toBe("For the lead");
	});

	it("writes the box's words at Work's own place, and never into another's draft", async () => {
		const host = rig();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: lead.recipient.id });
		await host.tell({ kind: "write", seq: 2, to: lead.recipient.id, body: "Ship" });
		expect(draftAt(useComposerDrafts.getState(), LEAD_PLACE).body).toBe("Ship");
		expect(host.last()).toMatchObject({ draft: { body: "Ship" }, applied: { from: "box-1", seq: 2 } });
		// Words for one the box no longer shows land nowhere, and are answered.
		await host.tell({ kind: "write", seq: 3, to: ray.recipient.id, body: "Lost" });
		expect(draftAt(useComposerDrafts.getState(), RAY_PLACE).body).toBe("");
		expect(host.last().applied).toEqual({ from: "box-1", seq: 3 });
	});

	it("shows what is written in Work's box", async () => {
		const host = rig();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: lead.recipient.id });
		useComposerDrafts.getState().change(LEAD_PLACE, () => ({ body: "Typed in Work" }));
		await host.flush();
		expect(host.last().draft?.body).toBe("Typed in Work");
	});

	it("adds files with their bytes by the box's ids, and takes one away by its id, the others kept", async () => {
		const host = rig();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: lead.recipient.id });
		await host.tell({ kind: "attach", seq: 2, to: lead.recipient.id, files: [file("box-1:2:0", "a.txt"), file("box-1:2:1", "b.txt")] });
		const [a, b] = host.last().draft?.files ?? [];
		expect([a, b].map((each) => [each?.id, each?.fileName])).toEqual([
			["box-1:2:0", "a.txt"],
			["box-1:2:1", "b.txt"],
		]);
		expect(host.last().applied).toEqual({ from: "box-1", seq: 2 });
		expect(JSON.stringify(host.last())).not.toContain("dGVzdA==");
		await host.tell({ kind: "detach", to: lead.recipient.id, id: a?.id });
		expect(host.last().draft?.files).toEqual([b]);
		expect(draftAt(useComposerDrafts.getState(), LEAD_PLACE).files.map((each) => each.fileName)).toEqual(["b.txt"]);
	});

	it("posts once for two Sends while the first waits, then clears, remembers and hides", async () => {
		const host = rig();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: lead.recipient.id });
		await host.tell({ kind: "send", seq: 2, to: lead.recipient.id, body: "Ship it" });
		await host.tell({ kind: "send", seq: 3, to: lead.recipient.id, body: "Ship it" });
		await vi.waitFor(() => expect(host.post).toHaveBeenCalledOnce());
		expect(host.last().draft?.sending).toBe(true);
		host.answer({ taken: true });
		await vi.waitFor(() => expect(host.deps.hide).toHaveBeenCalledOnce());
		expect(draftAt(useComposerDrafts.getState(), LEAD_PLACE)).toMatchObject({ body: "", sending: false });
		// Shown again, the box is on the one it sent to.
		await host.tell({ kind: "opened" });
		expect(host.last()).toMatchObject({ chosen: lead.recipient.id, draft: { body: "" } });
		expect(host.post).toHaveBeenCalledOnce();
	});

	it("leaves the box open on the one picked while an earlier Send went, when that Send is taken", async () => {
		const host = rig();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: lead.recipient.id });
		await host.tell({ kind: "send", seq: 2, to: lead.recipient.id, body: "Ship it" });
		await vi.waitFor(() => expect(host.post).toHaveBeenCalledOnce());
		await host.tell({ kind: "choose", seq: 3, id: ray.recipient.id });
		await host.tell({ kind: "write", seq: 4, to: ray.recipient.id, body: "Hel" });
		host.answer({ taken: true });
		await vi.waitFor(() => expect(draftAt(useComposerDrafts.getState(), LEAD_PLACE).sending).toBe(false));
		await host.flush();
		expect(host.deps.hide).not.toHaveBeenCalled();
		expect(host.last()).toMatchObject({ chosen: ray.recipient.id, draft: { body: "Hel" } });
		await host.tell({ kind: "write", seq: 5, to: ray.recipient.id, body: "Hello" });
		expect(draftAt(useComposerDrafts.getState(), RAY_PLACE).body).toBe("Hello");
	});

	it("takes a box that speaks for shown, though it never heard it open", async () => {
		const host = rig();
		// This window started after the box opened, or took it over.
		await host.tell({ kind: "choose", seq: 1, id: lead.recipient.id });
		expect(host.last()).toMatchObject({ chosen: lead.recipient.id, applied: { from: "box-1", seq: 1 } });
		await host.tell({ kind: "write", seq: 2, to: lead.recipient.id, body: "Ship" });
		expect(host.last()).toMatchObject({ draft: { body: "Ship" }, applied: { from: "box-1", seq: 2 } });
		await host.tell({ kind: "closed" });
		await host.tell({ kind: "write", seq: 3, to: lead.recipient.id, body: "Ship it" });
		expect(host.last()).toMatchObject({ draft: { body: "Ship it" }, applied: { from: "box-1", seq: 3 } });
	});

	it("tells the box one state at a time, in order, and the latest after", async () => {
		const host = rig();
		const sent: (() => void)[] = [];
		host.deps.publish.mockImplementation(
			(state: QuickMessageState) =>
				new Promise<void>((resolve) => {
					host.states.push(state);
					sent.push(resolve);
				}),
		);
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: lead.recipient.id });
		useComposerDrafts.getState().change(LEAD_PLACE, () => ({ body: "Typed in Work" }));
		await host.flush();
		expect(host.states).toHaveLength(1);
		sent.shift()?.();
		await host.flush();
		expect(host.states).toHaveLength(2);
		expect(host.last()).toMatchObject({ rev: 2, chosen: lead.recipient.id, draft: { body: "Typed in Work" } });
	});

	it("changes neither files nor the reply of a draft on its way, so only what the box showed goes", async () => {
		useComposerDrafts.getState().change(LEAD_PLACE, () => ({ answers: { seq: 4 } }));
		const host = rig();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: lead.recipient.id });
		await host.tell({ kind: "attach", seq: 2, to: lead.recipient.id, files: [file("box-1:2:0", "a.txt")] });
		await host.tell({ kind: "send", seq: 3, to: lead.recipient.id, body: "Yes" });
		await vi.waitFor(() => expect(host.post).toHaveBeenCalledOnce());
		await host.tell({ kind: "detach", to: lead.recipient.id, id: "box-1:2:0" });
		await host.tell({ kind: "unquote", to: lead.recipient.id });
		await host.tell({ kind: "attach", seq: 4, to: lead.recipient.id, files: [file("box-1:4:0", "b.txt")] });
		const draft = draftAt(useComposerDrafts.getState(), LEAD_PLACE);
		expect(draft.files.map((each) => each.fileName)).toEqual(["a.txt"]);
		expect(draft.answers).toEqual({ seq: 4 });
		// The attach is answered: the box stops showing what the draft did not take.
		expect(host.last().applied).toEqual({ from: "box-1", seq: 4 });
	});

	it("keeps the words of a refused post, with why, and the box open", async () => {
		const host = rig();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: lead.recipient.id });
		await host.tell({ kind: "send", seq: 2, to: lead.recipient.id, body: "Ship it" });
		await vi.waitFor(() => expect(host.post).toHaveBeenCalledOnce());
		host.answer({ taken: false, notice: { reason: "denied" } });
		await vi.waitFor(() => expect(host.last().draft?.sending).toBe(false));
		expect(host.last().draft).toMatchObject({ body: "Ship it", notice: { reason: "denied" } });
		expect(host.deps.hide).not.toHaveBeenCalled();
		await host.tell({ kind: "dismiss", to: lead.recipient.id });
		expect(host.last().draft?.notice).toBeUndefined();
	});

	it("says a post the device keeps was not sent yet, as Work clears it", async () => {
		const host = rig();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: lead.recipient.id });
		await host.tell({ kind: "send", seq: 2, to: lead.recipient.id, body: "Ship it" });
		await vi.waitFor(() => expect(host.post).toHaveBeenCalledOnce());
		host.answer({ taken: false, notice: { reason: "not_sent" } });
		await vi.waitFor(() => expect(host.last().draft?.notice).toEqual({ reason: "not_sent" }));
		expect(host.last().draft?.body).toBe("");
		expect(host.deps.hide).not.toHaveBeenCalled();
	});

	it("shows the message the draft answers, by the name the box shows", async () => {
		useComposerDrafts.getState().change(LEAD_PLACE, () => ({ body: "Yes", answers: { seq: 4 } }));
		const host = rig();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: lead.recipient.id });
		expect(host.last().draft?.quote).toEqual({ is: "words", name: "Lead", words: "Shall I ship it?" });
		await host.tell({ kind: "unquote", to: lead.recipient.id });
		expect(host.last().draft?.quote).toBeUndefined();
		expect(draftAt(useComposerDrafts.getState(), LEAD_PLACE).answers).toBeUndefined();
	});

	it("sends the first words to an agent as Work's box does", async () => {
		const host = rig();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: ray.recipient.id });
		await host.tell({ kind: "send", seq: 2, to: ray.recipient.id, body: "Hello" });
		await vi.waitFor(() => expect(host.deps.hide).toHaveBeenCalledOnce());
		expect(host.deps.sendFirst).toHaveBeenCalledWith(RAY_PLACE, { profile: "local", agentId: "agent-ray" });
		expect(draftAt(useComposerDrafts.getState(), RAY_PLACE).body).toBe("Hello");
	});

	it("chooses nobody once the chosen one is gone, nor when it comes back", async () => {
		const host = rig();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: lead.recipient.id });
		host.setTargets([ray, pi]);
		await host.flush();
		expect(host.last().chosen).toBeNull();
		host.setTargets([lead, ray, pi]);
		await host.flush();
		expect(host.last().chosen).toBeNull();
	});

	it("opens in Work an agent only Work writes to, and New, with Dure in front before the box hides, sending nothing", async () => {
		const host = rig();
		let inFront = () => {};
		host.deps.openRow.mockReturnValueOnce(
			new Promise<void>((done) => {
				inFront = () => done();
			}),
		);
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: pi.recipient.id });
		expect(host.last().chosen).toBeNull();
		await host.tell({ kind: "openInDure", id: pi.recipient.id });
		expect(host.deps.openRow).toHaveBeenCalledWith({ key: pi.recipient.id, agentId: "agent-pi" });
		// The box keeps the focus until Dure has it, so nothing gives the front back.
		expect(host.deps.hide).not.toHaveBeenCalled();
		inFront();
		await host.flush();
		expect(host.deps.hide).toHaveBeenCalledOnce();
		// New that failed to open still puts the box away, after Dure came forward.
		const warned = vi.spyOn(console, "warn").mockImplementation(() => {});
		host.deps.newAgent.mockRejectedValueOnce(new Error("New did not open"));
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "newAgent" });
		const [newAt = Number.POSITIVE_INFINITY] = host.deps.newAgent.mock.invocationCallOrder;
		const [, hiddenAt = 0] = host.deps.hide.mock.invocationCallOrder;
		expect(hiddenAt).toBeGreaterThan(newAt);
		expect(warned).toHaveBeenCalledOnce();
		warned.mockRestore();
		expect(host.post).not.toHaveBeenCalled();
		expect(host.deps.sendFirst).not.toHaveBeenCalled();
	});

	it("tells the box nothing when nothing changed, and nothing once it is closed", async () => {
		const host = rig();
		await host.tell({ kind: "opened" });
		const told = host.states.length;
		host.changed();
		await host.flush();
		expect(host.states).toHaveLength(told);
		await host.tell({ kind: "closed" });
		useComposerDrafts.getState().change(LEAD_PLACE, () => ({ body: "Later" }));
		host.changed();
		await host.flush();
		expect(host.states).toHaveLength(told);
	});

	it("holds the chosen conversation's workspace only while the box is open", async () => {
		const host = rig();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: lead.recipient.id });
		expect(host.deps.conversations).toHaveBeenCalledOnce();
		expect(host.conversations.ready).toHaveBeenCalledWith(LEAD_AT);
		await host.tell({ kind: "closed" });
		expect(host.conversations.stop).toHaveBeenCalledOnce();
		host.stop();
	});
});
