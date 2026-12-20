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
	const state = { read: 0, notify: undefined as ((notice: string) => void) | undefined, messages };
	native.invoke.mockImplementation(async (command, args) => {
		const { channel, input } = (args ?? {}) as {
			channel?: { onmessage?: (notice: string) => void };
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
			case "hub_personal_watch":
				state.notify = (notice) => channel?.onmessage?.(notice);
				return 1;
			case "hub_personal_query": {
				const newest = messages[messages.length - 1];
				if (input?.query?.read === "timeline")
					return { result: { answer: { answer: "messages", with: { messages, more: false } } } };
				return {
					result: {
						answer: {
							answer: "recent",
							with: {
								organizationId: "org-1",
								items: [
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

	it("asks nothing of a computer that doesn't serve it", async () => {
		computer(false);
		dispose = startApp(root);
		await vi.waitFor(() => expect(root.querySelector('[data-session-id="terminal-1"]')).not.toBeNull());
		expect(native.invoke.mock.calls.filter(([command]) => command.startsWith("hub_personal"))).toEqual([]);
		expect(root.querySelector(".talks")).toBeNull();
	});
});
