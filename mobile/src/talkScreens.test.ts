import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const native = vi.hoisted(() => ({
	invoke: vi.fn(async (_command: string, _args?: unknown): Promise<unknown> => undefined),
	/** Android's Back, once the app listens for it. */
	back: undefined as (() => void) | undefined,
}));
vi.mock("@tauri-apps/api/core", () => ({
	Channel: class {
		onmessage?: (notice: string) => void;
	},
	invoke: (command: string, args?: unknown) => native.invoke(command, args),
}));
vi.mock("@tauri-apps/api/app", () => ({
	onBackButtonPress: async (handler: () => void) => {
		native.back = handler;
		return {
			unregister: async () => {
				native.back = undefined;
			},
		};
	},
}));

/** The owner's sheet, on by default (#3572). */
const biometric = vi.hoisted(() => ({ authenticate: vi.fn(async () => undefined) }));
vi.mock("@tauri-apps/plugin-biometric", () => ({
	checkStatus: async () => ({ isAvailable: true, biometryType: 2 }),
	authenticate: biometric.authenticate,
}));

import { recentKey } from "@/lib/team/recentConversations";
import replyTaps from "../testdata/alert-reply-taps.json";
import { startApp } from "./app";
import { t } from "./i18n";
import { keptDraft } from "./personalKept";
import type { PushActivation } from "./pushActivation";
import { NEW_CARD_HOLD_MS } from "./requestPress";

const HUB = { id: "hub-1", box_label: "Laptop", endpoint: "a:0", relay_offered: true };
const AGENT = "prn-agent";

const session = {
	session_id: "terminal-1",
	session_name: "login-fix",
	workspace_id: "qa",
	provider_id: "claude",
	lifecycle: "running",
	ready: true,
	box_id: "this-laptop",
	box_label: "Laptop",
	presentation: { agentId: "agent-login", displayState: "waiting" },
};
const probe = (personal: boolean) => ({
	id: HUB.id,
	box_label: HUB.box_label,
	device_label: "Phone",
	relay_offered: true,
	sessions: [session],
	layout: null,
	layout_note: null,
	direct_pairing: null,
	direct_pairing_error: null,
	unreachable: [],
	...(personal ? { personal: true } : {}),
});

/** A computer that keeps one conversation, as a phone asks it. */
function computer(personal = true) {
	const at = Date.now();
	const messages = [
		{ id: "m-1", conversation: "cnv-1", seq: 1, author: AGENT, body: "A or B?", createdAtMs: at - 1_000 },
	];
	const state = {
		read: 0,
		notify: undefined as ((notice: string) => void) | undefined,
		messages,
		tap: undefined as ((activation: PushActivation) => void) | undefined,
		/** Whether the list has the conversation yet. */
		listed: true,
		/** Whether it answers what is asked of its messages. */
		answers: true,
		/** The agent as the computer lists it now. */
		session: session as Record<string, unknown>,
		failAttach: false,
		failure: undefined as "hub_refused" | "hub_unreachable" | undefined,
		/** The approvals answered on the phone, as the computer was told them. */
		approved: [] as unknown[],
	};
	native.invoke.mockImplementation(async (command, args) => {
		const { channel, input } = (args ?? {}) as {
			channel?: { onmessage?: (notice: unknown) => void };
			input?: { query?: { read: string }; command?: { do: string; seq: number; body: string; clientId: string } };
		};
		switch (command) {
			case "hub_list":
				return state.failure === "hub_refused" ? [] : [HUB];
			case "hub_layouts":
				return {};
			case "list_servers":
			case "take_session_census":
				return [];
			case "hub_open":
				if (state.failure) throw { code: state.failure, message: state.failure };
				return { ...probe(personal), personal_answers: true, sessions: [state.session] };
			case "hub_agent_approval_answer":
				state.approved.push(input);
				return { state: "written_to_pty", record_id: "record-1" };
			case "attach_hub_session":
				if (state.failAttach) throw { code: "hub_unreachable", message: "Session ended" };
				// The agent is being opened; how that ends is not this test's.
				return new Promise(() => {});
			case "push_activations":
				state.tap = (activation) => channel?.onmessage?.(activation);
				return undefined;
			case "hub_personal_watch":
				state.notify = (notice) => channel?.onmessage?.(notice);
				return 1;
			case "hub_personal_query": {
				if (!state.answers) throw new Error("unreachable");
				const newest = messages[messages.length - 1];
				if (input?.query?.read === "timeline")
					return { result: { answer: { answer: "messages", with: { messages, more: false } } } };
				return {
					result: {
						answer: {
							answer: "recent",
							with: {
								organizationId: "org-1",
								items: !state.listed ? [] : [
									{
										conversation: "cnv-1",
										kind: "dm",
										with: [{ principal: AGENT, kind: "agent", agentId: "agent-login", name: "login-fix" }],
										newest: { seq: newest.seq, atMs: newest.createdAtMs, author: newest.author, text: newest.body, files: 0 },
										unread: messages.filter((each) => each.author === AGENT && each.seq > state.read).length,
										lastReadSeq: state.read,
									},
								],
							},
						},
					},
				};
			}
			case "hub_personal_command": {
				const done = input?.command;
				if (done?.do === "mark_read") state.read = done.seq;
				if (done?.do === "post")
					messages.push({
						id: "m-2",
						conversation: "cnv-1",
						seq: 2,
						author: "prn-me",
						body: done.body,
						createdAtMs: at,
						...{ clientId: done.clientId },
					});
				state.notify?.("changed");
				return { result: { reply: { reply: "done" } } };
			}
			default:
				return undefined;
		}
	});
	return state;
}

describe("a conversation with an agent, from home to the answer", () => {
	let root: HTMLElement;
	let dispose: (() => void) | undefined;

	beforeEach(() => {
		localStorage.clear();
		native.invoke.mockReset();
		root = document.createElement("div");
		document.body.replaceChildren(root);
	});
	afterEach(() => {
		dispose?.();
		root.remove();
	});

	it("lists what an agent said, opens it, marks it read and sends the answer", async () => {
		const kept = computer();
		dispose = startApp(root);
		await vi.waitFor(() => expect(kept.notify).toBeDefined());
		kept.notify?.("changed");
		await vi.waitFor(() => expect(root.querySelector(".work-row__words")?.textContent).toBe("A or B?"));
		expect(root.querySelector(".work-row__unread")?.getAttribute("aria-label")).toBe(t("home.talks.unread.one"));

		root.querySelector<HTMLButtonElement>(".work-row__open")?.click();
		await vi.waitFor(() => expect(root.querySelector(".talk .chat__bubble")?.textContent).toBe("A or B?"));
		expect(root.querySelector(".session__title")?.textContent).toBe("login-fix");
		expect(root.querySelector(`button[aria-label="${t("talk.work")}"]`)).not.toBeNull();
		await vi.waitFor(() => expect(kept.read).toBe(1));

		const input = root.querySelector<HTMLTextAreaElement>(".talk textarea")!;
		input.value = "B, please.";
		input.dispatchEvent(new Event("input"));
		root.querySelector<HTMLButtonElement>(".talk .chat__send")?.click();
		await vi.waitFor(() =>
			expect([...root.querySelectorAll(".talk .chat__messages .chat__bubble")].map((each) => each.textContent)).toEqual([
				"A or B?",
				"B, please.",
			]),
		);

		root.querySelector<HTMLButtonElement>(`button[aria-label="${t("뒤로")}"]`)?.click();
		await vi.waitFor(() => expect(root.querySelector(".work-row__words")?.textContent).toBe("B, please."));
		expect(root.querySelector(".work-row__unread")).toBeNull();
	});

	const field = () => root.querySelector<HTMLTextAreaElement>(".talk textarea");
	const tapped = (talk: PushActivation["talk"], sessionId = "terminal-1"): PushActivation => ({
		hub: HUB.id,
		sessionId,
		talk,
	});

	describe("the live listing in a conversation (#4125)", () => {
		const reads = () => native.invoke.mock.calls.filter(([command]) => command === "hub_open").length;
		const button = () => root.querySelector<HTMLButtonElement>(".talk .chat__meta .talk__terminal");
		const waiting = [{ agent: AGENT, limit: "delivery.waiting" }];
		const resting = { ...session, ready: false, presentation: { ...session.presentation, restingSinceMs: Date.now() } };

		async function opened(listed: Record<string, unknown>, held = true) {
			vi.useFakeTimers();
			const kept = computer();
			kept.session = listed;
			Object.assign(kept.messages[0], { author: "me", notDelivered: held ? waiting : [] });
			localStorage.setItem("dure.work.lastConversation", JSON.stringify({ talk: recentKey(HUB.id, "cnv-1") }));
			dispose = startApp(root);
			await vi.advanceTimersByTimeAsync(0);
			kept.notify!("changed");
			await vi.advanceTimersByTimeAsync(0);
			root.querySelector<HTMLButtonElement>(".workspace__peek")!.click();
			await vi.advanceTimersByTimeAsync(0);
			expect(root.querySelector(".talk .chat__bubble")?.textContent).toBe("A or B?");
			return kept;
		}

		afterEach(() => vi.useRealTimers());

		it.each(["resting", "ended", "Chat"])("withdraws the button on the next poll when the agent becomes %s", async (change) => {
			const kept = await opened(session);
			const before = reads();
			expect(button()).not.toBeNull();
			kept.session = change === "resting" ? resting : change === "ended"
				? { ...session, ready: false, last_conversation: true } : { ...session, agent_chat: true };
			await vi.advanceTimersByTimeAsync(1_999);
			expect(reads()).toBe(before);
			await vi.advanceTimersByTimeAsync(1);
			expect(button()).toBeNull();
			expect(reads()).toBe(before + 1);
		});

		it("has no button at rest, then opens the latest terminal when the agent starts and changes sessions", async () => {
			const kept = await opened(resting);
			expect(button()).toBeNull();
			kept.session = session;
			await vi.advanceTimersByTimeAsync(2_000);
			const open = button();
			expect(open).not.toBeNull();
			kept.session = { ...session, session_id: "terminal-2" };
			await vi.advanceTimersByTimeAsync(2_000);
			expect(button()).toBe(open);
			open!.click();
			expect(native.invoke).toHaveBeenCalledWith("attach_hub_session",
				expect.objectContaining({ session: expect.objectContaining({ session_id: "terminal-2" }) }));
		});

		it("opens the current session from the header after the terminal changes", async () => {
			const kept = await opened(session);
			kept.session = { ...session, session_id: "replacement" };
			await vi.advanceTimersByTimeAsync(2_000);
			root.querySelector<HTMLButtonElement>(`[aria-label="${t("talk.work")}"]`)!.click();
			expect(native.invoke).toHaveBeenCalledWith("attach_hub_session",
				expect.objectContaining({ session: expect.objectContaining({ session_id: "replacement" }) }));
		});

		it("reads the listing at Work's pace while it is open and the app is visible", async () => {
			await opened(session, false);
			const before = reads();
			await vi.advanceTimersByTimeAsync(2_000);
			expect(reads()).toBe(before + 1);
			window.dispatchEvent(new Event("pagehide"));
			await vi.advanceTimersByTimeAsync(2_000);
			expect(reads()).toBe(before + 1);
			window.dispatchEvent(new Event("pageshow"));
			await vi.advanceTimersByTimeAsync(2_000);
			expect(reads()).toBe(before + 2);
			root.querySelector<HTMLButtonElement>(".talk .list-back, .session__header .list-back")!.click();
			await vi.advanceTimersByTimeAsync(0);
			expect(root.querySelector(".workspace--drawer")).not.toBeNull();
		});

		it("shows what its agent asks next, though it was opened at rest with the person's message newest (#4290)", async () => {
			const kept = await opened(session, false);
			expect(root.querySelector(".talk .talk__asks button")).toBeNull();
			await vi.advanceTimersByTimeAsync(10_000);
			kept.session = { ...session, presentation: { ...session.presentation, displayState: "blocked" } };
			await vi.advanceTimersByTimeAsync(2_000);
			expect(root.querySelector(".talk .talk__asks button")).not.toBeNull();
		});

		it.each(["blocked", "input"])("refreshes the %s card without a waiting message until the card goes", async (displayState) => {
			const kept = await opened({ ...session, presentation: { ...session.presentation, displayState } }, false);
			const card = () => root.querySelector<HTMLButtonElement>(".talk .talk__asks button");
			expect(card()?.textContent).toBe(t("chat.openTerminal"));
			kept.failAttach = true;
			card()!.click();
			await vi.advanceTimersByTimeAsync(0);
			expect(native.invoke.mock.calls.filter(([command]) => command === "attach_hub_session")).toHaveLength(2);
			expect(root.querySelector(".workspace--drawer")).toBeNull();
			expect(card()).not.toBeNull();
			const before = reads();
			kept.session = session;
			await vi.advanceTimersByTimeAsync(2_000);
			expect(card()).toBeNull();
			expect(reads()).toBe(before + 1);
		});
	});

	it.each(["Chat", "ended", "gone", "hub_unreachable", "hub_refused"])(
		"withdraws the terminal for a waiting message when the listing changes to %s",
		async (change) => {
			const kept = computer();
			Object.assign(kept.messages[0], {
				author: "prn-me", body: "Please check", notDelivered: [{ agent: AGENT, limit: "delivery.waiting" }],
			});
			dispose = startApp(root);
			await vi.waitFor(() => expect(kept.notify).toBeDefined());
			kept.notify?.("changed");
			await vi.waitFor(() => expect(root.querySelector(".work-row__words")?.textContent).toBe("Please check"));
			root.querySelector<HTMLButtonElement>(".work-row__open")!.click();
			const button = () => root.querySelector<HTMLButtonElement>(".talk .chat__meta .talk__terminal");
			await vi.waitFor(() => expect(button()?.textContent).toBe(t("chat.openTerminal")));
			const before = button()!;
			if (change === "Chat") kept.session = { ...session, agent_chat: true };
			if (change === "ended") kept.session = { ...session, ready: false, last_conversation: true };
			if (change === "gone") kept.session = { ...session, presentation: { agentId: "another" } };
			if (change === "hub_unreachable" || change === "hub_refused") kept.failure = change;
			// An alert for a missing session refreshes the listing without leaving the talk.
			kept.tap?.({ hub: HUB.id, sessionId: "missing" });
			await vi.waitFor(() => expect(button()).toBeNull());
			expect(root.querySelector(".talk")?.textContent).toContain(t("talk.delivery.other", { agent: "login-fix" }));
			before.click();
			expect(native.invoke.mock.calls.map(([command]) => command)).not.toContain("attach_hub_session");
		},
	);

	it("opens the conversation a tapped alert's message is in, though home doesn't list it yet", async () => {
		const kept = computer();
		kept.listed = false;
		dispose = startApp(root);
		await vi.waitFor(() => expect(kept.tap).toBeDefined());
		await vi.waitFor(() => expect(kept.notify).toBeDefined());
		kept.listed = true;
		kept.tap?.(tapped({ conversation: "cnv-1" }));
		await vi.waitFor(() => expect(root.querySelector(".talk .chat__bubble")?.textContent).toBe("A or B?"));
		expect(field()?.value).toBe("");
		await vi.waitFor(() => expect(kept.read).toBe(1));
	});

	// push.rs checks these taps against the native failure notification.
	it.each(["invalid", "unconfirmed"] as const)("handles an %s notification reply in the draft and WebView storage", async (result) => {
		const kept = computer();
		dispose = startApp(root);
		await vi.waitFor(() => expect(kept.tap).toBeDefined());
		const marker = crypto.randomUUID();
		const talk = JSON.parse(JSON.stringify(replyTaps[result]).replace("{words}", marker));
		kept.tap?.(tapped(talk));
		await vi.waitFor(() => expect(kept.read).toBe(1));
		const restores = result === "unconfirmed";
		expect(field()?.value === (restores ? marker : "")).toBe(true);
		const draft = keptDraft(localStorage, HUB.id, "cnv-1");
		expect(draft?.text === marker).toBe(restores);
		expect(JSON.stringify(localStorage).includes(marker)).toBe(restores);
		expect(JSON.stringify(sessionStorage).includes(marker)).toBe(false);
	});

	it("puts an answer that didn't leave the alert into the field, before what is there, and sends it under its name", async () => {
		const kept = computer();
		dispose = startApp(root);
		await vi.waitFor(() => expect(kept.tap).toBeDefined());
		kept.notify?.("changed");
		// The conversation is listed: its row says its words.
		await vi.waitFor(() => expect(root.querySelector(".work-row__words")?.textContent).toBe("A or B?"));
		kept.tap?.(tapped({ conversation: "cnv-1", unsent: { text: "B, please." } }));
		await vi.waitFor(() => expect(field()?.value).toBe("B, please."));
		// Open already, and answered from a second alert.
		kept.tap?.(tapped({ conversation: "cnv-1", unsent: { text: "Wait.", clientId: "alert-1-9" } }));
		await vi.waitFor(() => expect(field()?.value).toBe("Wait.\nB, please."));
		expect(root.querySelectorAll(".talk")).toHaveLength(1);

		field()!.value = "Wait.";
		field()!.dispatchEvent(new Event("input"));
		root.querySelector<HTMLButtonElement>(".talk .chat__send")?.click();
		await vi.waitFor(() => expect(kept.messages[1]).toMatchObject({ body: "Wait.", clientId: "alert-1-9" }));
	});

	it("keeps an answer given back for a computer it never read, until its conversation opens", async () => {
		const kept = computer();
		kept.answers = false;
		dispose = startApp(root);
		await vi.waitFor(() => expect(kept.tap).toBeDefined());
		kept.tap?.(tapped({ conversation: "cnv-1", unsent: { text: "B, please." } }, "terminal-9"));
		await vi.waitFor(() => expect(root.textContent).toContain(t("notifications.push.open.unavailable")));
		kept.answers = true;
		kept.notify?.("changed");
		// The conversation is listed: its row says its words.
		await vi.waitFor(() => expect(root.querySelector(".work-row__words")?.textContent).toBe("A or B?"));
		root.querySelector<HTMLButtonElement>(".work-row__open")?.click();
		await vi.waitFor(() => expect(field()?.value).toBe("B, please."));
	});

	it("leaves the chat that is open alone when an answer goes back into another conversation", async () => {
		const kept = computer();
		dispose = startApp(root);
		await vi.waitFor(() => expect(kept.tap).toBeDefined());
		kept.tap?.(tapped({ conversation: "cnv-1" }));
		await vi.waitFor(() => expect(field()).not.toBeNull());
		const open = field();
		kept.tap?.(tapped({ conversation: "cnv-9", unsent: { text: "B, please." } }, "terminal-9"));
		await vi.waitFor(() => expect(root.textContent).toContain(t("notifications.push.open.unavailable")));
		expect(field()).toBe(open);
		expect(open?.value).toBe("");
	});

	it("opens what was tapped last, and keeps the words of the tap before", async () => {
		const kept = computer();
		kept.listed = false;
		dispose = startApp(root);
		await vi.waitFor(() => expect(kept.tap).toBeDefined());
		kept.listed = true;
		kept.tap?.(tapped({ conversation: "cnv-1", unsent: { text: "B, please." } }));
		kept.tap?.({ hub: HUB.id, sessionId: "terminal-1" });
		await vi.waitFor(() =>
			expect(native.invoke.mock.calls.map(([command]) => command)).toContain("attach_hub_session"),
		);
		expect(root.querySelector(".talk")).toBeNull();
		expect(JSON.stringify({ ...localStorage })).toContain("B, please.");
	});

	it("opens the agent where its computer lists no such conversation", async () => {
		const kept = computer();
		dispose = startApp(root);
		await vi.waitFor(() => expect(kept.tap).toBeDefined());
		kept.tap?.(tapped({ conversation: "cnv-9" }));
		await vi.waitFor(() =>
			expect(native.invoke.mock.calls.map(([command]) => command)).toContain("attach_hub_session"),
		);
		expect(root.querySelector(".talk")).toBeNull();
	});

	it("asks nothing of a computer that doesn't serve it", async () => {
		computer(false);
		dispose = startApp(root);
		await vi.waitFor(() => expect(root.querySelector('[data-session-id="terminal-1"]')).not.toBeNull());
		expect(native.invoke.mock.calls.filter(([command]) => command.startsWith("hub_personal"))).toEqual([]);
		// The agent's row alone: no conversation was asked for.
		expect(root.querySelectorAll(".work-row")).toHaveLength(1);
	});
});

/** An alert about what an agent asks opens its conversation with the person,
 * with what it asks above the box (#3113). */
describe("an alert about what an agent asks", () => {
	let root: HTMLElement;
	let dispose: (() => void) | undefined;
	const approval = {
		attentionId: "attention-7",
		request: {
			toolName: "Bash",
			summary: "cargo test -p dure",
			choices: ["approve", "approve_always", "deny"],
			dialogName: "approve Bash: cargo test -p dure",
			whole: true,
		},
	};
	/** The agent as its computer lists it, in `displayState`. */
	const agent = (displayState: string, presentation: Record<string, unknown> = {}) => ({
		...session,
		terminal_epoch: "epoch-1",
		approval_answer: true,
		presentation: { ...session.presentation, displayState, ...presentation },
	});
	/** The app, once its computer listed the agent as `listed`. */
	async function started(listed: Record<string, unknown>, talks = true): Promise<ReturnType<typeof computer>> {
		const kept = computer();
		kept.session = listed;
		kept.listed = talks;
		dispose = startApp(root);
		await vi.waitFor(() => expect(kept.tap).toBeDefined());
		await vi.waitFor(() => expect(kept.notify).toBeDefined());
		kept.notify?.("changed");
		await vi.waitFor(() => expect(root.querySelector('[data-needs-you="terminal-1"], .work-row--waits')).not.toBeNull());
		return kept;
	}
	const tap = (kept: ReturnType<typeof computer>, sessionId = "terminal-1") => kept.tap?.({ hub: HUB.id, sessionId });
	const asked = () => root.querySelector<HTMLElement>(".talk .talk__asks");
	const button = (label: string) =>
		[...(asked()?.querySelectorAll("button") ?? [])].find((each) => each.textContent === label);
	const attached = () => native.invoke.mock.calls.map(([command]) => command).includes("attach_hub_session");

	beforeEach(() => {
		localStorage.clear();
		native.invoke.mockReset();
		biometric.authenticate.mockClear();
		root = document.createElement("div");
		document.body.replaceChildren(root);
	});
	afterEach(() => {
		dispose?.();
		dispose = undefined;
		vi.useRealTimers();
		root.remove();
	});

	it("opens on the approval above the box, answers it there, and the card goes once the computer took it", async () => {
		// The test moves the clock; `vi.waitFor` moves it too as it looks again.
		vi.useFakeTimers();
		const kept = await started(agent("blocked", { approval }));
		tap(kept);
		await vi.waitFor(() => expect(button(t("home.needsYou.approve"))).toBeDefined());
		await vi.waitFor(() => expect(root.querySelector(".talk .chat__bubble")?.textContent).toBe("A or B?"));
		expect(asked()?.textContent).toContain("cargo test -p dure");
		expect(attached()).toBe(false);

		await vi.advanceTimersByTimeAsync(NEW_CARD_HOLD_MS);
		expect(button(t("home.needsYou.approve"))?.disabled).toBe(false);
		kept.session = agent("working");
		button(t("home.needsYou.approve"))?.click();
		await vi.waitFor(() =>
			expect(kept.approved).toEqual([expect.objectContaining({ attentionId: "attention-7", choice: "approve" })]),
		);
		expect(biometric.authenticate).toHaveBeenCalledTimes(1);
		await vi.waitFor(() => expect(asked()?.hidden).toBe(true));
		expect(asked()?.children).toHaveLength(0);
		expect(root.querySelector(".talk")).not.toBeNull();
	});

	it("keeps the answers of an approval off while one is on its way, however long that takes (#4341)", async () => {
		vi.useFakeTimers();
		const kept = await started(agent("input"));
		tap(kept);
		await vi.waitFor(() => expect(asked()?.textContent).toContain(t("home.needsYou.input")));
		kept.session = agent("blocked", { approval });
		await vi.advanceTimersByTimeAsync(4 * NEW_CARD_HOLD_MS);
		await vi.waitFor(() => expect(button(t("home.needsYou.approve"))?.disabled).toBe(false));

		// The person has yet to look at the phone.
		biometric.authenticate.mockImplementationOnce(() => new Promise(() => {}));
		button(t("home.needsYou.approve"))?.click();
		await vi.waitFor(() => expect(biometric.authenticate).toHaveBeenCalledTimes(1));
		for (let passed = 0; passed < 4 * NEW_CARD_HOLD_MS; passed += 50) {
			await vi.advanceTimersByTimeAsync(50);
			for (const choice of ["approve", "deny"] as const) {
				expect(button(t(`home.needsYou.${choice}`))?.disabled, `${choice} after ${passed} ms`).toBe(true);
			}
		}
		expect(kept.approved).toEqual([]);
	});

	it("leads an approval the phone can't answer to the terminal, from its conversation", async () => {
		const kept = await started({ ...agent("blocked"), approval_answer: false });
		tap(kept);
		await vi.waitFor(() => expect(button(t("chat.openTerminal"))).toBeDefined());
		expect(asked()?.textContent).toContain(t("chat.approval.inTerminal"));
		expect(button(t("home.needsYou.approve"))).toBeUndefined();
	});

	it("shows a question as its row says it, and the card goes once the computer says it was answered elsewhere", async () => {
		const kept = await started(agent("input"));
		tap(kept);
		await vi.waitFor(() => expect(asked()?.textContent).toContain(t("home.needsYou.input")));
		expect(attached()).toBe(false);

		kept.session = agent("working");
		// An alert for an agent the phone doesn't list reads every computer again.
		tap(kept, "terminal-9");
		await vi.waitFor(() => expect(asked()?.hidden).toBe(true));
		expect(root.querySelector(".talk")).not.toBeNull();
	});

	it("opens the agent itself when it has no conversation with the person, or waits on something else", async () => {
		const alone = await started(agent("blocked", { approval }), false);
		tap(alone);
		await vi.waitFor(() => expect(attached()).toBe(true));
		expect(root.querySelector(".talk")).toBeNull();
		dispose?.();
		native.invoke.mockReset();

		const failed = await started(agent("error"));
		tap(failed);
		await vi.waitFor(() => expect(attached()).toBe(true));
		expect(root.querySelector(".talk")).toBeNull();
	});
});

/** The Work list stands over the conversation last open (#3089). */
describe("the Work list over the last conversation", () => {
	let root: HTMLElement;
	let dispose: (() => void) | undefined;
	const LAST = "dure.work.lastConversation";
	const talk = recentKey(HUB.id, "cnv-1");
	/** The app, once its computer listed what its agent said. */
	async function open(): Promise<ReturnType<typeof computer>> {
		const kept = computer();
		dispose = startApp(root);
		await vi.waitFor(() => expect(kept.notify).toBeDefined());
		kept.notify?.("changed");
		await vi.waitFor(() => expect(root.querySelector(".work-row__words")?.textContent).toBe("A or B?"));
		return kept;
	}
	const settled = () => new Promise((resolve) => setTimeout(resolve, 50));

	beforeEach(() => {
		localStorage.clear();
		native.invoke.mockReset();
		native.back = undefined;
		root = document.createElement("div");
		document.body.replaceChildren(root);
	});
	afterEach(() => {
		dispose?.();
		dispose = undefined;
		root.remove();
	});

	function touch(target: Element, type: string, x: number, at: number, fingers = 1) {
		const event = new Event(type, { bubbles: true, cancelable: true });
		const point = { clientX: x, clientY: 150 };
		Object.defineProperties(event, {
			touches: { value: type === "touchend" ? [] : Array(fingers).fill(point) },
			changedTouches: { value: [point] },
			timeStamp: { value: at },
		});
		target.dispatchEvent(event);
		return event.defaultPrevented;
	}

	it("pauses reads while sliding and lets native Back open the drawer after cancellation", async () => {
		const agent = vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Android");
		try {
			const kept = await open();
			root.querySelector<HTMLButtonElement>(".work-row__open")!.click();
			await vi.waitFor(() => expect(kept.read).toBe(1));
			const scroll = root.querySelector(".chat__scroll")!;
			touch(scroll, "touchstart", 10, 0);
			touch(scroll, "touchmove", 370, 200);
			kept.messages.push({ ...kept.messages[0], id: "m-2", seq: 2, body: "Next" });
			kept.notify!("changed");
			await settled();
			expect(kept.read).toBe(1);
			touch(scroll, "touchcancel", 370, 250);
			await vi.waitFor(() => expect(kept.read).toBe(2));
			native.back!();
			expect(root.querySelector(".workspace--drawer .chat__scroll")).toBe(scroll);
		} finally {
			agent.mockRestore();
		}
	});

	it("keeps the row under a closing finger until release even as messages arrive", async () => {
		localStorage.setItem(LAST, JSON.stringify({ talk }));
		const kept = await open();
		const row = root.querySelector(".work-row__open")!;
		touch(row, "touchstart", 300, 0);
		touch(row, "touchmove", 130, 200);
		kept.messages.push({ ...kept.messages[0], id: "m-2", seq: 2, body: "Next" });
		kept.notify!("changed");
		await settled();
		expect(row.isConnected).toBe(true);
		expect(kept.read).toBe(0);
		touch(row, "touchmove", 280, 300);
		touch(row, "touchend", 280, 320);
		await vi.waitFor(() => expect(root.querySelector(".workspace--drawer .work-row__words")?.textContent).toBe("Next"));
		expect(kept.read).toBe(0);
	});

	it("keeps an unread last conversation unread locally and on the computer across a background start (#5689)", async () => {
		localStorage.setItem(LAST, JSON.stringify({ talk }));
		let visibility: DocumentVisibilityState = "hidden";
		const visibilitySpy = vi
			.spyOn(document, "visibilityState", "get")
			.mockImplementation(() => visibility);
		try {
			const kept = computer();
			dispose = startApp(root);
			await settled();

			// Started in the background (e.g. a silent push wake): no page startup IPC,
			// no conversation mounted, and nothing marked read or seen.
			expect(native.invoke).not.toHaveBeenCalled();
			expect(kept.read).toBe(0);
			expect(localStorage.getItem("dure.homeSeenResults.v1")).toBeNull();
			expect(root.querySelector(".workspace__behind")).toBeNull();
			expect(root.querySelector(".talk")).toBeNull();

			// Opening the app later shows Home over the unread last conversation, still
			// unread locally and on the computer until the person actually opens it.
			visibility = "visible";
			document.dispatchEvent(new Event("visibilitychange"));
			await vi.waitFor(() => expect(kept.notify).toBeDefined());
			kept.notify?.("changed");
			await vi.waitFor(() => expect(root.querySelector(".work-row__words")?.textContent).toBe("A or B?"));
			await settled();
			expect(kept.read).toBe(0);
			expect(native.invoke.mock.calls.map(([cmd]) => cmd)).not.toContain("hub_personal_command");
			expect(root.querySelector(".work-row--waits")).not.toBeNull();

			// Explicitly opening the conversation marks it read as usual.
			root.querySelector<HTMLButtonElement>(".work-row__open")?.click();
			await vi.waitFor(() => expect(kept.read).toBe(1));

			// If a new message arrives while hidden (e.g. phone locked mid-conversation),
			// refresh must not mark it read until the app is visible again.
			visibility = "hidden";
			document.dispatchEvent(new Event("visibilitychange"));
			kept.messages.push({ ...kept.messages[0], id: "m-2", seq: 2, body: "While locked" });
			kept.notify?.("changed");
			await settled();
			expect(kept.read).toBe(1);
		} finally {
			visibilitySpy.mockRestore();
		}
	});

	it("keeps the conversation behind Home and its reading position across a lock/hide redraw (#5689)", async () => {
		let visibility: DocumentVisibilityState = "visible";
		const visibilitySpy = vi
			.spyOn(document, "visibilityState", "get")
			.mockImplementation(() => visibility);
		try {
			const kept = await open();
			root.querySelector<HTMLButtonElement>(".work-row__open")?.click();
			await vi.waitFor(() => expect(kept.read).toBe(1));
			const scroll = root.querySelector<HTMLElement>(".talk .chat__scroll");
			expect(scroll).not.toBeNull();
			if (scroll) {
				Object.defineProperty(scroll, "scrollHeight", { value: 900 });
				scroll.scrollTop = 215;
				scroll.dispatchEvent(new Event("scroll"));
			}

			// Return to Work so the conversation stands behind Home.
			root.querySelector<HTMLButtonElement>(".list-back")?.click();
			await vi.waitFor(() => expect(root.querySelector(".workspace--drawer .chat__scroll")).toBe(scroll));

			// Start an explicit refresh, then hide the app before its reply lands so
			// Home redraws while hidden (the exact path a lock-screen transition hits).
			const priorInvoke = native.invoke.getMockImplementation();
			let releaseHubOpen: (() => void) | undefined;
			const hubOpenHeld = new Promise<void>((resolve) => {
				releaseHubOpen = resolve;
			});
			let pausedOnce = false;
			native.invoke.mockImplementation(async (command, args) => {
				if (command === "hub_open" && !pausedOnce) {
					pausedOnce = true;
					await hubOpenHeld;
				}
				return priorInvoke?.(command, args);
			});

			root.querySelector<HTMLButtonElement>(".home__refresh")?.click();
			await vi.waitFor(() => expect(pausedOnce).toBe(true));

			visibility = "hidden";
			document.dispatchEvent(new Event("visibilitychange"));
			releaseHubOpen?.();
			await settled();

			// Even after the hidden redraw, the conversation stays mounted with its scroll intact.
			expect(root.querySelector(".workspace--drawer .chat__scroll")).toBe(scroll);
			expect(scroll?.scrollTop).toBe(215);
			expect(kept.read).toBe(1);

			visibility = "visible";
			document.dispatchEvent(new Event("visibilitychange"));
			await settled();
			expect(root.querySelector(".workspace--drawer .chat__scroll")).toBe(scroll);
			expect(scroll?.scrollTop).toBe(215);
		} finally {
			visibilitySpy.mockRestore();
		}
	});

	it("peeks without changing the conversation, and keeps both reading positions, files and the answer to a message", async () => {
		const kept = await open();
		const body = () => root.querySelector<HTMLElement>(".home__body")!;
		body().scrollTop = 115;
		expect(touch(body(), "touchstart", 280, 0)).toBe(false);
		expect(touch(body(), "touchmove", 90, 200)).toBe(false);
		touch(body(), "touchend", 90, 220);
		expect(kept.read).toBe(0);
		Object.assign(kept.messages[0], {
			ask: { state: "open", response: { kind: "fields", fields: [{ id: "branch", label: "Which branch?" }] } },
		});
		root.querySelector<HTMLButtonElement>(".work-row__open")!.click();
		await vi.waitFor(() => expect(kept.read).toBe(1));
		const field = root.querySelector<HTMLTextAreaElement>(".talk textarea")!;
		const answer = () => root.querySelector<HTMLInputElement>(".talk-question input")!;
		const type = (input: HTMLInputElement | HTMLTextAreaElement, value: string) => {
			input.value = value;
			input.dispatchEvent(new Event("input"));
		};
		type(answer(), "feature");
		type(field, "B, please");
		const picker = root.querySelector<HTMLInputElement>(".talk input[type=file]")!;
		Object.defineProperty(picker, "files", { value: [new File(["notes"], "plan.txt")] });
		picker.dispatchEvent(new Event("change"));
		await vi.waitFor(() => expect(root.querySelector(".chat__picture-name")?.textContent).toBe("plan.txt"));
		const scroll = root.querySelector<HTMLElement>(".talk .chat__scroll")!;
		Object.defineProperty(scroll, "scrollHeight", { value: 900 });
		scroll.scrollTop = 215;
		scroll.dispatchEvent(new Event("scroll"));
		const check = () => {
			expect(root.querySelector(".talk .chat__scroll")).toBe(scroll);
			expect(scroll.scrollTop).toBe(215);
			expect(root.querySelector(".talk textarea")).toBe(field);
			expect(field.value).toBe("B, please");
			expect(root.querySelector(".chat__picture-name")?.textContent).toBe("plan.txt");
			expect(answer().value).toBe("feature");
			expect(JSON.parse(localStorage.getItem(LAST)!)).toEqual({ talk });
		};
		const workspace = root.querySelector<HTMLElement>(".workspace--detail")!;
		// How far the page went: a finger's first 10 px only say which way it goes.
		const travelled = (node: HTMLElement) => Number(node.style.getPropertyValue("--work-progress")) * window.innerWidth;
		const session = root.querySelector(".session");
		let slid: HTMLElement | undefined;
		for (const finish of ["short", "reverse", "touchcancel", "second finger", "open"]) {
			touch(scroll, "touchstart", 20, 0);
			expect(touch(scroll, "touchmove", 55, 150)).toBe(true);
			expect(travelled(workspace)).toBeCloseTo(25);
			if (finish !== "short") {
				touch(scroll, "touchmove", 220, 300);
				expect(travelled(workspace)).toBeCloseTo(190);
			}
			expect(root.querySelector(".session")).toBe(session);
			const list = body();
			expect(list.isConnected).toBe(true);
			slid = list;
			if (finish === "second finger") touch(scroll, "touchstart", 220, 310, 2);
			if (finish === "reverse") touch(scroll, "touchmove", 35, 380);
			const end = finish === "short" ? 55 : finish === "reverse" ? 35 : 220;
			touch(scroll, finish === "touchcancel" ? finish : "touchend", end, 400);
			await settled();
			if (finish !== "open") {
				expect(root.querySelector(".workspace--detail")).toBe(workspace);
				expect(workspace.style.cssText).toBe("");
				expect(workspace.className).toBe("workspace workspace--detail");
				check();
			}
		}
		// The slide ends in the very nodes it moved: the page and the list drawn as it began.
		expect(root.querySelector(".workspace--drawer")).toBe(workspace);
		expect(root.querySelector(".workspace__behind")).toBe(session);
		expect(body()).toBe(slid);
		expect(body().scrollTop).toBe(115);
		body().scrollTop = 162;
		kept.messages.push({ ...kept.messages[0], id: "m-2", seq: 2, body: "Still here" });
		kept.notify!("changed");
		await vi.waitFor(() => expect(root.querySelector(".work-row__words")?.textContent).toBe("Still here"));
		const row = root.querySelector(".work-row__open")!;
		const drawer = root.querySelector<HTMLElement>(".workspace--drawer")!;
		touch(row, "touchstart", 300, 0);
		expect(touch(row, "touchmove", 155, 190)).toBe(true);
		expect(travelled(drawer)).toBeCloseTo(window.innerWidth - 135);
		expect(root.querySelector(".workspace__behind .chat__scroll")).toBe(scroll);
		expect(kept.read).toBe(1);
		touch(row, "touchend", 155, 210);
		await vi.waitFor(() => expect(kept.read).toBe(2));
		check();
		root.querySelector<HTMLButtonElement>(".list-back")!.click();
		expect(body().scrollTop).toBe(162);
		root.querySelector<HTMLButtonElement>(".workspace__peek")!.click();
		await settled();
		check();
	});

	it("opens on it, under the list as a drawer, and reads nothing there until it is opened", async () => {
		localStorage.setItem(LAST, JSON.stringify({ talk }));
		const kept = await open();
		await vi.waitFor(() => expect(root.querySelector(".workspace--drawer")).not.toBeNull());
		const behind = root.querySelector<HTMLElement>(".workspace__behind")!;
		expect(behind.inert).toBe(true);
		expect(behind.getAttribute("aria-hidden")).toBe("true");
		expect(behind.querySelector(".talk")).not.toBeNull();
		// Its row is the one open.
		const current = root.querySelector(".work-row--current");
		expect(current?.querySelector(".work-row__name")?.textContent).toBe("login-fix");
		expect(current?.querySelector("button")?.getAttribute("aria-current")).toBe("true");
		// Drawn under the list, it marks nothing read.
		await settled();
		expect(kept.read).toBe(0);

		const peek = root.querySelector<HTMLButtonElement>(".workspace__peek")!;
		expect(peek.getAttribute("aria-label")).toBe(t("work.peek", { name: "login-fix" }));
		peek.click();
		await vi.waitFor(() => expect(root.querySelector(".workspace__behind")).toBeNull());
		// Drawn behind, it read nothing: opened, it reads its words.
		await vi.waitFor(() => expect(root.querySelector(".talk .chat__bubble")?.textContent).toBe("A or B?"));
		await vi.waitFor(() => expect(kept.read).toBe(1));
	});

	it.each([
		["nothing was open", undefined],
		["its computer no longer lists it", JSON.stringify({ talk: recentKey(HUB.id, "cnv-gone") })],
		["what was kept is unreadable", "{not json"],
	])("opens on the list alone when %s", async (_, kept) => {
		if (kept !== undefined) localStorage.setItem(LAST, kept);
		await open();
		expect(root.querySelector(".workspace--drawer")).toBeNull();
		expect(root.querySelector(".workspace__peek")).toBeNull();
		expect(root.querySelector(".work-row--current")).toBeNull();
	});

	it("clears the Work unread mark when a second message arrives before the first read reply", async () => {
		const kept = await open();
		const invoke = native.invoke.getMockImplementation()!;
		let confirm!: () => void;
		const pending = new Promise<void>((resolve) => { confirm = resolve; });
		native.invoke.mockImplementation(async (command, args) => {
			const reply = await invoke(command, args);
			if (command === "hub_personal_command") await pending;
			return reply;
		});
		root.querySelector<HTMLButtonElement>(".work-row__open")!.click();
		await vi.waitFor(() => expect(kept.read).toBe(1));
		kept.messages.push({ ...kept.messages[0], id: "m-2", seq: 2, body: "I took B." });
		kept.notify!("changed");
		await vi.waitFor(() => expect(root.querySelector(".talk")?.textContent).toContain("I took B."));
		confirm();
		await settled();
		root.querySelector<HTMLButtonElement>(".list-back")!.click();
		await vi.waitFor(() => expect(root.querySelector(".work-row__words")?.textContent).toBe("I took B."));
		expect(root.querySelector(".work-row__unread")).toBeNull();
	});

	it("still clears the unread mark for a seen message if the person leaves before the first read reply settles", async () => {
		const kept = await open();
		const invoke = native.invoke.getMockImplementation()!;
		let confirm!: () => void;
		const pending = new Promise<void>((resolve) => { confirm = resolve; });
		native.invoke.mockImplementation(async (command, args) => {
			const reply = await invoke(command, args);
			if (command === "hub_personal_command") await pending;
			return reply;
		});
		root.querySelector<HTMLButtonElement>(".work-row__open")!.click();
		await vi.waitFor(() => expect(kept.read).toBe(1));
		kept.messages.push({ ...kept.messages[0], id: "m-2", seq: 2, body: "I took B." });
		kept.notify!("changed");
		await vi.waitFor(() => expect(root.querySelector(".talk")?.textContent).toContain("I took B."));
		// Leave back to Work before the first mark_read reply settles; a later unseen message must stay unread.
		root.querySelector<HTMLButtonElement>(".list-back")!.click();
		kept.messages.push({ ...kept.messages[0], id: "m-3", seq: 3, body: "One more thing." });
		confirm();
		await vi.waitFor(() => expect(kept.read).toBe(2));
	});

	it("keeps the conversation it opens as the last one, and stands over it on the way back", async () => {
		await open();
		root.querySelector<HTMLButtonElement>(".work-row__open")?.click();
		await vi.waitFor(() => expect(root.querySelector(".talk .chat__bubble")?.textContent).toBe("A or B?"));
		expect(JSON.parse(localStorage.getItem(LAST) ?? "null")).toEqual({ talk });

		root.querySelector<HTMLButtonElement>(`button[aria-label="${t("뒤로")}"]`)?.click();
		await vi.waitFor(() => expect(root.querySelector(".workspace--drawer .workspace__behind .talk")).not.toBeNull());
		expect(root.querySelector(".work-row--current")).not.toBeNull();
	});

	it.each(["press", "slide"])("holds the search row during a %s and marks only the person's words on release", async (gesture) => {
		localStorage.setItem(LAST, JSON.stringify({ talk }));
		const kept = computer();
		const invoke = native.invoke.getMockImplementation()!;
		let answer!: (value: unknown) => void;
		const pending = new Promise((resolve) => { answer = resolve; });
		const asked = vi.fn();
		native.invoke.mockImplementation(async (command, args) => {
			if (command === "hub_open") return { ...probe(true), personal_search_v1: true, sessions: [kept.session] };
			if ((args as { input?: { query?: { read: string } } })?.input?.query?.read === "search") {
				asked();
				return pending;
			}
			return invoke(command, args);
		});
		dispose = startApp(root);
		await vi.waitFor(() => expect(kept.notify).toBeDefined());
		kept.notify?.("changed");
		await vi.waitFor(() => expect(root.querySelector(".work-row__words")?.textContent).toBe("A or B?"));
		root.querySelector<HTMLButtonElement>(".work-search")!.click();
		const input = root.querySelector<HTMLInputElement>(".work-search__input")!;
		input.value = "login";
		input.dispatchEvent(new Event("input"));
		await vi.waitFor(() => expect(asked).toHaveBeenCalledOnce());
		const row = root.querySelector(".work-row__open")!;
		if (gesture === "press") row.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true }));
		else {
			touch(row, "touchstart", 300, 0);
			expect(touch(row, "touchmove", 180, 200)).toBe(true);
		}
		answer({ result: { answer: { answer: "found", with: { hits: [
			{ ...kept.messages[0], body: "Check login", author: "person" },
			{ ...kept.messages[0], id: "m-2", seq: 2, body: "Fixed login" },
		], complete: true } } } });
		await settled();
		expect(row.isConnected).toBe(true);
		expect(root.querySelector(".work-match")).toBeNull();
		if (gesture === "press") row.dispatchEvent(new MouseEvent("pointerup", { bubbles: true }));
		else touch(row, "touchcancel", 180, 300);
		const excerpts = () => [...root.querySelectorAll(".work-match__excerpt")];
		await vi.waitFor(() => expect(excerpts()).toHaveLength(2));
		expect(root.querySelector(".work-search__input")).toBe(input);
		expect(excerpts().map((node) => node.textContent)).toEqual([t("work.conversations.yours", { text: "Check login" }), "Fixed login"]);
		expect(excerpts()[0].querySelector("mark")?.textContent).toBe("login");
	});

	it("opens an older Work match in an ended conversation and returns to the same results", async () => {
		const kept = computer();
		const first = kept.messages[0];
		kept.messages.push({ ...first, id: "m-2", seq: 2, body: "Check the **pool timeout**." });
		for (let seq = 3; seq <= 90; seq++) kept.messages.push({ ...first, id: `m-${seq}`, seq, body: `Reply ${seq}` });
		const invoke = native.invoke.getMockImplementation()!;
		const searches: unknown[] = [];
		native.invoke.mockImplementation(async (command, args) => {
			if (command === "hub_open") return { ...probe(true), personal_search_v1: true, sessions: [] };
			const query = (args as { input?: { query?: { read: string; range: "latest" | { after: number } } } })?.input?.query;
			if (query?.read === "search") {
				searches.push(query);
				return { result: { answer: { answer: "found", with: { hits: [kept.messages[1]], complete: true } } } };
			}
			if (query?.read === "timeline") {
				const start = query.range === "latest" ? 40 : query.range.after;
				const messages = kept.messages.slice(start, start + 50);
				return { result: { answer: { answer: "messages", with: { messages, more: true } } } };
			}
			if (query?.read === "recent") {
				const recent = await invoke(command, args) as { result: { answer: { with: { items: { with: object[] }[] } } } };
				Object.assign(recent.result.answer.with.items[0].with[0], { here: false, project: "Atlas" });
				return recent;
			}
			return invoke(command, args);
		});
		dispose = startApp(root);
		await vi.waitFor(() => expect(kept.notify).toBeDefined());
		kept.notify?.("changed");
		await vi.waitFor(() => expect(root.querySelector(".work-row__words")?.textContent).toBe("Reply 90"));
		root.querySelector<HTMLButtonElement>(".work-search")!.click();
		const input = () => root.querySelector<HTMLInputElement>(".work-search__input")!;
		input().value = "pool timeout";
		input().dispatchEvent(new Event("input"));
		const match = () => root.querySelector<HTMLButtonElement>(".work-match");
		await vi.waitFor(() => expect(match()?.textContent).toContain("Check the pool timeout."));
		expect(match()?.querySelector("mark")?.textContent).toBe("pool");
		expect(match()?.textContent).toContain("Atlas");
		expect(match()?.textContent).toContain("Laptop");
		const list = () => root.querySelector<HTMLElement>(".home__body")!;
		list().scrollTop = 318;
		match()!.click();
		const target = () => root.querySelector('.talk [data-seq="2"]');
		await vi.waitFor(() => expect(target()?.classList.contains("talk__match")).toBe(true));
		expect(document.activeElement).toBe(target());
		expect(root.querySelector(".talk")?.textContent).toContain("A or B?");
		expect(root.querySelector(".talk")?.textContent).toContain("Reply 3");
		expect(root.querySelector(".talk textarea")).toBeNull();
		expect(native.invoke.mock.calls.map(([name]) => name)).not.toContain("hub_personal_command");
		expect(native.invoke.mock.calls.map(([name]) => name)).not.toContain("attach_hub_session");
		root.querySelector<HTMLButtonElement>(".list-back")!.click();
		expect(input().value).toBe("pool timeout");
		expect(list().scrollTop).toBe(318);
		expect(match()?.textContent).toContain("Check the pool timeout.");
		list().scrollTop = 215;
		const row = match()!;
		touch(row, "touchstart", 300, 0);
		expect(touch(row, "touchmove", 110, 180)).toBe(true);
		touch(row, "touchend", 110, 210);
		await vi.waitFor(() => expect(root.querySelector(".workspace--detail")).not.toBeNull());
		expect(target()?.classList.contains("talk__match")).toBe(true);
		const scroll = root.querySelector(".talk .chat__scroll")!;
		touch(scroll, "touchstart", 20, 0);
		expect(touch(scroll, "touchmove", 245, 180)).toBe(true);
		const sliding = list();
		touch(scroll, "touchend", 245, 210);
		await vi.waitFor(() => expect(root.querySelector(".workspace--drawer")).not.toBeNull());
		expect(list()).toBe(sliding);
		expect(input().value).toBe("pool timeout");
		expect(list().scrollTop).toBe(215);
		expect(match()?.textContent).toContain("Check the pool timeout.");
		expect(native.invoke.mock.calls.map(([name]) => name)).not.toContain("hub_personal_command");
		expect(searches).toEqual([{ read: "search", text: "pool timeout", kinds: ["dm"], limit: 50 }]);
	});

	it("still filters rows and names the older computer without sending it a search", async () => {
		await open();
		root.querySelector<HTMLButtonElement>(".work-search")!.click();
		const input = root.querySelector<HTMLInputElement>(".work-search__input")!;
		input.value = "login";
		input.dispatchEvent(new Event("input"));
		expect(root.querySelector(".work-row__name")?.textContent).toBe("login-fix");
		await vi.waitFor(() => expect(root.querySelector(".work-results [role=status]")?.textContent).toContain("Laptop"));
		expect(native.invoke.mock.calls).not.toContainEqual(["hub_personal_query", expect.objectContaining({
			input: expect.objectContaining({ query: expect.objectContaining({ read: "search" }) }),
		})]);
	});

	it("leaves Search for the list when a row is opened from it", async () => {
		await open();
		root.querySelector<HTMLButtonElement>(".work-search")?.click();
		await vi.waitFor(() => expect(root.querySelector(".work-search__input")).not.toBeNull());
		// The foot gives way to the keyboard while Search is open.
		expect(root.querySelector(".work-foot")).toBeNull();
		root.querySelector<HTMLButtonElement>(".work-row__open")?.click();
		await vi.waitFor(() => expect(root.querySelector(".talk .chat__bubble")).not.toBeNull());
		root.querySelector<HTMLButtonElement>(`button[aria-label="${t("뒤로")}"]`)?.click();
		await vi.waitFor(() => expect(root.querySelector(".work-foot")).not.toBeNull());
		expect(root.querySelector(".work-search__input")).toBeNull();
	});

	it("closes Search with Android's Back, and Cancel does the same", async () => {
		const agent = Object.getOwnPropertyDescriptor(navigator, "userAgent");
		Object.defineProperty(navigator, "userAgent", { configurable: true, value: "Mozilla/5.0 (Linux; Android 15)" });
		try {
			await open();
			root.querySelector<HTMLButtonElement>(".work-search")?.click();
			await vi.waitFor(() => expect(root.querySelector(".work-search__input")).not.toBeNull());
			await vi.waitFor(() => expect(native.back).toBeDefined());
			native.back?.();
			await vi.waitFor(() => expect(root.querySelector(".work-search__input")).toBeNull());
			expect(root.querySelector(".work-search")).not.toBeNull();
			expect(root.querySelector(".work-foot")).not.toBeNull();

			root.querySelector<HTMLButtonElement>(".work-search")?.click();
			await vi.waitFor(() => expect(root.querySelector(".work-search__cancel")).not.toBeNull());
			root.querySelector<HTMLButtonElement>(".work-search__cancel")?.click();
			await vi.waitFor(() => expect(root.querySelector(".work-search__input")).toBeNull());
		} finally {
			if (agent) Object.defineProperty(navigator, "userAgent", agent);
			else delete (navigator as { userAgent?: string }).userAgent;
		}
	});
});
