import { afterEach, describe, expect, it, vi } from "vitest";
import type { NativeAgentPromptSent } from "@/lib/agents/chat/nativeAgentDraft";
import { t } from "@/lib/i18n";
import type { QuickConversations } from "@/lib/quickMessage/quickMessageConversation";
import { installQuickMessageHost } from "@/lib/quickMessage/quickMessageHost";
import {
	mirrorAttach,
	mirrorChoose,
	mirrorLeaves,
	mirrorOn,
	mirrorSend,
	mirrorShown,
	mirrorState,
	mirrorWrite,
	quickMirror,
} from "@/lib/quickMessage/quickMessageMirror";
import type { QuickTarget } from "@/lib/quickMessage/quickMessageModel";
import {
	type QuickPromptAgent,
	type QuickPromptPort,
	quickPromptDraftAt,
	useQuickPrompt,
} from "@/lib/quickMessage/quickMessagePrompt";
import type { QuickMessageIntent, QuickMessageState } from "@/lib/quickMessage/quickMessageProtocol";
import { draftAt, draftPlace, useComposerDrafts } from "@/lib/team/composerDrafts";
import { conversationKey, type TeamMessage, type TeamOutcome } from "@/lib/team/teamModel";
import { writeFirstPlace } from "@/lib/work/sendWriteFirst";
import { useStore } from "@/store";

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

/** An agent whose box in Work is its own composer, and where that composer
 * keeps its draft. */
const CODEX_DRAFT = { agentId: "agent-codex", backendProfileId: "local", interactionSessionId: "native:agent-codex" };
const codex: QuickTarget = {
	recipient: { id: "local\nagent-codex", name: "Codex", provider: "codex", waits: false, kind: "prompt", files: true },
	profile: "local",
	agentId: "agent-codex",
	prompt: { agentId: "agent-codex", sessionId: "session-codex", draft: CODEX_DRAFT, read: "read-1", files: true },
};
const codexDraft = () => quickPromptDraftAt(useStore.getState().chatDrafts, CODEX_DRAFT);
const WORKING = "The agent is working. You can send when the current turn ends.";
const UNAVAILABLE = "The agent is not running.";

/** Codex's composer as the main window runs it for the box: what it says
 * now is `say`, and each Send it is asked for waits for `answer`. */
function composer() {
	const answers: ((sent: NativeAgentPromptSent | undefined) => void)[] = [];
	const submit = vi.fn(() => new Promise<NativeAgentPromptSent | undefined>((resolve) => answers.push(resolve)));
	const edited = vi.fn();
	return {
		submit,
		edited,
		say: (said: Partial<QuickPromptPort> = {}) =>
			useQuickPrompt.getState().hand({ row: codex.recipient.id, sending: false, submit, edited, ...said }),
		answer: (sent: NativeAgentPromptSent | undefined) => answers.shift()?.(sent),
	};
}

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

/** The hosts a test started: each is stopped after it, so none of them
 * answers what a later test's stores say. */
const started: (() => void)[] = [];

/** A host over fakes: the box's side is `tell`, what it was told `states`.
 * `defer` runs what the host puts off, in place of a timer. */
function rig({ defer = (run: () => void) => void setTimeout(run, 0) } = {}) {
	let targets: QuickTarget[] | ((chosen?: string) => QuickTarget[]) = [lead, ray, pi];
	/** The box's showings, as it counts them: one more each time it says it
	 * opened after it closed. */
	let showings = 0;
	let closed = true;
	let changed = () => {};
	let heard: (intent: QuickMessageIntent) => void = () => {};
	const states: QuickMessageState[] = [];
	const answers: ((outcome: TeamOutcome) => void)[] = [];
	const post = vi.fn(() => new Promise<TeamOutcome>((resolve) => answers.push(resolve)));
	const conversations: QuickConversations = {
		client: "client-1" as never,
		viewer: "prn-me",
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
		hide: vi.fn(async (_handedOver: boolean) => {}),
		read: (chosen?: string) => (typeof targets === "function" ? targets(chosen) : targets),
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
		openPane: vi.fn(async () => true),
		newAgent: vi.fn(async () => {}),
		defer,
		host: "host-1",
	};
	const stop = installQuickMessageHost(deps);
	started.push(stop);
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
		/** The box says `intent`: done on the last state it was sent, unless
		 * the intent names another (`on`). That it opened is said for the
		 * showing it is in, unless the intent numbers one (`opening`). */
		tell: async (intent: { kind: string; [key: string]: unknown }) => {
			// Delivered after the listener is registered, as Tauri does.
			await Promise.resolve();
			const on = { host: "host-1", rev: states[states.length - 1]?.rev ?? 0 };
			if (intent.kind === "opened") {
				if (typeof intent.opening === "number") showings = intent.opening;
				else if (closed) showings += 1;
				closed = false;
			}
			if (intent.kind === "closed") closed = true;
			const opening = intent.kind === "opened" ? { opening: showings } : {};
			heard({ on, ...opening, ...intent, from: "box-1" } as QuickMessageIntent);
			await flush();
		},
		/** The number of the box's next showing. */
		nextShowing: () => showings + 1,
		answer: (outcome: TeamOutcome) => answers.shift()?.(outcome),
		setTargets(next: QuickTarget[] | ((chosen?: string) => QuickTarget[])) {
			targets = next;
			changed();
		},
		changed: () => changed(),
	};
}

type Told = { kind: string; [key: string]: unknown };

/** The box over `host`: its words as its own mirror keeps them, taking
 * each state the host sent, and what it tells the host as the person
 * chooses and types. What the person does, they do on the states the host
 * had sent by then. As it comes up it keeps what the person does (`types`,
 * `enters`, `adds`) until the host answers that showing: `hears` gives what
 * it tells the host then. */
function boxOver(host: ReturnType<typeof rig>) {
	let mirror = quickMirror("box-1");
	let last: QuickMessageState | undefined;
	let taken = 0;
	let kept: Told[] = [];
	const tells: Told[] = [];
	const take = () => {
		for (const state of host.states.slice(taken)) {
			const verdict = mirrorState(mirror, state);
			if (!verdict) continue;
			mirror = verdict.mirror;
			last = state;
			if (verdict.first === "same") tells.push(...kept.map((each) => ({ ...each, on: mirrorOn(mirror) })));
			if (verdict.first) kept = [];
			tells.push(...verdict.asks.map((ask) => ({ ...ask, on: mirrorOn(mirror) })));
		}
		taken = host.states.length;
	};
	const attached = (fileName: string) => {
		const added = mirrorAttach(mirror, [{ fileName, mediaType: "text/plain", bytes: 4 }]);
		mirror = added.mirror;
		return { kind: "attach", seq: added.seq, to: mirror.to, files: [file(added.ids[0] as string, fileName)] };
	};
	return {
		shows() {
			take();
			return { to: mirror.to, body: mirror.body };
		},
		/** The box comes up, and says so: what it shows the person types on. */
		shown() {
			take();
			const opening = host.nextShowing();
			mirror = mirrorShown(mirror, last, opening).mirror;
			kept = [];
			return { kind: "opened", opening, on: mirrorOn(mirror) };
		},
		/** Typed before the host answered this showing: told to nobody yet. */
		types(body: string) {
			mirror = mirrorWrite(mirror, body);
		},
		/** Enter before the host answered this showing. */
		enters() {
			mirror = mirrorSend(mirror);
		},
		/** A file added before the host answered this showing. */
		adds(fileName: string) {
			kept.push(attached(fileName));
		},
		/** The person turns from the one just chosen before the box took the
		 * host's answer: what it tells of the words typed for that one. */
		leaves() {
			const left = mirrorLeaves(mirror);
			if (!left.ask) throw new Error("no words were typed for one just chosen");
			mirror = left.mirror;
			return { ...left.ask, on: mirrorOn(mirror) };
		},
		/** What the box tells the host for the states it sent, in order. */
		hears() {
			take();
			return tells.splice(0);
		},
		choose(id: string) {
			take();
			// What was kept was for the one shown before.
			kept = [];
			mirror = mirrorChoose(mirror, id);
			return { kind: "choose", seq: mirror.seq, id, on: mirrorOn(mirror) };
		},
		write(body: string) {
			take();
			mirror = mirrorWrite(mirror, body);
			return { kind: "write", seq: mirror.seq, to: mirror.to, body, on: mirrorOn(mirror) };
		},
		send() {
			take();
			const { to, body } = mirror;
			mirror = mirrorSend(mirror);
			return { kind: "send", seq: mirror.seq, to, body, on: mirrorOn(mirror) };
		},
		attach(fileName: string) {
			take();
			return { ...attached(fileName), on: mirrorOn(mirror) };
		},
	};
}

afterEach(() => {
	for (const stop of started.splice(0)) stop();
	useComposerDrafts.setState(useComposerDrafts.getInitialState());
	useQuickPrompt.setState(useQuickPrompt.getInitialState(), true);
	useStore.setState({ chatDrafts: {}, chatDraftMoves: {} });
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
		// Words for one the box no longer shows have nobody to be kept for: they
		// are answered as unwritten, and a Send of them sends none.
		await host.tell({ kind: "write", seq: 3, to: ray.recipient.id, body: "Kept in the box" });
		expect(draftAt(useComposerDrafts.getState(), RAY_PLACE).body).toBe("");
		expect(host.last().applied).toEqual({ from: "box-1", seq: 3, unwritten: true });
		await host.tell({ kind: "send", seq: 4, to: ray.recipient.id, body: "Kept in the box" });
		expect(host.last().applied).toEqual({ from: "box-1", seq: 4, unwritten: true });
		expect(host.deps.sendFirst).not.toHaveBeenCalled();
		expect(host.post).not.toHaveBeenCalled();
		// The next words it writes are written again.
		await host.tell({ kind: "write", seq: 5, to: lead.recipient.id, body: "Ship it" });
		expect(host.last().draft?.body).toBe("Ship it");
		expect(host.last().applied).toEqual({ from: "box-1", seq: 5 });
		// So are another's, once the box chose them: it shows their words then.
		await host.tell({ kind: "write", seq: 6, to: ray.recipient.id, body: "Kept in the box" });
		expect(host.last().applied).toEqual({ from: "box-1", seq: 6, unwritten: true });
		await host.tell({ kind: "choose", seq: 7, id: ray.recipient.id });
		expect(host.last()).toMatchObject({ chosen: ray.recipient.id, draft: { body: "" } });
		expect(host.last().applied).toEqual({ from: "box-1", seq: 7 });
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
		// The person goes back to the app the box came over.
		expect(host.deps.hide).toHaveBeenLastCalledWith(false);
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

	it("leaves a box that was hidden while its Send went, and is shown again, as it is when that Send is taken: it is told the draft, cleared, and what it sends next hides it", async () => {
		const host = rig();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: lead.recipient.id });
		await host.tell({ kind: "send", seq: 2, to: lead.recipient.id, body: "Ship it" });
		await vi.waitFor(() => expect(host.post).toHaveBeenCalledOnce());
		// Hidden with a Send on its way it does not say it closed. Shown again,
		// it numbers a new showing, and is shown the draft still going.
		await host.tell({ kind: "opened", opening: 2 });
		expect(host.last()).toMatchObject({ opening: { from: "box-1", count: 2 }, draft: { body: "Ship it", sending: true } });
		host.answer({ taken: true });
		await vi.waitFor(() => expect(draftAt(useComposerDrafts.getState(), LEAD_PLACE).sending).toBe(false));
		await host.flush();
		expect(host.deps.hide).not.toHaveBeenCalled();
		expect(host.last()).toMatchObject({ chosen: lead.recipient.id, draft: { body: "", sending: false } });
		// What the person sends from this showing hides it, as ever.
		await host.tell({ kind: "send", seq: 3, to: lead.recipient.id, body: "And tag it" });
		await vi.waitFor(() => expect(host.post).toHaveBeenCalledTimes(2));
		host.answer({ taken: true });
		await vi.waitFor(() => expect(host.deps.hide).toHaveBeenCalledOnce());
		expect(draftAt(useComposerDrafts.getState(), LEAD_PLACE)).toMatchObject({ body: "", sending: false });
	});

	it("takes a box that speaks for shown, though it never heard it open", async () => {
		const host = rig();
		// This window started after the box opened, or took it over.
		await host.tell({ kind: "choose", seq: 1, id: lead.recipient.id });
		expect(host.last()).toMatchObject({ chosen: lead.recipient.id, applied: { from: "box-1", seq: 1 } });
		await host.tell({ kind: "write", seq: 2, to: lead.recipient.id, body: "Ship" });
		expect(host.last()).toMatchObject({ draft: { body: "Ship" }, applied: { from: "box-1", seq: 2 } });
		await host.tell({ kind: "closed" });
		// Words after that show it is open again. Typed on what it showed
		// before it closed, they are not written: it is told what to show, and
		// what is typed on that is written.
		const told = host.states.length;
		await host.tell({ kind: "write", seq: 3, to: lead.recipient.id, body: "Ship it" });
		expect(host.states.length).toBe(told + 1);
		expect(host.last()).toMatchObject({ draft: { body: "Ship" }, applied: { from: "box-1", seq: 3 } });
		await host.tell({ kind: "write", seq: 4, to: lead.recipient.id, body: "Ship it" });
		expect(host.last()).toMatchObject({ draft: { body: "Ship it" }, applied: { from: "box-1", seq: 4 } });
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

	it("quotes an agent missing from the people by its current Work name", async () => {
		useComposerDrafts.getState().change(LEAD_PLACE, () => ({ answers: { seq: 4 } }));
		const host = rig();
		host.conversations.author = () => undefined;
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: lead.recipient.id });
		expect(host.last().draft?.quote).toEqual({ is: "words", name: "Lead", words: "Shall I ship it?" });
		host.setTargets([{ ...lead, recipient: { ...lead.recipient, name: "Reviewer" } }]);
		await host.flush();
		expect(host.last().draft?.quote).toEqual({ is: "words", name: "Reviewer", words: "Shall I ship it?" });
	});

	it("keeps the person's name on a quote of their own message", async () => {
		useComposerDrafts.getState().change(LEAD_PLACE, () => ({ answers: { seq: 4 } }));
		const host = rig();
		host.conversations.messages = () => [{ ...message(4, "prn-me", "Ship it"), shownAs: "local" }];
		host.conversations.author = () => ({ kind: "person", id: "prn-me", name: "You", handle: "you" });
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: lead.recipient.id });
		expect(host.last().draft?.quote).toEqual({ is: "words", name: "You", words: "Ship it" });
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
		expect(host.deps.openRow).toHaveBeenCalledWith({ key: pi.recipient.id });
		// The box keeps the focus until Dure has it, so nothing gives the front back.
		expect(host.deps.hide).not.toHaveBeenCalled();
		inFront();
		await host.flush();
		expect(host.deps.hide).toHaveBeenCalledOnce();
		// Dure has the front now: the app the box came over does not get it back.
		expect(host.deps.hide).toHaveBeenLastCalledWith(true);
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

	it("wants an agent's own composer only while the box is open with that agent chosen", async () => {
		const host = rig();
		host.setTargets([lead, codex]);
		const wanted = () => useQuickPrompt.getState().wanted;
		await host.tell({ kind: "opened" });
		expect(wanted()).toBeUndefined();
		await host.tell({ kind: "choose", seq: 1, id: codex.recipient.id });
		expect(wanted()).toEqual({ ...codex.prompt, row: codex.recipient.id });
		await host.tell({ kind: "choose", seq: 2, id: lead.recipient.id });
		expect(wanted()).toBeUndefined();
		await host.tell({ kind: "choose", seq: 3, id: codex.recipient.id });
		expect(wanted()?.row).toBe(codex.recipient.id);
		await host.tell({ kind: "closed" });
		expect(wanted()).toBeUndefined();
		// Shown again, it is the one last chosen, and wanted again.
		await host.tell({ kind: "opened" });
		expect(host.last().chosen).toBe(codex.recipient.id);
		expect(wanted()?.row).toBe(codex.recipient.id);
		host.stop();
		expect(wanted()).toBeUndefined();
	});

	it("shows the draft the agent's own composer keeps, words and files, and writes the box's there", async () => {
		useStore.getState().updateChatDraft(CODEX_DRAFT, () => ({
			text: "Typed in Work",
			attachments: [{ fileName: "shot.png", dataB64: "dGVzdA==" }],
		}));
		const host = rig();
		host.setTargets([lead, codex]);
		const codexComposer = composer();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: codex.recipient.id });
		// At once, before the composer runs and says anything of Send.
		expect(host.states.find((state) => state.chosen === codex.recipient.id)?.draft).toEqual({
			body: "Typed in Work",
			files: [{ id: "file-1", fileName: "shot.png", mediaType: "", bytes: 4 }],
			sending: false,
		});
		codexComposer.say();
		await host.flush();
		expect(host.last().draft?.held).toBeUndefined();
		await host.tell({ kind: "write", seq: 2, to: codex.recipient.id, body: "Typed in the box" });
		expect(codexDraft().text).toBe("Typed in the box");
		expect(codexComposer.edited).toHaveBeenCalledOnce();
		expect(host.last()).toMatchObject({ draft: { body: "Typed in the box" }, applied: { from: "box-1", seq: 2 } });
		// Typed in the pane's or Work's composer, the box shows it.
		useStore.getState().updateChatDraft(CODEX_DRAFT, (draft) => ({ ...draft, text: "Typed in the pane" }));
		await host.flush();
		expect(host.last().draft?.body).toBe("Typed in the pane");
		// Files go into the same draft, by the box's ids, and come out by id.
		await host.tell({ kind: "attach", seq: 3, to: codex.recipient.id, files: [file("box-1:3:0", "a.txt")] });
		expect(host.last().draft?.files.map((each) => [each.id, each.fileName])).toEqual([
			["file-1", "shot.png"],
			["box-1:3:0", "a.txt"],
		]);
		expect(JSON.stringify(host.last())).not.toContain("dGVzdA==");
		await host.tell({ kind: "detach", to: codex.recipient.id, id: "file-1" });
		expect(codexDraft().attachments).toEqual([{ fileName: "a.txt", dataB64: "dGVzdA==" }]);
		// No other draft took any of it.
		expect(draftAt(useComposerDrafts.getState(), LEAD_PLACE).body).toBe("");
	});

	it("sends by the agent's own composer, once for two Sends, then remembers the agent and hides", async () => {
		const host = rig();
		host.setTargets([lead, codex]);
		const codexComposer = composer();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: codex.recipient.id });
		codexComposer.say();
		await host.tell({ kind: "send", seq: 2, to: codex.recipient.id, body: "Ship it" });
		await host.tell({ kind: "send", seq: 3, to: codex.recipient.id, body: "Ship it" });
		expect(codexComposer.submit).toHaveBeenCalledOnce();
		// The words the composer sends are the draft's, written before it is asked.
		expect(codexDraft().text).toBe("Ship it");
		expect(host.last().draft).toMatchObject({ body: "Ship it", sending: true });
		// What goes is what the box showed at Send: words written since are
		// not in the draft, which is what the box is told stands.
		await host.tell({ kind: "write", seq: 4, to: codex.recipient.id, body: "Ship it now" });
		expect(codexDraft().text).toBe("Ship it");
		expect(host.last()).toMatchObject({ draft: { body: "Ship it", sending: true } });
		expect(host.last().applied).toEqual({ from: "box-1", seq: 4 });
		expect(host.post).not.toHaveBeenCalled();
		expect(host.deps.sendFirst).not.toHaveBeenCalled();
		codexComposer.answer("sent");
		await vi.waitFor(() => expect(host.deps.hide).toHaveBeenCalledOnce());
		await host.tell({ kind: "opened" });
		expect(host.last().chosen).toBe(codex.recipient.id);
	});

	it("leaves a box that was hidden while an agent's composer sent, and is shown again, as it is once that Send went, also a Send that waited for the composer", async () => {
		const host = rig();
		host.setTargets([lead, codex]);
		const codexComposer = composer();
		/** The composer's Send went: it cleared its draft, as it does. */
		const went = async () => {
			useStore.getState().updateChatDraft(CODEX_DRAFT, () => ({ text: "", attachments: [] }));
			codexComposer.answer("sent");
			await host.flush();
		};
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: codex.recipient.id });
		// Its composer has not said yet whether it takes a prompt: the Send waits.
		await host.tell({ kind: "send", seq: 2, to: codex.recipient.id, body: "Ship it" });
		expect(codexComposer.submit).not.toHaveBeenCalled();
		await host.tell({ kind: "opened", opening: 2 });
		expect(host.last()).toMatchObject({ opening: { from: "box-1", count: 2 }, draft: { body: "Ship it", sending: true } });
		codexComposer.say();
		await host.flush();
		expect(codexComposer.submit).toHaveBeenCalledOnce();
		await went();
		expect(host.deps.hide).not.toHaveBeenCalled();
		expect(host.last()).toMatchObject({ chosen: codex.recipient.id, draft: { body: "", sending: false } });
		// A Send its composer takes at once, the box hidden and shown meanwhile.
		await host.tell({ kind: "send", seq: 3, to: codex.recipient.id, body: "And tag it" });
		expect(codexComposer.submit).toHaveBeenCalledTimes(2);
		await host.tell({ kind: "opened", opening: 3 });
		await went();
		expect(host.deps.hide).not.toHaveBeenCalled();
		expect(host.last()).toMatchObject({ chosen: codex.recipient.id, draft: { body: "", sending: false } });
		// What the person sends from this showing hides it, as ever.
		await host.tell({ kind: "send", seq: 4, to: codex.recipient.id, body: "Done" });
		expect(codexComposer.submit).toHaveBeenCalledTimes(3);
		await went();
		expect(host.deps.hide).toHaveBeenCalledOnce();
	});

	it("keeps the draft and says why, with no Send, while the agent's composer takes no prompt, until it does", async () => {
		const host = rig();
		host.setTargets([lead, codex]);
		const codexComposer = composer();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: codex.recipient.id });
		codexComposer.say({ held: WORKING });
		await host.tell({ kind: "send", seq: 2, to: codex.recipient.id, body: "Next, the tests" });
		expect(codexComposer.submit).not.toHaveBeenCalled();
		expect(host.last()).toMatchObject({
			chosen: codex.recipient.id,
			draft: { body: "Next, the tests", sending: false, held: WORKING },
			applied: { from: "box-1", seq: 2 },
		});
		// The agent stays the one written to: it is listed as before.
		expect(host.last().recipients.find((each) => each.id === codex.recipient.id)?.kind).toBe("prompt");
		expect(host.deps.hide).not.toHaveBeenCalled();
		// Its turn ended: Send is back by itself, and nothing was sent meanwhile.
		codexComposer.say();
		await host.flush();
		expect(host.last().draft).toEqual({ body: "Next, the tests", files: [], sending: false });
		expect(codexComposer.submit).not.toHaveBeenCalled();
		await host.tell({ kind: "send", seq: 3, to: codex.recipient.id, body: "Next, the tests" });
		expect(codexComposer.submit).toHaveBeenCalledOnce();
	});

	it("keeps the box open, with what the composer says failed, on a send that was not taken", async () => {
		const host = rig();
		host.setTargets([lead, codex]);
		const codexComposer = composer();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: codex.recipient.id });
		codexComposer.say();
		await host.tell({ kind: "send", seq: 2, to: codex.recipient.id, body: "Ship it" });
		// It may have been written: the composer holds Send and says so.
		codexComposer.say({ held: "", failure: { message: "The backend did not answer.", detail: "backend_request_deadline_exceeded" } });
		codexComposer.answer("unconfirmed");
		await host.flush();
		expect(host.deps.hide).not.toHaveBeenCalled();
		expect(host.last().draft).toEqual({
			body: "Ship it",
			files: [],
			sending: false,
			held: "",
			failure: { message: "The backend did not answer.", detail: "backend_request_deadline_exceeded" },
		});
		await host.tell({ kind: "send", seq: 3, to: codex.recipient.id, body: "Ship it" });
		expect(codexComposer.submit).toHaveBeenCalledOnce();
	});

	it("tells the box what only Dure can do for the agent, with Send as its composer says, and opens Dure on that agent", async () => {
		const host = rig();
		// A Chat agent: its composer is its Chat composer, which its session runs.
		const chat: QuickTarget = { ...codex, prompt: { ...(codex.prompt as QuickPromptAgent), read: "", chat: true } };
		host.setTargets([lead, chat]);
		const chatComposer = composer();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: chat.recipient.id });
		expect(useQuickPrompt.getState().wanted).toMatchObject({ row: chat.recipient.id, chat: true });
		// It waits for an approval: Send stays on, beside what it waits for.
		chatComposer.say({ inDure: "Permission required" });
		await host.flush();
		expect(host.last().draft).toEqual({ body: "", files: [], sending: false, inDure: "Permission required" });
		// Its session ended: Send is off, with the composer's words for it.
		chatComposer.say({ held: "", inDure: "This session ended." });
		await host.tell({ kind: "send", seq: 2, to: chat.recipient.id, body: "Ship it" });
		expect(chatComposer.submit).not.toHaveBeenCalled();
		expect(host.last()).toMatchObject({
			chosen: chat.recipient.id,
			draft: { body: "Ship it", files: [], sending: false, held: "", inDure: "This session ended." },
		});
		expect(host.last().recipients.find((each) => each.id === chat.recipient.id)?.kind).toBe("prompt");
		// The button beside the line: Work opens on the agent, then the box hides.
		await host.tell({ kind: "openInDure", id: chat.recipient.id });
		expect(host.deps.openRow).toHaveBeenCalledWith({ key: chat.recipient.id });
		expect(host.deps.hide).toHaveBeenCalledOnce();
		// The words stay where the agent's composer keeps them, and nothing was sent.
		expect(codexDraft().text).toBe("Ship it");
		expect(chatComposer.submit).not.toHaveBeenCalled();
	});

	it("asks the agent's composer for a Send of other words than the ones it held Send for, which it has not drawn yet, and for none of those very words", async () => {
		const host = rig();
		const chat: QuickTarget = { ...codex, prompt: { ...(codex.prompt as QuickPromptAgent), read: "", chat: true } };
		host.setTargets([lead, chat]);
		const chatComposer = composer();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: chat.recipient.id });
		await host.tell({ kind: "write", seq: 2, to: chat.recipient.id, body: "/clear" });
		// One of Dure's own commands: Send is off for those words, and the box
		// is told which they are.
		const held = { held: "", heldForWords: "/clear", inDure: "/clear runs in Dure", inDurePane: true as const };
		chatComposer.say(held);
		await host.flush();
		expect(host.last().draft).toEqual({
			body: "/clear",
			files: [],
			sending: false,
			held: "",
			heldForWords: "/clear",
			inDure: "/clear runs in Dure",
		});
		// Enter on those words: nothing is asked of the composer.
		await host.tell({ kind: "send", seq: 3, to: chat.recipient.id, body: "/clear" });
		expect(chatComposer.submit).not.toHaveBeenCalled();
		// Enter on other words, before the composer has drawn them: it is
		// asked, and answers for them. Here it sends them.
		await host.tell({ kind: "send", seq: 4, to: chat.recipient.id, body: "Ship it" });
		expect(codexDraft().text).toBe("Ship it");
		expect(chatComposer.submit).toHaveBeenCalledOnce();
		expect(host.last().draft).toMatchObject({ body: "Ship it", sending: true });
		chatComposer.answer("sent");
		await host.flush();
		expect(host.deps.hide).toHaveBeenCalledOnce();
	});

	it("asks the agent's composer for no Send while it holds Send whatever the words, though the Send brings other words", async () => {
		const host = rig();
		host.setTargets([lead, codex]);
		const codexComposer = composer();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: codex.recipient.id });
		await host.tell({ kind: "write", seq: 2, to: codex.recipient.id, body: "Next" });
		codexComposer.say({ held: WORKING });
		await host.flush();
		expect(host.last().draft).not.toHaveProperty("heldForWords");
		await host.tell({ kind: "send", seq: 3, to: codex.recipient.id, body: "Next, the tests" });
		expect(codexComposer.submit).not.toHaveBeenCalled();
		expect(host.last().draft).toMatchObject({ body: "Next, the tests", sending: false, held: WORKING });
		// Nor where what it held for is no hold any more: it says nothing of words then.
		codexComposer.say({ heldForWords: "Next" });
		await host.flush();
		expect(host.last().draft).not.toHaveProperty("heldForWords");
	});

	it("asks the agent's composer the same for a Send that waited for it to speak: one it holds for other words than the draft's goes to it, and one it holds for those very words does not", async () => {
		const host = rig();
		const chat: QuickTarget = { ...codex, prompt: { ...(codex.prompt as QuickPromptAgent), read: "", chat: true } };
		host.setTargets([lead, chat]);
		const chatComposer = composer();
		const command = { held: "", heldForWords: "/clear", inDure: "/clear runs in Dure", inDurePane: true as const };
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: chat.recipient.id });
		// Its composer has not said yet whether it takes a prompt.
		await host.tell({ kind: "send", seq: 2, to: chat.recipient.id, body: "Ship it" });
		expect(host.last().draft).toMatchObject({ body: "Ship it", sending: true });
		// Its first word is of words the draft no longer holds.
		chatComposer.say(command);
		await host.flush();
		expect(chatComposer.submit).toHaveBeenCalledOnce();
		chatComposer.answer(undefined);
		await host.flush();
		// Of the words the draft holds, the Send is over.
		await host.tell({ kind: "choose", seq: 3, id: lead.recipient.id });
		await host.tell({ kind: "choose", seq: 4, id: chat.recipient.id });
		await host.tell({ kind: "send", seq: 5, to: chat.recipient.id, body: "/clear" });
		expect(host.last().draft).toMatchObject({ body: "/clear", sending: true });
		chatComposer.say(command);
		await host.flush();
		expect(chatComposer.submit).toHaveBeenCalledOnce();
		expect(host.last().draft).toMatchObject({ body: "/clear", sending: false, held: "" });
	});

	it("hides the box only for a send the agent's composer says it sent, also one made beside what only Dure can do", async () => {
		const host = rig();
		host.setTargets([lead, codex]);
		const chatComposer = composer();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: codex.recipient.id });
		chatComposer.say({ inDure: "Permission required" });
		// A rule refused it, or one of Dure's own commands was named: nothing
		// went. Its files could not be saved. The session keeps it unconfirmed.
		let seq = 1;
		for (const ended of [undefined, "failed", "unconfirmed"] as const) {
			seq += 1;
			await host.tell({ kind: "send", seq, to: codex.recipient.id, body: "Ship it" });
			expect(chatComposer.submit).toHaveBeenCalledTimes(seq - 1);
			chatComposer.answer(ended);
			await host.flush();
			expect(host.deps.hide).not.toHaveBeenCalled();
			expect(host.last()).toMatchObject({ chosen: codex.recipient.id, draft: { body: "Ship it", sending: false } });
		}
		// The session took it, to steer the running turn or to queue: the box
		// hides as after any send.
		await host.tell({ kind: "send", seq: 5, to: codex.recipient.id, body: "Ship it" });
		chatComposer.answer("sent");
		await vi.waitFor(() => expect(host.deps.hide).toHaveBeenCalledOnce());
	});

	it("opens Dure on the agent's pane for what its composer says only the pane does, and on its row in Work for all else, or where it has no pane to show", async () => {
		const host = rig();
		host.setTargets([lead, codex]);
		const chatComposer = composer();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: codex.recipient.id });
		// One of Dure's own commands: Work's column runs none, its pane does.
		chatComposer.say({ held: "", inDure: "/clear runs in Dure", inDurePane: true });
		await host.flush();
		// The box hears of the line alone: where it leads is this window's.
		expect(host.last().draft).toEqual({ body: "", files: [], sending: false, held: "", inDure: "/clear runs in Dure" });
		await host.tell({ kind: "openInDure", id: codex.recipient.id });
		expect(host.deps.openPane).toHaveBeenCalledWith("agent-codex");
		expect(host.deps.openRow).not.toHaveBeenCalled();
		expect(host.deps.hide).toHaveBeenCalledOnce();

		// A request that waits, an exit, a load that failed, a send kept
		// unconfirmed: Work answers and shows those.
		await host.tell({ kind: "opened" });
		chatComposer.say({ inDure: "Permission required" });
		await host.flush();
		await host.tell({ kind: "openInDure", id: codex.recipient.id });
		expect(host.deps.openPane).toHaveBeenCalledOnce();
		expect(host.deps.openRow).toHaveBeenCalledWith({ key: codex.recipient.id });
		expect(host.deps.hide).toHaveBeenCalledTimes(2);

		// Nowhere for a pane: its row in Work, as before, and the box hides.
		host.deps.openPane.mockResolvedValueOnce(false);
		await host.tell({ kind: "opened" });
		chatComposer.say({ held: "", inDure: "/model runs in Dure", inDurePane: true });
		await host.flush();
		await host.tell({ kind: "openInDure", id: codex.recipient.id });
		expect(host.deps.openPane).toHaveBeenCalledTimes(2);
		expect(host.deps.openRow).toHaveBeenCalledTimes(2);
		expect(host.deps.hide).toHaveBeenCalledTimes(3);
	});

	it("writes nothing the box typed before another put words in an agent's draft: those words stay, the edit is answered, and the box takes the draft as it stands", async () => {
		const host = rig();
		host.setTargets([lead, codex]);
		const codexComposer = composer();
		const box = boxOver(host);
		await host.tell(box.shown());
		await host.tell(box.choose(codex.recipient.id));
		codexComposer.say();
		await host.flush();
		expect(box.shows()).toEqual({ to: codex.recipient.id, body: "" });
		// The person types. Before those words reach this window, the agent's
		// composer returns a send to the draft, which keeps them nowhere else
		// by then (useChatComposerSend, the provider's exit).
		const typed = box.write("typed");
		useStore.getState().updateChatDraft(CODEX_DRAFT, (draft) => ({ ...draft, text: `kept\n${draft.text}` }));
		await host.tell(typed);
		expect(codexDraft().text).toBe("kept\n");
		expect(codexComposer.edited).not.toHaveBeenCalled();
		expect(host.last().draft?.body).toBe("kept\n");
		// The answer says so, for the box to take the draft at once.
		expect(host.last().applied).toEqual({ from: "box-1", seq: typed.seq, refused: true });
		expect(box.shows()).toEqual({ to: codex.recipient.id, body: "kept\n" });

		// The same where the box was told of them while its words were on their
		// way: it had typed on, and takes no state until its edit is answered.
		const late = box.write("kept\nand typed on");
		useStore.getState().updateChatDraft(CODEX_DRAFT, (draft) => ({ ...draft, text: `more\n${draft.text}` }));
		await host.flush();
		expect(host.last().draft?.body).toBe("more\nkept\n");
		expect(late.on.rev).toBeLessThan(host.last().rev);
		await host.tell(late);
		expect(codexDraft().text).toBe("more\nkept\n");
		expect(host.last().applied).toEqual({ from: "box-1", seq: late.seq, refused: true });
		expect(box.shows()).toEqual({ to: codex.recipient.id, body: "more\nkept\n" });

		// Typed on the draft as it stands, the box's words are written.
		await host.tell(box.write("more\nkept\ntyped"));
		expect(codexDraft().text).toBe("more\nkept\ntyped");
		expect(codexComposer.edited).toHaveBeenCalledOnce();
		expect(box.shows()).toEqual({ to: codex.recipient.id, body: "more\nkept\ntyped" });
	});

	it("puts words typed for one just chosen after whatever that one's draft holds, though typed on no state of this showing, and into nobody else's draft", async () => {
		const host = rig();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: lead.recipient.id });
		// Written in Work's own box, which the box was never told of.
		useComposerDrafts.getState().change(LEAD_PLACE, () => ({ body: "For the lead" }));
		const unseen = { host: "host-1", rev: 0 };
		await host.tell({ kind: "write", seq: 2, to: lead.recipient.id, body: "typed unseen", after: true, on: unseen });
		expect(draftAt(useComposerDrafts.getState(), LEAD_PLACE).body).toBe("For the lead\ntyped unseen");
		expect(host.last()).toMatchObject({
			draft: { body: "For the lead\ntyped unseen" },
			applied: { from: "box-1", seq: 2 },
		});
		// Words written in the draft's place on that state change nothing.
		await host.tell({ kind: "write", seq: 3, to: lead.recipient.id, body: "typed unseen", on: unseen });
		expect(draftAt(useComposerDrafts.getState(), LEAD_PLACE).body).toBe("For the lead\ntyped unseen");
		// An empty draft takes them as they are.
		await host.tell({ kind: "choose", seq: 4, id: ray.recipient.id });
		await host.tell({ kind: "write", seq: 5, to: ray.recipient.id, body: "for Ray", after: true, on: unseen });
		expect(draftAt(useComposerDrafts.getState(), RAY_PLACE).body).toBe("for Ray");
		// One the box no longer writes to takes none.
		await host.tell({ kind: "write", seq: 6, to: lead.recipient.id, body: "not now", after: true, on: unseen });
		expect(draftAt(useComposerDrafts.getState(), LEAD_PLACE).body).toBe("For the lead\ntyped unseen");
		expect(host.last().applied).toEqual({ from: "box-1", seq: 6, unwritten: true });
	});

	it("keeps what the box typed for an agent just chosen where the person turned from it before the box took this window's answer: after the words another put in the agent's draft meanwhile, where the box shows them next", async () => {
		const host = rig();
		host.setTargets([lead, codex]);
		const codexComposer = composer();
		const box = boxOver(host);
		await host.tell(box.shown());
		await host.tell(box.choose(lead.recipient.id));
		expect(box.shows()).toEqual({ to: lead.recipient.id, body: "" });
		// Codex is chosen and typed for, and the box hides, before it takes
		// any state that tells of Codex's draft.
		const chosen = box.choose(codex.recipient.id);
		box.types("typed unseen");
		const left = box.leaves();
		expect(left).toMatchObject({ kind: "write", to: codex.recipient.id, body: "typed unseen", after: true });
		await host.tell(chosen);
		codexComposer.say();
		// Its composer returns a send to the draft meanwhile.
		useStore.getState().updateChatDraft(CODEX_DRAFT, (draft) => ({ ...draft, text: "kept" }));
		await host.flush();
		await host.tell(left);
		expect(codexDraft().text).toBe("kept\ntyped unseen");
		expect(codexComposer.edited).toHaveBeenCalledOnce();
		expect(host.last()).toMatchObject({
			draft: { body: "kept\ntyped unseen" },
			applied: { from: "box-1", seq: left.seq },
		});
		expect(box.shows()).toEqual({ to: codex.recipient.id, body: "kept\ntyped unseen" });
	});

	it("lets the box take the draft at once where it wrote none of the box's words for another's change, though the person typed on: what is typed next is written, and no more is lost than was typed in that instant", async () => {
		const host = rig();
		host.setTargets([lead, codex]);
		const codexComposer = composer();
		const box = boxOver(host);
		await host.tell(box.shown());
		await host.tell(box.choose(codex.recipient.id));
		codexComposer.say();
		await host.flush();
		await host.tell(box.write("one"));
		// Typed without a pause while another's words land in the draft.
		const told = box.write("one two");
		useStore.getState().updateChatDraft(CODEX_DRAFT, (draft) => ({ ...draft, text: `kept\n${draft.text}` }));
		await host.flush();
		await host.tell(told);
		expect(codexDraft().text).toBe("kept\none");
		box.types("one two three");
		// The box is ahead of that answer, and takes the draft all the same.
		expect(box.shows()).toEqual({ to: codex.recipient.id, body: "kept\none" });
		await host.tell(box.write("kept\none, two"));
		expect(codexDraft().text).toBe("kept\none, two");
		expect(host.last().applied).toEqual({ from: "box-1", seq: 5 });
		expect(box.shows()).toEqual({ to: codex.recipient.id, body: "kept\none, two" });
	});

	it("writes each of the box's own words typed fast on one state, though this window told it newer ones meanwhile", async () => {
		const host = rig();
		host.setTargets([lead, codex]);
		const codexComposer = composer();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: codex.recipient.id });
		codexComposer.say();
		await host.flush();
		// The box types on: each write is done on the state its words were
		// taken from, and this window tells a new state after each of them.
		const on = { host: "host-1", rev: host.last().rev };
		let seq = 1;
		for (const body of ["S", "Sh", "Ship"]) {
			seq += 1;
			await host.tell({ kind: "write", seq, to: codex.recipient.id, body, on });
			expect(codexDraft().text).toBe(body);
			expect(host.last()).toMatchObject({ draft: { body }, applied: { from: "box-1", seq } });
			expect(host.last().rev).toBeGreaterThan(on.rev);
		}
		// So is a Send of them, which its composer is asked for once.
		await host.tell({ kind: "send", seq: 5, to: codex.recipient.id, body: "Ship it", on });
		expect(codexDraft().text).toBe("Ship it");
		expect(codexComposer.submit).toHaveBeenCalledOnce();
	});

	it("sends nothing for a Send of words typed before another put words in the draft, an agent's own or a conversation's", async () => {
		const host = rig();
		host.setTargets([lead, codex]);
		const codexComposer = composer();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: codex.recipient.id });
		codexComposer.say();
		await host.flush();
		const before = { host: "host-1", rev: host.last().rev };
		useStore.getState().updateChatDraft(CODEX_DRAFT, (draft) => ({ ...draft, text: `kept\n${draft.text}` }));
		await host.flush();
		await host.tell({ kind: "send", seq: 2, to: codex.recipient.id, body: "Ship it", on: before });
		expect(codexComposer.submit).not.toHaveBeenCalled();
		expect(codexDraft().text).toBe("kept\n");
		expect(host.last()).toMatchObject({
			draft: { body: "kept\n", sending: false },
			applied: { from: "box-1", seq: 2 },
		});
		// A Send of the draft the box was shown goes.
		await host.tell({ kind: "send", seq: 3, to: codex.recipient.id, body: "kept\nShip it" });
		expect(codexDraft().text).toBe("kept\nShip it");
		expect(codexComposer.submit).toHaveBeenCalledOnce();
		codexComposer.answer(undefined);
		await host.flush();

		// A conversation's draft, which Work's box keeps: typed there meanwhile.
		await host.tell({ kind: "choose", seq: 4, id: lead.recipient.id });
		const shown = { host: "host-1", rev: host.last().rev };
		useComposerDrafts.getState().change(LEAD_PLACE, () => ({ body: "Typed in Work" }));
		await host.tell({ kind: "write", seq: 5, to: lead.recipient.id, body: "Typed in the box", on: shown });
		expect(draftAt(useComposerDrafts.getState(), LEAD_PLACE).body).toBe("Typed in Work");
		expect(host.last()).toMatchObject({ draft: { body: "Typed in Work" }, applied: { from: "box-1", seq: 5 } });
		await host.tell({ kind: "send", seq: 6, to: lead.recipient.id, body: "Typed in the box", on: shown });
		expect(host.post).not.toHaveBeenCalled();
		expect(draftAt(useComposerDrafts.getState(), LEAD_PLACE).body).toBe("Typed in Work");
		expect(host.last().applied).toEqual({ from: "box-1", seq: 6, refused: true });
		await host.tell({ kind: "send", seq: 7, to: lead.recipient.id, body: "Typed in Work, and the box" });
		await vi.waitFor(() => expect(host.post).toHaveBeenCalledOnce());
	});

	it("takes neither another recipient's words nor a new showing for words another put in the draft: what is typed after To changed and back, or once shown again, is written, and a Send typed before a change of it still sends nothing", async () => {
		useComposerDrafts.getState().change(LEAD_PLACE, () => ({ body: "For the lead" }));
		const host = rig();
		host.setTargets([lead, codex]);
		const codexComposer = composer();
		const box = boxOver(host);
		await host.tell(box.shown());
		await host.tell(box.choose(codex.recipient.id));
		codexComposer.say();
		await host.tell(box.write("For Codex"));
		// To changes, and back: the words shown change, and nobody wrote any.
		await host.tell(box.choose(lead.recipient.id));
		expect(box.shows()).toEqual({ to: lead.recipient.id, body: "For the lead" });
		await host.tell(box.write("For the lead, more"));
		expect(draftAt(useComposerDrafts.getState(), LEAD_PLACE).body).toBe("For the lead, more");
		await host.tell(box.choose(codex.recipient.id));
		codexComposer.say();
		await host.flush();
		expect(box.shows()).toEqual({ to: codex.recipient.id, body: "For Codex" });
		await host.tell(box.write("For Codex, more"));
		expect(codexDraft().text).toBe("For Codex, more");
		// Words put there now are another's, as before To changed.
		const enter = box.send();
		useStore.getState().updateChatDraft(CODEX_DRAFT, (draft) => ({ ...draft, text: `kept\n${draft.text}` }));
		await host.tell(enter);
		expect(codexComposer.submit).not.toHaveBeenCalled();
		expect(codexDraft().text).toBe("kept\nFor Codex, more");
		expect(box.shows()).toEqual({ to: codex.recipient.id, body: "kept\nFor Codex, more" });

		// Hidden, the draft changes in Dure. Shown again, the box takes it as
		// it stands, and what the person types on that is written.
		await host.tell({ kind: "closed" });
		useStore.getState().updateChatDraft(CODEX_DRAFT, (draft) => ({ ...draft, text: "Typed in Dure" }));
		await host.tell(box.shown());
		codexComposer.say();
		await host.flush();
		expect(box.shows()).toEqual({ to: codex.recipient.id, body: "Typed in Dure" });
		await host.tell(box.write("Typed in Dure, and the box"));
		expect(codexDraft().text).toBe("Typed in Dure, and the box");
		await host.tell(box.send());
		expect(codexComposer.submit).toHaveBeenCalledOnce();
	});

	it("takes no edit of a draft on its way between windows and says so, the box's late words dropped and no Send of them made", async () => {
		const host = rig();
		host.setTargets([lead, codex]);
		const codexComposer = composer();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: codex.recipient.id });
		codexComposer.say();
		await host.tell({ kind: "write", seq: 2, to: codex.recipient.id, body: "Ship" });
		await host.tell({ kind: "attach", seq: 3, to: codex.recipient.id, files: [file("box-1:3:0", "a.txt")] });
		// The agent's pane is being moved to another window, its draft with it:
		// the composer is read-only meanwhile, and so is the box.
		useStore.setState({ chatDraftMoves: { [CODEX_DRAFT.agentId]: { role: "source", transfer: {} as never } } });
		await host.flush();
		expect(host.last().draft).toMatchObject({
			body: "Ship",
			sending: false,
			readOnly: true,
			held: t("agents.chat.draftMovePending", { name: codex.recipient.name }),
		});
		// Words that left the box before it knew: the draft takes none of them
		// and stands as it was, which is what the box is told, and follows.
		await host.tell({ kind: "write", seq: 4, to: codex.recipient.id, body: "Ship it" });
		expect(codexDraft().text).toBe("Ship");
		expect(host.last()).toMatchObject({ draft: { body: "Ship", readOnly: true } });
		expect(host.last().applied).toEqual({ from: "box-1", seq: 4 });
		// A Send of them sends nothing, and its files stay as they were.
		await host.tell({ kind: "send", seq: 5, to: codex.recipient.id, body: "Ship it" });
		await host.tell({ kind: "detach", to: codex.recipient.id, id: "box-1:3:0" });
		await host.tell({ kind: "attach", seq: 6, to: codex.recipient.id, files: [file("box-1:6:0", "b.txt")] });
		expect(codexComposer.submit).not.toHaveBeenCalled();
		expect(codexDraft()).toMatchObject({ text: "Ship", attachments: [{ fileName: "a.txt" }] });
		expect(host.last().applied).toEqual({ from: "box-1", seq: 6 });
		// The move was called off: the draft takes the box's words again.
		useStore.setState({ chatDraftMoves: {} });
		await host.flush();
		expect(host.last().draft?.readOnly).toBeUndefined();
		expect(host.last().draft?.held).toBeUndefined();
		await host.tell({ kind: "write", seq: 7, to: codex.recipient.id, body: "Ship it" });
		expect(codexDraft().text).toBe("Ship it");
		expect(host.last().applied).toEqual({ from: "box-1", seq: 7 });
		// Only words for one the box does not show are answered as unwritten,
		// and the next it writes for the agent as any other.
		await host.tell({ kind: "write", seq: 8, to: lead.recipient.id, body: "For nobody shown" });
		expect(host.last().applied).toEqual({ from: "box-1", seq: 8, unwritten: true });
		await host.tell({ kind: "write", seq: 9, to: codex.recipient.id, body: "Ship it now" });
		expect(codexDraft().text).toBe("Ship it now");
		expect(host.last().applied).toEqual({ from: "box-1", seq: 9 });
	});

	it("takes no edit of a draft another surface is sending, and the box follows it: its late words are dropped, so what was sent is never the box's to send again", async () => {
		const host = rig();
		host.setTargets([lead, codex]);
		const codexComposer = composer();
		const box = boxOver(host);
		await host.tell({ kind: "opened" });
		await host.tell(box.choose(codex.recipient.id));
		codexComposer.say();
		await host.tell(box.write("Ship it"));
		expect(box.shows()).toEqual({ to: codex.recipient.id, body: "Ship it" });
		// Sent from the pane or from Work: read-only in every composer. Words
		// typed in the box before it knew reach the main window while it goes.
		codexComposer.say({ sending: true, held: "Sending" });
		await host.tell(box.write("Ship it now"));
		expect(codexDraft().text).toBe("Ship it");
		expect(host.last()).toMatchObject({ draft: { body: "Ship it", sending: true } });
		expect(host.last().applied).toEqual({ from: "box-1", seq: 3 });
		expect(box.shows()).toEqual({ to: codex.recipient.id, body: "Ship it" });
		// It went, and its composer cleared the draft: the box shows that, with
		// no words of its own left to send a second time.
		useStore.getState().updateChatDraft(CODEX_DRAFT, (draft) => ({ ...draft, text: "" }));
		codexComposer.say();
		await host.flush();
		expect(host.last().draft).toMatchObject({ body: "", sending: false });
		expect(box.shows()).toEqual({ to: codex.recipient.id, body: "" });
		// What it types next is written over the draft it shows.
		await host.tell(box.write("Next"));
		expect(codexDraft().text).toBe("Next");
		expect(box.shows()).toEqual({ to: codex.recipient.id, body: "Next" });
	});

	it("keeps the agent it writes to, with its draft, while the list keeps it for the one that writes to it", async () => {
		const host = rig();
		// Its Host says nothing of it for a moment: the list offers it to
		// nobody but the one that writes to it (`readQuickTargets`).
		let away = false;
		const { prompt: _own, ...row } = codex;
		const unoffered: QuickTarget = { ...row, recipient: { ...codex.recipient, kind: "opensInDure", files: false } };
		host.setTargets((chosen) => [lead, !away || chosen === codex.recipient.id ? codex : unoffered]);
		const codexComposer = composer();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: codex.recipient.id });
		codexComposer.say();
		await host.tell({ kind: "write", seq: 2, to: codex.recipient.id, body: "Ship" });
		away = true;
		codexComposer.say({ held: UNAVAILABLE });
		host.changed();
		await host.flush();
		expect(host.last()).toMatchObject({ chosen: codex.recipient.id, draft: { body: "Ship", held: UNAVAILABLE } });
		expect(host.last().recipients.find((each) => each.id === codex.recipient.id)?.kind).toBe("prompt");
		expect(useQuickPrompt.getState().wanted?.row).toBe(codex.recipient.id);
		// Send is off; the draft stays to be written.
		await host.tell({ kind: "send", seq: 3, to: codex.recipient.id, body: "Ship it" });
		expect(codexComposer.submit).not.toHaveBeenCalled();
		expect(codexDraft().text).toBe("Ship it");
		expect(host.last().applied).toEqual({ from: "box-1", seq: 3 });
		// Back, Send opens by itself.
		away = false;
		codexComposer.say();
		host.changed();
		await host.flush();
		expect(host.last().draft).toEqual({ body: "Ship it", files: [], sending: false });
	});

	it("takes nothing from a composer that is another agent's, or that went with the choice", async () => {
		const host = rig();
		host.setTargets([lead, codex]);
		const codexComposer = composer();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: codex.recipient.id });
		codexComposer.say();
		await host.tell({ kind: "choose", seq: 2, id: lead.recipient.id });
		expect(useQuickPrompt.getState().port).toBeUndefined();
		// One still standing for the agent chosen before says nothing here.
		codexComposer.say();
		expect(useQuickPrompt.getState().port).toBeUndefined();
		await host.tell({ kind: "send", seq: 3, to: lead.recipient.id, body: "Ship it" });
		expect(codexComposer.submit).not.toHaveBeenCalled();
		expect(codexDraft().text).toBe("");
	});

	it("chooses nobody once Work shows the chosen agent no composer, and lists it as opening in Dure", async () => {
		const host = rig();
		host.setTargets([lead, codex]);
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: codex.recipient.id });
		await host.tell({ kind: "write", seq: 2, to: codex.recipient.id, body: "Kept" });
		host.setTargets([
			lead,
			{ recipient: { ...codex.recipient, kind: "opensInDure", files: false }, profile: "local", agentId: "agent-codex" },
		]);
		await host.flush();
		expect(host.last()).toMatchObject({ chosen: null, draft: null });
		expect(useQuickPrompt.getState().wanted).toBeUndefined();
		// The words stay where its composer keeps them.
		expect(codexDraft().text).toBe("Kept");
	});

	it("leaves with the box alone words whose agent is no longer chosen, and moves none of them to the one picked next", async () => {
		const host = rig();
		host.setTargets([lead, codex]);
		const box = boxOver(host);
		await host.tell({ kind: "opened" });
		await host.tell(box.choose(codex.recipient.id));
		await host.tell(box.write("Kept"));
		host.setTargets([
			lead,
			{ recipient: { ...codex.recipient, kind: "opensInDure", files: false }, profile: "local", agentId: "agent-codex" },
		]);
		// Words typed before the box knew, and a file added after them: nobody
		// to keep them for, and the answer for the file says so still.
		await host.tell(box.write("Kept in the box"));
		expect(host.last()).toMatchObject({ chosen: null, applied: { from: "box-1", seq: 3, unwritten: true } });
		await host.tell(box.attach("a.txt"));
		expect(codexDraft()).toMatchObject({ text: "Kept", attachments: [] });
		expect(host.last().applied).toEqual({ from: "box-1", seq: 4, unwritten: true });
		expect(box.shows()).toEqual({ to: null, body: "Kept in the box" });
		// Still so at a later state, as long as nobody is chosen.
		host.setTargets([lead]);
		await host.flush();
		expect(box.shows()).toEqual({ to: null, body: "Kept in the box" });
		// Another is picked: the box shows that one's own draft.
		useComposerDrafts.getState().change(LEAD_PLACE, () => ({ body: "Lead's own" }));
		await host.tell(box.choose(lead.recipient.id));
		expect(host.last().applied).toEqual({ from: "box-1", seq: 5 });
		expect(box.shows()).toEqual({ to: lead.recipient.id, body: "Lead's own" });
		expect(draftAt(useComposerDrafts.getState(), LEAD_PLACE).body).toBe("Lead's own");
		expect(codexDraft().text).toBe("Kept");
	});

	it("writes and sends nothing of what the box did on what its last showing left: a draft changed in the main window since stays, and the box takes it", async () => {
		const host = rig();
		const box = boxOver(host);
		await host.tell(box.shown());
		await host.tell(box.choose(lead.recipient.id));
		await host.tell(box.write("old box words"));
		expect(box.shows()).toEqual({ to: lead.recipient.id, body: "old box words" });
		const left = { host: "host-1", rev: host.last().rev };
		await host.tell({ kind: "closed" });
		// Written in Work's own box while the quick box is hidden.
		useComposerDrafts.getState().change(LEAD_PLACE, () => ({ body: "new words" }));
		// Shown again, the box still shows the old words until it is answered.
		// It tells nothing of them by itself; an Enter that reached the main
		// window all the same is a Send of them, and sends nothing.
		await host.tell(box.shown());
		await host.tell({ kind: "send", seq: 3, to: lead.recipient.id, body: "old box words", on: left });
		expect(draftAt(useComposerDrafts.getState(), LEAD_PLACE).body).toBe("new words");
		expect(host.post).not.toHaveBeenCalled();
		// Answered, not as words only the box has: it shows the draft.
		expect(host.last().draft).toMatchObject({ body: "new words", sending: false });
		expect(host.last().applied).toEqual({ from: "box-1", seq: 3 });
		expect(box.shows()).toEqual({ to: lead.recipient.id, body: "new words" });
		// What the person does on that is theirs again.
		await host.tell(box.write("new words, sent"));
		expect(draftAt(useComposerDrafts.getState(), LEAD_PLACE).body).toBe("new words, sent");
		await host.tell(box.send());
		await vi.waitFor(() => expect(host.post).toHaveBeenCalledOnce());
	});

	it("takes what was typed as the box came up, once, when its answer to that showing shows what the box showed; and sends once an Enter pressed then", async () => {
		const host = rig();
		const box = boxOver(host);
		await host.tell(box.shown());
		await host.tell(box.choose(lead.recipient.id));
		await host.tell(box.write("old words"));
		await host.tell({ kind: "closed" });
		// Shown again: the person types at once, on the words the box shows.
		const opened = box.shown();
		box.types("old words, and more");
		expect(box.hears()).toEqual([]);
		await host.tell(opened);
		// Nothing reached the draft before the answer; its answer to this
		// showing names it.
		expect(draftAt(useComposerDrafts.getState(), LEAD_PLACE).body).toBe("old words");
		expect(host.last()).toMatchObject({ opening: { from: "box-1", count: 2 }, draft: { body: "old words" } });
		const told = box.hears();
		expect(told).toMatchObject([{ kind: "write", to: lead.recipient.id, body: "old words, and more" }]);
		expect(told[0]?.on).toEqual({ host: "host-1", rev: host.last().rev });
		for (const each of told) await host.tell(each);
		expect(draftAt(useComposerDrafts.getState(), LEAD_PLACE).body).toBe("old words, and more");
		expect(box.hears()).toEqual([]);
		expect(box.shows()).toEqual({ to: lead.recipient.id, body: "old words, and more" });
		await host.tell({ kind: "closed" });
		// Typed, a file added and Enter, all before the answer: the file goes
		// first, then one Send with the words.
		const again = box.shown();
		box.types("old words, and more. Ship it");
		box.adds("a.txt");
		box.enters();
		await host.tell(again);
		expect(host.post).not.toHaveBeenCalled();
		const sent = box.hears();
		expect(sent.map((each) => each.kind)).toEqual(["attach", "send"]);
		for (const each of sent) await host.tell(each);
		await vi.waitFor(() => expect(host.post).toHaveBeenCalledOnce());
		const going = draftAt(useComposerDrafts.getState(), LEAD_PLACE);
		expect([going.body, going.files.map((each) => each.fileName)]).toEqual(["old words, and more. Ship it", ["a.txt"]]);
		expect(box.hears()).toEqual([]);
		await host.flush();
		expect(host.post).toHaveBeenCalledOnce();
	});

	it("takes nothing typed as the box came up, and no Enter or file of then, when the draft changed in the main window while the box was hidden: the box shows the draft", async () => {
		const host = rig();
		const box = boxOver(host);
		await host.tell(box.shown());
		await host.tell(box.choose(lead.recipient.id));
		await host.tell(box.write("old words"));
		await host.tell({ kind: "closed" });
		useComposerDrafts.getState().change(LEAD_PLACE, () => ({ body: "new words" }));
		const opened = box.shown();
		box.types("old words, and more");
		box.adds("a.txt");
		box.enters();
		await host.tell(opened);
		expect(box.hears()).toEqual([]);
		await host.flush();
		const draft = draftAt(useComposerDrafts.getState(), LEAD_PLACE);
		expect([draft.body, draft.files]).toEqual(["new words", []]);
		expect(host.post).not.toHaveBeenCalled();
		expect(box.shows()).toEqual({ to: lead.recipient.id, body: "new words" });
		// What is typed on that is written.
		await host.tell(box.write("new words!"));
		expect(draftAt(useComposerDrafts.getState(), LEAD_PLACE).body).toBe("new words!");
	});

	it("takes into an agent's own draft, once, what was typed as the box came up, and its composer sends once an Enter pressed then, when it has said it takes a prompt", async () => {
		const host = rig();
		host.setTargets([lead, codex]);
		const codexComposer = composer();
		const box = boxOver(host);
		await host.tell(box.shown());
		await host.tell(box.choose(codex.recipient.id));
		codexComposer.say();
		await host.tell(box.write("old words"));
		await host.tell({ kind: "closed" });
		const opened = box.shown();
		box.types("old words, and more");
		await host.tell(opened);
		expect(codexDraft().text).toBe("old words");
		const told = box.hears();
		expect(told).toMatchObject([{ kind: "write", to: codex.recipient.id, body: "old words, and more" }]);
		for (const each of told) await host.tell(each);
		expect(codexDraft().text).toBe("old words, and more");
		expect(box.hears()).toEqual([]);
		await host.tell({ kind: "closed" });
		// Enter before the answer, which comes before the agent's composer runs
		// again for this showing: the Send waits for it, the draft on its way.
		const again = box.shown();
		box.types("old words, and more. Ship it");
		box.enters();
		await host.tell(again);
		expect(host.last().draft).toMatchObject({ body: "old words, and more", sending: false });
		expect(host.last().draft).not.toHaveProperty("held");
		for (const each of box.hears()) await host.tell(each);
		expect(codexDraft().text).toBe("old words, and more. Ship it");
		expect(codexComposer.submit).not.toHaveBeenCalled();
		expect(host.last().draft).toMatchObject({ body: "old words, and more. Ship it", sending: true });
		// It read the conversation, and takes a prompt.
		codexComposer.say({ held: "", unread: true });
		await host.flush();
		expect(codexComposer.submit).not.toHaveBeenCalled();
		codexComposer.say();
		await host.flush();
		expect(codexComposer.submit).toHaveBeenCalledOnce();
		// What it says next asks for no second Send.
		codexComposer.say({ sending: true, held: "Sending" });
		await host.flush();
		codexComposer.answer("sent");
		await host.flush();
		expect(codexComposer.submit).toHaveBeenCalledOnce();
		expect(host.deps.hide).toHaveBeenCalledOnce();
	});

	it("sends nothing for an Enter that waited for an agent's composer which then says it takes no prompt, or once another is written to: the words stay in the draft", async () => {
		const host = rig();
		host.setTargets([lead, codex]);
		const codexComposer = composer();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: codex.recipient.id });
		// Its composer has not said yet whether it takes a prompt.
		await host.tell({ kind: "send", seq: 2, to: codex.recipient.id, body: "Ship it" });
		expect(host.last().draft).toMatchObject({ body: "Ship it", sending: true });
		codexComposer.say({ held: WORKING });
		await host.flush();
		expect(codexComposer.submit).not.toHaveBeenCalled();
		expect(host.last().draft).toMatchObject({ body: "Ship it", sending: false, held: WORKING });
		// It takes one later: that Enter is over, and nothing goes by itself.
		codexComposer.say();
		await host.flush();
		expect(codexComposer.submit).not.toHaveBeenCalled();
		// Another chosen while a Send waits: it does not go behind their back.
		await host.tell({ kind: "choose", seq: 3, id: lead.recipient.id });
		await host.tell({ kind: "choose", seq: 4, id: codex.recipient.id });
		await host.tell({ kind: "send", seq: 5, to: codex.recipient.id, body: "Ship it" });
		expect(host.last().draft).toMatchObject({ sending: true });
		await host.tell({ kind: "choose", seq: 6, id: lead.recipient.id });
		await host.tell({ kind: "choose", seq: 7, id: codex.recipient.id });
		codexComposer.say();
		await host.flush();
		expect(codexComposer.submit).not.toHaveBeenCalled();
		expect(codexDraft().text).toBe("Ship it");
		// Nor in a box that closed while it waited, and is shown again.
		await host.tell({ kind: "choose", seq: 8, id: lead.recipient.id });
		await host.tell({ kind: "choose", seq: 9, id: codex.recipient.id });
		await host.tell({ kind: "send", seq: 10, to: codex.recipient.id, body: "Ship it" });
		expect(host.last().draft).toMatchObject({ sending: true });
		await host.tell({ kind: "closed" });
		await host.tell({ kind: "opened" });
		expect(host.last().draft).toMatchObject({ body: "Ship it", sending: false });
		codexComposer.say();
		await host.flush();
		expect(codexComposer.submit).not.toHaveBeenCalled();
		// A composer that said and then went is one the box lost: Send was off
		// in its words, and an Enter all the same waits for nothing.
		useQuickPrompt.getState().hand(undefined);
		await host.flush();
		await host.tell({ kind: "send", seq: 11, to: codex.recipient.id, body: "Ship it" });
		expect(host.last().draft).toMatchObject({ sending: false, held: t("agents.nativeChat.reason.unavailable") });
		codexComposer.say();
		await host.flush();
		expect(codexComposer.submit).not.toHaveBeenCalled();
		// With its composer saying it takes one, an Enter goes at once.
		await host.tell({ kind: "send", seq: 12, to: codex.recipient.id, body: "Ship it" });
		expect(codexComposer.submit).toHaveBeenCalledOnce();
	});

	it("forgets a Send that waits for an agent's composer once another is chosen, also where the agent is chosen again before anything was told to the box", async () => {
		const later: (() => void)[] = [];
		const host = rig({ defer: (run) => void later.push(run) });
		host.setTargets([lead, codex]);
		const codexComposer = composer();
		const turn = async () => {
			for (const run of later.splice(0)) run();
			await host.flush();
		};
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: codex.recipient.id });
		await turn();
		await host.tell({ kind: "send", seq: 2, to: codex.recipient.id, body: "Ship it" });
		// Both choices in one turn of the main window: no state between them.
		await host.tell({ kind: "choose", seq: 3, id: lead.recipient.id });
		await host.tell({ kind: "choose", seq: 4, id: codex.recipient.id });
		await turn();
		expect(host.last()).toMatchObject({ chosen: codex.recipient.id, draft: { body: "Ship it", sending: false } });
		codexComposer.say();
		await turn();
		expect(codexComposer.submit).not.toHaveBeenCalled();
	});

	it("forgets a Send that waits for an agent's composer once the agent is written to another way: a composer it gets later is asked for nothing", async () => {
		const host = rig();
		let own = true;
		const { prompt: _own, ...row } = codex;
		const first: QuickTarget = {
			...row,
			recipient: { ...codex.recipient, kind: "first", files: false },
			place: writeFirstPlace("local", "agent-codex"),
		};
		host.setTargets(() => [lead, own ? codex : first]);
		const codexComposer = composer();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: codex.recipient.id });
		await host.tell({ kind: "send", seq: 2, to: codex.recipient.id, body: "Ship it" });
		expect(host.last().draft).toMatchObject({ sending: true });
		// Still chosen, with another box than its own composer for a while.
		own = false;
		host.changed();
		await host.flush();
		expect(host.last()).toMatchObject({ chosen: codex.recipient.id, draft: { sending: false } });
		own = true;
		host.changed();
		await host.flush();
		codexComposer.say();
		await host.flush();
		expect(codexComposer.submit).not.toHaveBeenCalled();
		expect(codexDraft().text).toBe("Ship it");
	});

	it("tells the box at once, by no timer, what an agent's composer says, and sends then what waited for it: a window in the background runs its timers late", async () => {
		const later: (() => void)[] = [];
		const host = rig({ defer: (run) => void later.push(run) });
		host.setTargets([lead, codex]);
		const codexComposer = composer();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: codex.recipient.id });
		for (const run of later.splice(0)) run();
		await host.flush();
		await host.tell({ kind: "send", seq: 2, to: codex.recipient.id, body: "Ship it" });
		// Nothing the main window put off runs from here on.
		const before = host.states.length;
		codexComposer.say({ held: WORKING });
		await host.flush();
		expect(host.states.length).toBeGreaterThan(before);
		expect(host.last().draft).toMatchObject({ body: "Ship it", sending: false, held: WORKING });
		expect(codexComposer.submit).not.toHaveBeenCalled();
		// Chosen anew, the next Send waits again, and goes as it says so.
		await host.tell({ kind: "choose", seq: 3, id: lead.recipient.id });
		for (const run of later.splice(0)) run();
		await host.tell({ kind: "choose", seq: 4, id: codex.recipient.id });
		for (const run of later.splice(0)) run();
		await host.flush();
		await host.tell({ kind: "send", seq: 5, to: codex.recipient.id, body: "Ship it" });
		later.length = 0;
		codexComposer.say();
		await host.flush();
		expect(codexComposer.submit).toHaveBeenCalledOnce();
	});

	it("takes nothing typed as the box came up into an agent's own draft, and asks its composer for no Send, when that draft changed while the box was hidden", async () => {
		const host = rig();
		host.setTargets([lead, codex]);
		const codexComposer = composer();
		const box = boxOver(host);
		await host.tell(box.shown());
		await host.tell(box.choose(codex.recipient.id));
		codexComposer.say();
		await host.tell(box.write("old words"));
		await host.tell({ kind: "closed" });
		// Written in the agent's composer, in Work or its pane, meanwhile.
		useStore.getState().updateChatDraft(CODEX_DRAFT, (draft) => ({ ...draft, text: "new words" }));
		const opened = box.shown();
		box.types("old words, and more");
		box.enters();
		await host.tell(opened);
		codexComposer.say();
		await host.flush();
		expect(box.hears()).toEqual([]);
		expect(codexDraft().text).toBe("new words");
		expect(codexComposer.submit).not.toHaveBeenCalled();
		expect(codexComposer.edited).toHaveBeenCalledOnce();
		expect(box.shows()).toEqual({ to: codex.recipient.id, body: "new words" });
	});

	it("names in each state the showing the box last said it opened for, and none where it never heard the box open", async () => {
		const host = rig();
		await host.tell({ kind: "opened" });
		expect(host.last().opening).toEqual({ from: "box-1", count: 1 });
		await host.tell({ kind: "choose", seq: 1, id: lead.recipient.id });
		expect(host.last().opening).toEqual({ from: "box-1", count: 1 });
		await host.tell({ kind: "closed" });
		await host.tell({ kind: "opened" });
		expect(host.last().opening).toEqual({ from: "box-1", count: 2 });
		// This window started after the box opened, or took it over.
		const other = rig();
		await other.tell({ kind: "choose", seq: 1, id: lead.recipient.id });
		expect(other.last()).toMatchObject({ chosen: lead.recipient.id });
		expect(other.last().opening).toBeUndefined();
	});

	it("answers the box's opening at once, by no timer: a window in the background runs its timers late, and the person may be typing", async () => {
		const later: (() => void)[] = [];
		const host = rig({ defer: (run) => void later.push(run) });
		await host.tell({ kind: "opened" });
		expect(host.states).toHaveLength(1);
		// And when it asks again. What it does in the box waits for the turn.
		await host.tell({ kind: "opened" });
		expect(host.states).toHaveLength(2);
		await host.tell({ kind: "choose", seq: 1, id: lead.recipient.id });
		expect(host.states).toHaveLength(2);
		for (const run of later.splice(0)) run();
		await host.flush();
		expect(host.last()).toMatchObject({ chosen: lead.recipient.id });
	});

	it("takes a showing the box numbers anew for a new one, though it never heard the box close: what was done before it changes no draft", async () => {
		const host = rig();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: lead.recipient.id });
		await host.tell({ kind: "write", seq: 2, to: lead.recipient.id, body: "old box words" });
		const left = { host: "host-1", rev: host.last().rev };
		useComposerDrafts.getState().change(LEAD_PLACE, () => ({ body: "new words" }));
		await host.tell({ kind: "opened", opening: 2, on: left });
		await host.tell({ kind: "write", seq: 3, to: lead.recipient.id, body: "old box words!", on: left });
		expect(draftAt(useComposerDrafts.getState(), LEAD_PLACE).body).toBe("new words");
		await host.tell({ kind: "write", seq: 4, to: lead.recipient.id, body: "new words!" });
		expect(draftAt(useComposerDrafts.getState(), LEAD_PLACE).body).toBe("new words!");
	});

	it("takes no typing, file, reply or notice of the box done on what its last showing left, whether or not it said it opened", async () => {
		useComposerDrafts.getState().change(LEAD_PLACE, () => ({ answers: { seq: 4 } }));
		const host = rig();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: lead.recipient.id });
		await host.tell({ kind: "attach", seq: 2, to: lead.recipient.id, files: [file("box-1:2:0", "a.txt")] });
		await host.tell({ kind: "write", seq: 3, to: lead.recipient.id, body: "old box words" });
		const left = { host: "host-1", rev: host.last().rev };
		await host.tell({ kind: "closed" });
		useComposerDrafts.getState().change(LEAD_PLACE, () => ({ body: "new words", notice: { reason: "denied" } }));
		const unchanged = () => {
			const draft = draftAt(useComposerDrafts.getState(), LEAD_PLACE);
			return [draft.body, draft.files.map((each) => each.fileName), draft.answers, draft.notice];
		};
		const asLeft = ["new words", ["a.txt"], { seq: 4 }, { reason: "denied" }];
		// Typing that reached the main window with no word that the box opened,
		// done on the last state sent before it closed: one still on its way
		// then is one the box may take for this showing's.
		await host.tell({ kind: "write", seq: 4, to: lead.recipient.id, body: "old box words!", on: left });
		expect(unchanged()).toEqual(asLeft);
		expect(host.last()).toMatchObject({ draft: { body: "new words" }, applied: { from: "box-1", seq: 4 } });
		await host.tell({ kind: "closed" });
		await host.tell({ kind: "opened", on: left });
		await host.tell({ kind: "write", seq: 5, to: lead.recipient.id, body: "old box words!", on: left });
		await host.tell({ kind: "attach", seq: 6, to: lead.recipient.id, files: [file("box-1:6:0", "b.txt")], on: left });
		await host.tell({ kind: "detach", to: lead.recipient.id, id: "box-1:2:0", on: left });
		await host.tell({ kind: "unquote", to: lead.recipient.id, on: left });
		await host.tell({ kind: "dismiss", to: lead.recipient.id, on: left });
		expect(unchanged()).toEqual(asLeft);
		// The attach is answered: the box stops showing the file it added.
		expect(host.last().applied).toEqual({ from: "box-1", seq: 6 });
		// Nor on a state of another main window, whatever its number.
		const others = { host: "host-0", rev: host.last().rev + 5 };
		await host.tell({ kind: "send", seq: 7, to: lead.recipient.id, body: "old box words!", on: others });
		expect(unchanged()).toEqual(asLeft);
		expect(host.post).not.toHaveBeenCalled();
		// On what this showing was told, each is done.
		await host.tell({ kind: "detach", to: lead.recipient.id, id: "box-1:2:0" });
		await host.tell({ kind: "unquote", to: lead.recipient.id });
		await host.tell({ kind: "dismiss", to: lead.recipient.id });
		await host.tell({ kind: "write", seq: 8, to: lead.recipient.id, body: "new words!" });
		expect(unchanged()).toEqual(["new words!", [], undefined, undefined]);
	});

	it("keeps taking what was typed on this showing's state when the box asks again what to show", async () => {
		const host = rig();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: lead.recipient.id });
		const told = { host: "host-1", rev: host.last().rev };
		// A Send or a choice went unanswered for a while: the box asks again,
		// and the main window tells it again. That is no new showing.
		await host.tell({ kind: "opened" });
		expect(host.last().rev).toBeGreaterThan(told.rev);
		await host.tell({ kind: "write", seq: 2, to: lead.recipient.id, body: "Typed before the answer", on: told });
		expect(draftAt(useComposerDrafts.getState(), LEAD_PLACE).body).toBe("Typed before the answer");
	});

	it("writes nothing into an agent's own draft, and asks its composer for no Send, for what the box did on what its last showing left", async () => {
		const host = rig();
		host.setTargets([lead, codex]);
		const codexComposer = composer();
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: codex.recipient.id });
		codexComposer.say();
		await host.tell({ kind: "write", seq: 2, to: codex.recipient.id, body: "old box words" });
		const left = { host: "host-1", rev: host.last().rev };
		await host.tell({ kind: "closed" });
		// Written in the agent's composer, in Work or its pane, meanwhile.
		useStore.getState().updateChatDraft(CODEX_DRAFT, (draft) => ({ ...draft, text: "new words" }));
		await host.tell({ kind: "opened", on: left });
		codexComposer.say();
		await host.flush();
		// Typing on the old words, then Enter, before the box was answered.
		await host.tell({ kind: "write", seq: 3, to: codex.recipient.id, body: "old box words!", on: left });
		expect(codexDraft().text).toBe("new words");
		await host.tell({ kind: "send", seq: 4, to: codex.recipient.id, body: "old box words!", on: left });
		expect(codexDraft().text).toBe("new words");
		expect(codexComposer.submit).not.toHaveBeenCalled();
		expect(codexComposer.edited).toHaveBeenCalledOnce();
		expect(host.last()).toMatchObject({ chosen: codex.recipient.id, draft: { body: "new words", sending: false } });
		expect(host.last().applied).toEqual({ from: "box-1", seq: 4 });
		// The same Enter on the draft this showing was told goes.
		await host.tell({ kind: "send", seq: 5, to: codex.recipient.id, body: "new words" });
		expect(codexComposer.submit).toHaveBeenCalledOnce();
	});

	it("says the composer's words for an agent it can't send to, never nothing, once a composer the box had says nothing", async () => {
		const host = rig();
		host.setTargets([lead, codex]);
		const codexComposer = composer();
		const unavailable = t("agents.nativeChat.reason.unavailable");
		const held = () => host.last().draft?.held;
		await host.tell({ kind: "opened" });
		await host.tell({ kind: "choose", seq: 1, id: codex.recipient.id });
		// Until its composer first says, the box is told nothing of Send: the
		// moment it takes to run and to read the conversation, in which a
		// Send waits for it.
		expect(host.last().draft).not.toHaveProperty("held");
		codexComposer.say({ held: "", unread: true });
		await host.flush();
		expect(host.last().draft).not.toHaveProperty("held");
		codexComposer.say();
		await host.flush();
		expect(held()).toBeUndefined();
		// The agent's terminal started again: its composer reads anew.
		codexComposer.say({ held: "", unread: true });
		await host.flush();
		expect(held()).toBe(unavailable);
		// Or the composer went altogether.
		useQuickPrompt.getState().hand(undefined);
		await host.flush();
		expect(held()).toBe(unavailable);
		// What a composer that runs says elsewhere stays without words here.
		codexComposer.say({ held: "", failure: { message: "The backend did not answer." } });
		await host.flush();
		expect(held()).toBe("");
		codexComposer.say();
		await host.flush();
		expect(held()).toBeUndefined();
		// Chosen anew, or in a box shown again, its composer starts over.
		await host.tell({ kind: "choose", seq: 2, id: lead.recipient.id });
		await host.tell({ kind: "choose", seq: 3, id: codex.recipient.id });
		expect(host.last().draft).not.toHaveProperty("held");
		codexComposer.say({ held: WORKING });
		await host.flush();
		expect(held()).toBe(WORKING);
		await host.tell({ kind: "closed" });
		await host.tell({ kind: "opened" });
		expect(host.last()).toMatchObject({ chosen: codex.recipient.id });
		expect(host.last().draft).not.toHaveProperty("held");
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
