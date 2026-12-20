import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const native = vi.hoisted(() => ({
	invoke: vi.fn(async (_command: string, _args?: unknown): Promise<unknown> => undefined),
}));
vi.mock("@tauri-apps/api/core", () => ({
	Channel: class {
		onmessage?: (notice: string) => void;
	},
	invoke: (command: string, args?: unknown) => native.invoke(command, args),
}));

import { startApp } from "./app";
import { t } from "./i18n";
import type { PushActivation } from "./pushActivation";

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
	};
	native.invoke.mockImplementation(async (command, args) => {
		const { channel, input } = (args ?? {}) as {
			channel?: { onmessage?: (notice: unknown) => void };
			input?: { query?: { read: string }; command?: { do: string; seq: number; body: string; clientId: string } };
		};
		switch (command) {
			case "hub_list":
				return [HUB];
			case "hub_layouts":
				return {};
			case "list_servers":
			case "take_session_census":
				return [];
			case "hub_open":
				return probe(personal);
			case "attach_hub_session":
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
		await vi.waitFor(() => expect(root.querySelector(".talks__words")?.textContent).toBe("A or B?"));
		expect(root.querySelector(".talks .group-heading__count")?.textContent).toBe("1");

		root.querySelector<HTMLButtonElement>(".talks__open")?.click();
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
		await vi.waitFor(() => expect(root.querySelector(".talks__words")?.textContent).toBe("B, please."));
		expect(root.querySelector(".talks .group-heading__count")).toBeNull();
	});

	const field = () => root.querySelector<HTMLTextAreaElement>(".talk textarea");
	const tapped = (talk: PushActivation["talk"], sessionId = "terminal-1"): PushActivation => ({
		hub: HUB.id,
		sessionId,
		talk,
	});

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

	it("puts an answer that didn't leave the alert into the field, before what is there, and sends it under its name", async () => {
		const kept = computer();
		dispose = startApp(root);
		await vi.waitFor(() => expect(kept.tap).toBeDefined());
		kept.notify?.("changed");
		await vi.waitFor(() => expect(root.querySelector(".talks__open")).not.toBeNull());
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
		await vi.waitFor(() => expect(root.querySelector(".talks__open")).not.toBeNull());
		root.querySelector<HTMLButtonElement>(".talks__open")?.click();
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
		expect(root.querySelector(".talks")).toBeNull();
	});
});
