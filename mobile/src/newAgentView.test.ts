import { beforeEach, describe, expect, it, vi } from "vitest";
import { answered, newOffer, newResult } from "../qa/newAgentFixture";
import { createNewAgentView, type NewAgentPorts } from "./newAgentView";
import { keepNew, NEW_DRAFT_KEY, readNew } from "./newAgent";
import { t } from "./i18n";

const settle = async () => {
	for (let i = 0; i < 40; i++) await Promise.resolve();
};
function setup(overrides: Partial<NewAgentPorts> = {}) {
	const root = document.body.appendChild(document.createElement("div"));
	const ports: NewAgentPorts = {
		storage: localStorage,
		computers: () => [
			{ id: "computer", label: "Laptop", reachable: true, offered: true },
		],
		refresh: async () => {},
		offer: async () => answered(newOffer),
		start: vi.fn(async () => answered(newResult)),
		status: vi.fn(async () =>
			answered({
				schemaVersion: 1 as const,
				receipt: null,
				place: null,
				conversation: null,
			}),
		),
		browse: vi.fn(),
		createFolder: vi.fn(),
		opened: vi.fn(),
		moveToLead: vi.fn(async () => {}),
		close: vi.fn(),
		changed: () => {
			root.replaceChildren(view.render());
		},
		...overrides,
	};
	const view = createNewAgentView(ports);
	root.replaceChildren(view.render());
	view.open();
	const input = () => root.querySelector<HTMLTextAreaElement>("textarea")!;
	const send = () => root.querySelector<HTMLButtonElement>(".chat__send")!;
	const write = (text: string) => {
		input().value = text;
		input().dispatchEvent(new Event("input"));
	};
	return { root, ports, input, send, write };
}

beforeEach(() => {
	localStorage.clear();
	document.body.replaceChildren();
});
describe("phone New", () => {
	it("requires a provider choice when the backend has no selected provider", async () => {
		const { root, write, send, ports } = setup({
			offer: async () => answered({ ...newOffer, defaults: {} }),
		});
		await settle();
		write("Choose explicitly");
		expect(send().disabled).toBe(true);
		root.querySelector<HTMLButtonElement>(".new-agent__run")?.click();
		const choose = (label: string) => {
			const row = [
				...root.querySelectorAll<HTMLButtonElement>(".new-agent__choice"),
			].find((node) => node.textContent?.startsWith(label));
			expect(row, label).toBeDefined();
			row?.click();
		};
		choose(t("new.provider"));
		choose("Codex");
		await settle();
		expect(readNew(localStorage)?.draft.providerId).toBe("codex");
		expect(send().disabled).toBe(false);
		send().click();
		await settle();
		expect(ports.start).toHaveBeenCalledWith(
			"computer",
			expect.objectContaining({ providerId: "codex" }),
		);
	});
	it("offers Name until a name is chosen and edits it without replacing the shared box", async () => {
		const { root, input, write, send, ports } = setup();
		await settle();
		write("Improve sign in");
		expect(root.querySelector(".new-agent__name")?.textContent).toBe(
			t("new.nameAction"),
		);
		const box = input();
		root.querySelector<HTMLButtonElement>(".new-agent__name")?.click();
		const field = root.querySelector<HTMLInputElement>(
			".new-agent__name-input",
		)!;
		expect(document.activeElement).toBe(field);
		expect(field.value).toBe("");
		field.value = "sign-in-review";
		field.dispatchEvent(new Event("input"));
		expect(root.querySelector(".new-agent__name-input")).toBe(field);
		expect(input()).toBe(box);
		field.blur();
		send().click();
		await settle();
		expect(ports.start).toHaveBeenCalledWith(
			"computer",
			expect.objectContaining({ name: "sign-in-review" }),
		);
	});
	it("requires an explicit edit and a missing status receipt before allowing changed settings", async () => {
		const refused = {
			hub_agent_spawn_version: 1 as const,
			error: {
				code: "agent_spawn_provider_preflight_failed",
				message: "Account at its limit",
				disposition: "terminal" as const,
			},
		};
		const { root, write, send, ports, input } = setup({
			start: vi.fn(async () => refused),
		});
		await settle();
		write("Keep this note");
		send().click();
		await settle();
		const attempt = readNew(localStorage)?.attempt;
		expect(input().readOnly).toBe(true);
		expect(root.textContent).toContain("Account at its limit");
		const edit = [
			...root.querySelectorAll<HTMLButtonElement>(".new-agent__choice"),
		].find((node) => node.textContent === t("new.changeSettings"));
		edit?.click();
		await settle();
		expect(ports.status).toHaveBeenCalledWith("computer", {
			schemaVersion: 1,
			idempotencyKey: attempt?.input.idempotencyKey,
			includeStart: true,
		});
		expect(readNew(localStorage)?.attempt).toBeUndefined();
		expect(readNew(localStorage)?.draft.note).toBe("Keep this note");
		expect(ports.start).toHaveBeenCalledOnce();
		expect(
			root.querySelector('[role="dialog"]')?.getAttribute("aria-label"),
		).toBe(t("new.run"));
		vi.mocked(ports.start).mockResolvedValue(answered(newResult));
		send().click();
		await settle();
		const next = vi.mocked(ports.start).mock.calls[1]?.[1];
		expect(next?.idempotencyKey).not.toBe(attempt?.input.idempotencyKey);
		expect(next?.note).toBe("Keep this note");
	});
	it.each(["transport", "deadline", "legacy"])(
		"keeps %s uncertainty across restart and a later terminal start response",
		async (cause) => {
			const terminal = {
				hub_agent_spawn_version: 1 as const,
				error: {
					code: "agent_spawn_request_invalid",
					message: "Refused",
					disposition: "terminal" as const,
				},
			};
			const first = setup({
				start: vi.fn(async () => {
					expect(readNew(localStorage)?.attempt?.uncertain).toBe(true);
					if (cause !== "deadline") throw new Error("lost response");
					return {
						...terminal,
						error: { ...terminal.error, disposition: "retry_same" as const },
					};
				}),
			});
			await settle();
			first.write("  Keep the exact request\n");
			first.send().click();
			await settle();
			const attempt = readNew(localStorage)?.attempt;
			expect(attempt?.uncertain).toBe(true);
			if (cause === "legacy") {
				const saved = readNew(localStorage)!;
				delete saved.attempt!.uncertain;
				keepNew(localStorage, saved);
			}
			const second = setup({ start: vi.fn(async () => terminal) });
			await settle();
			expect(second.ports.start).toHaveBeenCalledWith(
				"computer",
				attempt?.input,
			);
			expect(second.root.textContent).not.toContain(t("new.changeSettings"));
			expect(second.input().readOnly).toBe(true);
			expect(readNew(localStorage)?.attempt?.input).toEqual(attempt?.input);
		},
	);
	it("does not treat offer or status errors as a completed start after a lost response", async () => {
		const first = setup({
			start: vi.fn(async () => {
				throw new Error("lost response");
			}),
		});
		await settle();
		first.write("Keep me");
		first.send().click();
		await settle();
		const attempt = readNew(localStorage)?.attempt;
		const terminal = {
			hub_agent_spawn_version: 1 as const,
			error: {
				code: "backend_expectation_mismatch",
				message: "Unavailable",
				disposition: "terminal" as const,
			},
		};
		const second = setup({
			offer: async () => terminal,
			status: vi.fn(async () => terminal),
		});
		await settle();
		expect(second.ports.start).not.toHaveBeenCalled();
		expect(second.root.textContent).not.toContain(t("new.changeSettings"));
		expect(second.input().readOnly).toBe(true);
		expect(readNew(localStorage)?.attempt?.input).toEqual(attempt?.input);
	});
	it("keeps a failed receipt and its conversation when the person asks to change settings", async () => {
		const keptResult = {
			...newResult,
			receipt: {
				...newResult.receipt!,
				state: "prompt_delivery_uncertain",
				recovery: { kind: "do_not_replay_prompt" },
			},
		};
		const { root, write, send, ports, input } = setup({
			start: vi.fn(async () => ({
				hub_agent_spawn_version: 1 as const,
				error: {
					code: "agent_spawn_first_note_settlement_failed",
					message: "Start needs recovery",
					disposition: "terminal" as const,
				},
			})),
			status: vi.fn(async () => answered(keptResult)),
		});
		await settle();
		write("Keep this note");
		send().click();
		await settle();
		const key = readNew(localStorage)?.attempt?.input.idempotencyKey;
		[...root.querySelectorAll<HTMLButtonElement>(".new-agent__choice")]
			.find((node) => node.textContent === t("new.changeSettings"))
			?.click();
		await settle();
		expect(readNew(localStorage)?.attempt?.input.idempotencyKey).toBe(key);
		expect(readNew(localStorage)?.attempt?.result?.conversation).toEqual(
			newResult.conversation,
		);
		expect(input().readOnly).toBe(true);
		expect(ports.opened).not.toHaveBeenCalled();
		expect(ports.start).toHaveBeenCalledOnce();
	});
	it("keeps the New draft when the lead's draft cannot be saved", async () => {
		keepNew(localStorage, {
			version: 1,
			draft: {
				hubId: "computer",
				note: "Keep the original",
				place: { kind: "project", projectId: "demo-project" },
			},
		});
		const { root, ports } = setup({
			moveToLead: vi.fn(async () => {
				throw new Error("storage full");
			}),
		});
		await settle();
		root.querySelector<HTMLButtonElement>(".new-agent__lead")?.click();
		await settle();
		expect(readNew(localStorage)?.draft.note).toBe("Keep the original");
		expect(root.textContent).toContain(t("new.moveFailed"));
		expect(ports.start).not.toHaveBeenCalled();
	});
	it("reuses the message box and preserves its node while typing, with no paperclip", async () => {
		const { root, input, write, send, ports } = setup();
		await settle();
		const before = input();
		write("Improve the sign in");
		expect(input()).toBe(before);
		expect(root.querySelectorAll("textarea")).toHaveLength(1);
		expect(root.querySelector('input[type="file"]')).toBeNull();
		send().click();
		await settle();
		expect(ports.start).toHaveBeenCalledOnce();
		expect(ports.opened).toHaveBeenCalledWith("computer", newResult);
		expect(localStorage.getItem(NEW_DRAFT_KEY)).toBeNull();
	});
	it("freezes inputs across an unknown result and recovers the same attempt on restart", async () => {
		const first = setup({
			start: vi.fn(async () => {
				throw new Error("lost");
			}),
		});
		await settle();
		first.write("Exact note\nwith spacing  ");
		first.send().click();
		await settle();
		const attempt = readNew(localStorage)?.attempt;
		expect(first.input().readOnly).toBe(true);
		expect(attempt?.input.note).toBe("Exact note\nwith spacing  ");
		const second = setup({ status: vi.fn(async () => answered(newResult)) });
		await settle();
		expect(second.ports.status).toHaveBeenCalledWith("computer", {
			schemaVersion: 1,
			idempotencyKey: attempt?.input.idempotencyKey,
			includeStart: true,
		});
		expect(second.ports.start).not.toHaveBeenCalled();
		expect(second.ports.opened).toHaveBeenCalledWith("computer", newResult);
	});
	it("sends nothing if the attempt cannot be saved", async () => {
		const { write, send, ports, root } = setup({
			storage: {
				getItem: () => null,
				setItem: () => {
					throw new Error("full");
				},
			} as unknown as Storage,
		});
		await settle();
		write("Keep me");
		send().click();
		await settle();
		expect(ports.start).not.toHaveBeenCalled();
		expect(root.textContent).toContain(t("new.storageFailed"));
	});
	it("keeps an older computer's note and never calls start", async () => {
		const { root, write, send, ports } = setup({
			computers: () => [
				{ id: "computer", label: "Laptop", reachable: true, offered: false },
			],
		});
		await settle();
		write("Keep me");
		expect(root.textContent).toContain(t("new.updateBackend"));
		expect(
			root.querySelector<HTMLButtonElement>(".new-agent__run")?.hidden,
		).toBe(true);
		expect(send().disabled).toBe(true);
		expect(ports.start).not.toHaveBeenCalled();
		expect(readNew(localStorage)?.draft.note).toBe("Keep me");
	});
	it("moves a project note to its current lead without starting or sending", async () => {
		keepNew(localStorage, {
			version: 1,
			draft: {
				hubId: "computer",
				note: "Please check the footer",
				place: { kind: "project", projectId: "demo-project" },
			},
		});
		const { root, ports } = setup();
		await settle();
		root.querySelector<HTMLButtonElement>(".new-agent__lead")?.click();
		await settle();
		expect(ports.moveToLead).toHaveBeenCalledWith(
			"computer",
			"agent-lead",
			"Please check the footer",
		);
		expect(ports.start).not.toHaveBeenCalled();
	});
});
