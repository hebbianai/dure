import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { answered, newFailed, newOffer, newResult, newUncertain } from "../qa/newAgentFixture";
import { createNewAgentView, type NewAgentPorts } from "./newAgentView";
import { cloudTrouble } from "./newAgentCloud";
import { keepNew, NEW_DRAFT_KEY, type NewOffer, type NewResult, readNew } from "./newAgent";
import { DEFAULT_SETTINGS_PREFERENCES, saveSettingsPreferences } from "./settingsPreferences";
import { currentLanguage, t } from "./i18n";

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
		showQuestion: vi.fn(),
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
	return { root, ports, input, send, write, view };
}

beforeEach(() => {
	localStorage.clear();
	document.body.replaceChildren();
});
const runLine = (root: HTMLElement) =>
	root.querySelector<HTMLButtonElement>(".new-agent__run")!;
function choose(root: HTMLElement, label: string): void {
	const row = [
		...root.querySelectorAll<HTMLButtonElement>(".new-agent__choice"),
	].find((node) => node.textContent?.startsWith(label));
	expect(row, label).toBeDefined();
	row?.click();
}

/** The agent asks something in its own terminal before it takes the message. */
const asksInTerminal = "agent_spawn_prompt_unanswered";
function keepStart(result?: NewResult): void {
	const note = "Look at the cache";
	const place = { kind: "no_project" as const };
	keepNew(localStorage, {
		version: 1,
		draft: { hubId: "computer", note, place },
		attempt: {
			hubId: "computer",
			input: { schemaVersion: 1, idempotencyKey: "key", note, place },
			uncertain: true,
			result,
		},
	});
}

describe("phone New", () => {
	it.each([
		["does_not_ask", "Provider rules"],
		["unknown", "Provider rules"],
		[undefined, "Ask for approval"],
	] as const)("labels the permission choice with a %s answer", async (commandApproval, label) => {
		const offer = { ...newOffer, commandApproval, providers: [{ providerId: "goose", label: "Goose" }],
			defaults: { providerId: "goose", permissionOverride: "require_approvals" as const },
			permissions: ["require_approvals" as const] };
		const { root } = setup({ offer: async () => answered(offer) });
		await settle();
		runLine(root).click();
		expect(root.textContent).toContain(label);
		choose(root, t("new.permissions"));
		expect(root.textContent).toContain(label);
		expect(root.textContent?.includes("Goose runs commands without asking, unless you changed that in Goose."))
			.toBe(commandApproval === "does_not_ask");
		expect(root.textContent).not.toContain(t("new.permission.bypass_approvals"));
	});

	it.each([
		["asks", false, "Ask for approval", "Oh My Pi asks before it runs a command and shows its questions only in its terminal. Versions before 15.5 run commands without asking."],
		["asks", true, "Ask for approval", "Oh My Pi asks before it runs a command and shows its questions only in its terminal. Versions before 15.5 run commands without asking."],
		["does_not_ask", false, "Provider rules", "Oh My Pi runs commands without asking, unless you changed that in Oh My Pi."],
		[undefined, false, "Provider rules", "Oh My Pi runs commands without asking, unless you changed that in Oh My Pi."],
	] as const)("shows Oh My Pi when the computer says %s, with saved bypass %s", async (commandApproval, bypass, label, warning) => {
		const { root } = setup({ offer: async () => answered({
			...newOffer, commandApproval, commandApprovalInTerminal: commandApproval === "asks" || undefined,
			providers: [{ providerId: "oh-my-pi", label: "Oh My Pi" }],
			defaults: { providerId: "oh-my-pi", permissionOverride: bypass ? "bypass_approvals" : "require_approvals" },
			permissions: ["require_approvals", "bypass_approvals"],
		}) });
		await settle();
		runLine(root).click();
		expect(root.textContent).toContain(bypass ? t("new.permission.bypass_approvals") : label);
		choose(root, t("new.permissions"));
		expect(root.textContent).toContain(label);
		expect(root.textContent).toContain(warning);
	});

	it("names Oh My Pi's versions only for Oh My Pi", async () => {
		const { root } = setup({ offer: async () => answered({
			...newOffer, commandApproval: "asks", commandApprovalInTerminal: true,
			providers: [{ providerId: "later", label: "Later" }],
			defaults: { providerId: "later", permissionOverride: "require_approvals" },
			permissions: ["require_approvals"],
		}) });
		await settle();
		runLine(root).click();
		choose(root, t("new.permissions"));
		expect(root.textContent).toContain("Later asks before it runs a command and shows its questions only in its terminal.");
		expect(root.textContent).not.toContain("15.5");
	});

	it("shows a saved Cline bypass in the permissions row", async () => {
		const offer = { ...newOffer, providers: [{ providerId: "cline", label: "Cline" }],
			defaults: { providerId: "cline", permissionOverride: "bypass_approvals" as const },
			permissions: ["require_approvals" as const, "bypass_approvals" as const] };
		const { root } = setup({ offer: async () => answered(offer) });
		await settle();
		runLine(root).click();
		expect(root.textContent).toContain(t("new.permission.bypass_approvals"));
	});

	it("does not inherit a saved bypass when the selected mode is no longer offered", async () => {
		keepNew(localStorage, {
			version: 1,
			draft: {
				hubId: "computer", note: "Read the tests", place: { kind: "no_project" },
				providerId: "opencode", permissionOverride: "auto_edit",
			},
		});
		const { root } = setup({
			offer: async () => answered({
				...newOffer,
				commandApproval: "does_not_ask",
				defaults: { providerId: "opencode", permissionOverride: "bypass_approvals" },
				permissions: ["require_approvals", "bypass_approvals"],
			}),
		});
		await settle();
		expect(readNew(localStorage)?.draft.permissionOverride).toBe("require_approvals");
		runLine(root).click();
		expect(root.textContent).toContain("Provider rules");
	});

	it("puts the caret in the note field as it opens", async () => {
		const { input } = setup();
		expect(document.activeElement).toBe(input());
		await settle();
		expect(document.activeElement).toBe(input());
	});
	it("keeps only the note and Send in the field, with who and how on lines above it", async () => {
		const { root } = setup();
		await settle();
		const field = root.querySelector(".chat__field")!;
		expect([...field.children].map((node) => node.className)).toEqual([
			"chat__input",
			"chat__send",
		]);
		expect(field.contains(runLine(root))).toBe(false);
		expect(field.contains(root.querySelector(".new-agent__to"))).toBe(false);
	});
	it("reads once when everything follows the computer's defaults, then names only what differs", async () => {
		const { root } = setup();
		await settle();
		expect(runLine(root).textContent).toBe(
			`Laptop · ${t("new.defaultSettings")}`,
		);
		expect(root.textContent).not.toContain(t("new.inherited"));
		runLine(root).click();
		expect(
			root.querySelector('[role="dialog"]')?.getAttribute("aria-label"),
		).toBe(t("new.run"));
		choose(root, t("new.model"));
		choose(root, "Sonnet");
		await settle();
		expect(runLine(root).textContent).toBe("Laptop · Sonnet");
	});
	it("preselects the first offered provider when the computer names none, so Send works", async () => {
		const { root, write, send, ports } = setup({
			offer: async () => answered({ ...newOffer, defaults: {} }),
		});
		await settle();
		expect(runLine(root).textContent).toBe("Laptop · Claude Code");
		expect(root.textContent).not.toContain(t("new.chooseProvider"));
		write("Start right away");
		expect(send().disabled).toBe(false);
		send().click();
		await settle();
		expect(ports.start).toHaveBeenCalledWith(
			"computer",
			expect.objectContaining({ providerId: "claude" }),
		);
	});
	it("preselects the provider New last used on that computer", async () => {
		const first = setup();
		await settle();
		runLine(first.root).click();
		choose(first.root, t("new.provider"));
		choose(first.root, "Codex");
		await settle();
		expect(runLine(first.root).textContent).toBe("Laptop · Codex");
		first.write("First start");
		first.send().click();
		await settle();
		expect(first.ports.start).toHaveBeenCalledWith(
			"computer",
			expect.objectContaining({ providerId: "codex" }),
		);
		document.body.replaceChildren();
		const second = setup();
		await settle();
		expect(readNew(localStorage)?.draft.providerId).toBe("codex");
		expect(runLine(second.root).textContent).toBe("Laptop · Codex");
		second.write("Second start");
		second.send().click();
		await settle();
		expect(second.ports.start).toHaveBeenCalledWith(
			"computer",
			expect.objectContaining({ providerId: "codex" }),
		);
	});
	it("makes the run line the action when the computer offers no provider", async () => {
		const { root, write, send, ports } = setup({
			offer: async () =>
				answered({ ...newOffer, providers: [], defaults: {} }),
		});
		await settle();
		write("Nothing to run on");
		const line = runLine(root);
		expect(line.textContent).toBe(`Laptop · ${t("new.chooseProvider")}`);
		expect(line.classList.contains("new-agent__run--action")).toBe(true);
		expect(root.textContent?.split(t("new.chooseProvider"))).toHaveLength(2);
		expect(send().disabled).toBe(true);
		line.click();
		expect(
			root.querySelector('[role="dialog"]')?.getAttribute("aria-label"),
		).toBe(t("new.run"));
		expect(ports.start).not.toHaveBeenCalled();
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
	it.each([
		["agent_spawn_provider_preflight_failed", "provider_executable_unavailable", "programMissingThere"],
		["agent_spawn_provider_unavailable", "provider_executable_not_executable", "programBlockedThere"],
		["agent_spawn_provider_preflight_failed", "launch_plan_missing", "terminalUseChatThere"],
		["agent_spawn_provider_preflight_failed", "future_check", "general"],
		["agent_spawn_provider_preflight_failed", null, "general"],
	])("keeps %s / %s in the details of a refused start", async (code, reasonCode, key) => {
		const { root, write, send } = setup({
			start: vi.fn(async () => ({
				hub_agent_spawn_version: 1 as const,
				error: { code, message: `refused: ${reasonCode}`, details: { reasonCode }, disposition: "retry_same" as const },
			})),
		});
		await settle();
		write("Review this");
		send().click();
		await settle();
		const message = t(`agents.startFailure.${key}`, { host: "Laptop" });
		expect(root.textContent).toContain(message);
		expect(root.querySelector("details pre")?.textContent).toBe(reasonCode ? `${code}\n${reasonCode}` : code);
		expect(root.querySelector("details")?.open).toBe(false);
		expect(root.textContent).not.toContain("refused:");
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
	it("gives the draft back once the agent was removed before it started", async () => {
		const first = setup({
			start: vi.fn(async () => {
				throw new Error("lost");
			}),
		});
		await settle();
		first.write("Keep this note");
		first.send().click();
		await settle();
		expect(readNew(localStorage)?.attempt).toBeDefined();
		const second = setup({
			status: vi.fn(async () =>
				answered({
					...newResult,
					receipt: {
						...newResult.receipt!,
						state: "failed",
						terminalCode: "agent_spawn_discarded",
					},
				}),
			),
		});
		await settle();
		expect(second.ports.start).not.toHaveBeenCalled();
		expect(readNew(localStorage)?.attempt).toBeUndefined();
		expect(second.input().readOnly).toBe(false);
		expect(second.input().value).toBe("Keep this note");
		expect(second.root.textContent).toContain(t("new.notStarted"));
	});
	it("says a failed step in words, with its code only in the details", async () => {
		const { root, write, send } = setup({
			start: vi.fn(async () =>
				answered(newFailed("structured_launch", "some_code", "the evidence")),
			),
		});
		await settle();
		write("Look at the cache");
		send().click();
		await settle();
		const said = t("agents.startFailure.chatThere", {
			provider: "Claude Code",
			host: "Laptop",
		});
		expect(
			[...root.querySelectorAll(".new-agent__feedback p")].map((p) => p.textContent),
		).toEqual([said, t("new.runBlocked")]);
		expect(root.querySelector(".new-agent__details pre")?.textContent).toBe(
			"structured_launch\nsome_code\nthe evidence",
		);
	});
	it("shows the folder question, and goes on by itself once it is answered", async () => {
		const waits = newFailed("structured_launch", "agent_spawn_waiting_for_folder_trust");
		const { root, write, send, ports } = setup({
			start: vi.fn(async () => answered(waits)),
			status: vi.fn(async () => answered(waits)),
		});
		await settle();
		write("Look at the cache");
		vi.useFakeTimers();
		try {
			send().click();
			await settle();
			const actions = () =>
				[...root.querySelectorAll<HTMLButtonElement>(".new-agent__feedback button")];
			expect(actions().map((node) => node.textContent)).toEqual([t("new.showQuestion")]);
			actions()[0]?.click();
			expect(ports.showQuestion).toHaveBeenCalledWith("computer", "operation-demo");

			await vi.advanceTimersByTimeAsync(4_000);
			expect(ports.status).toHaveBeenCalledTimes(2);
			expect(root.textContent).toContain(t("new.folderWaiting"));
			// The computer starts it: New waits for the end, and can be asked too.
			const applying = { ...waits, receipt: { ...waits.receipt!, state: "applying" } };
			vi.mocked(ports.status).mockResolvedValue(answered(applying));
			await vi.advanceTimersByTimeAsync(4_000);
			expect(root.textContent).toContain(t("new.pending"));
			expect(actions().map((node) => node.textContent)).toEqual([t("new.checkAgain")]);
			vi.mocked(ports.status).mockResolvedValue(answered(newResult));
			await vi.advanceTimersByTimeAsync(2_000);
			await settle();
			expect(ports.opened).toHaveBeenCalledWith("computer", newResult);
			expect(ports.start).toHaveBeenCalledOnce();

			const read = vi.mocked(ports.status).mock.calls.length;
			await vi.advanceTimersByTimeAsync(10_000);
			expect(ports.status).toHaveBeenCalledTimes(read);
		} finally {
			vi.useRealTimers();
		}
	});
	it("shows the question again when the start waits once more", async () => {
		const waits = newFailed("structured_launch", "agent_spawn_waiting_for_folder_trust");
		const { root, write, send, ports } = setup({ start: vi.fn(async () => answered(waits)) });
		await settle();
		write("Look at the cache");
		vi.useFakeTimers();
		try {
			send().click();
			await settle();
			const applying = { ...waits, receipt: { ...waits.receipt!, state: "applying" } };
			vi.mocked(ports.status).mockResolvedValue(answered(applying));
			await vi.advanceTimersByTimeAsync(2_000);
			expect(root.textContent).toContain(t("new.pending"));
			vi.mocked(ports.status).mockResolvedValue(answered(waits));
			await vi.advanceTimersByTimeAsync(2_000);
			expect(root.textContent).toContain(t("new.showQuestion"));
		} finally {
			vi.useRealTimers();
		}
	});
	it("says how a start ended that went on while it was asked again", async () => {
		const waits = newFailed("structured_launch", "agent_spawn_waiting_for_folder_trust");
		const applying = { ...waits, receipt: { ...waits.receipt!, state: "applying" } };
		const conflict = {
			hub_agent_spawn_version: 1 as const,
			error: {
				code: "agent_spawn_revision_conflict",
				message: "agent_spawn_revision_conflict",
				disposition: "terminal" as const,
			},
		};
		keepNew(localStorage, {
			version: 1,
			draft: { hubId: "computer", note: "Look at the cache", place: { kind: "no_project" } },
			attempt: {
				hubId: "computer",
				input: { schemaVersion: 1, idempotencyKey: "key", note: "Look at the cache", place: { kind: "no_project" } },
				uncertain: true,
				result: waits,
			},
		});
		let reads = 0;
		const { root } = setup({
			start: vi.fn(async () => conflict),
			// Read by New as it opens, then before and after it asks again.
			status: vi.fn(async () =>
				answered(++reads < 3 ? applying : newFailed("structured_launch", "some_code")),
			),
		});
		await settle();
		expect(root.textContent).toContain(t("new.runBlocked"));
		expect(root.textContent).not.toContain("agent_spawn_revision_conflict");
	});
	it("is free for the next agent once the start left in it runs", async () => {
		const waits = newFailed("structured_launch", "agent_spawn_waiting_for_folder_trust");
		const { root, write, send, ports, input, view } = setup({
			start: vi.fn(async () => answered(waits)),
			status: vi.fn(async () => answered(waits)),
		});
		await settle();
		write("Look at the cache");
		send().click();
		await settle();
		view.release();
		view.open();
		await settle();
		expect(root.textContent).toContain(t("new.folderWaiting"));
		expect(input().readOnly).toBe(true);

		view.release();
		vi.mocked(ports.status).mockResolvedValue(answered(newResult));
		view.open();
		await settle();
		expect(ports.opened).not.toHaveBeenCalled();
		expect(readNew(localStorage)?.attempt).toBeUndefined();
		expect(root.textContent).not.toContain(t("new.folderWaiting"));
		expect(input().value).toBe("");
		expect(input().readOnly).toBe(false);
	});
	it("sends the person to their computer for a server's folder question", async () => {
		const waits = newFailed("structured_launch", "agent_spawn_waiting_for_folder_trust");
		const { root, write, send } = setup({
			computers: () => [
				{ id: "computer", label: "build-box", server: true, reachable: true, offered: true },
			],
			start: vi.fn(async () => answered(waits)),
		});
		await settle();
		write("Look at the cache");
		send().click();
		await settle();
		const feedback = root.querySelector(".new-agent__feedback")!;
		expect(feedback.querySelector("p")?.textContent).toBe(
			t("new.folderWaitingServer", { server: "build-box" }),
		);
		expect([...feedback.querySelectorAll("button")].map((node) => node.textContent)).toEqual([
			t("new.checkAgain"),
		]);
	});
	it("stops asking after a waiting start once New is left", async () => {
		const waits = newFailed("structured_launch", "agent_spawn_waiting_for_folder_trust");
		const { root, write, send, ports } = setup({ start: vi.fn(async () => answered(waits)) });
		await settle();
		write("Look at the cache");
		vi.useFakeTimers();
		try {
			send().click();
			await settle();
			root.replaceChildren();
			await vi.advanceTimersByTimeAsync(10_000);
			expect(ports.status).not.toHaveBeenCalled();
		} finally {
			vi.useRealTimers();
		}
	});
	describe("a start whose agent first asks something in its terminal", () => {
		const free = ({ input, ports }: ReturnType<typeof setup>) => {
			expect(localStorage.getItem(NEW_DRAFT_KEY)).toBeNull();
			expect(input().value).toBe("");
			expect(input().readOnly).toBe(false);
			expect(ports.opened).toHaveBeenCalledOnce();
		};
		const sent = async (overrides: Partial<NewAgentPorts>) => {
			const shown = setup(overrides);
			await settle();
			shown.write("Look at the cache");
			vi.useFakeTimers();
			shown.send().click();
			await settle();
			return shown;
		};
		afterEach(() => {
			vi.useRealTimers();
		});

		it("opens the conversation that holds the message, and is empty again", async () => {
			const asks = newUncertain(asksInTerminal);
			const shown = await sent({ start: vi.fn(async () => answered(asks)) });
			expect(shown.ports.opened).toHaveBeenCalledWith("computer", asks);
			free(shown);
			expect(shown.ports.start).toHaveBeenCalledOnce();
		});
		it.each([
			["without an answer", undefined],
			["with the answer an earlier version kept", newUncertain(asksInTerminal)],
		])("lets go of a start kept %s", async (_name, result) => {
			keepStart(result);
			const asks = newUncertain(asksInTerminal);
			const shown = setup({ status: vi.fn(async () => answered(asks)) });
			await settle();
			expect(shown.ports.opened).toHaveBeenCalledWith("computer", asks);
			free(shown);
			expect(shown.ports.start).not.toHaveBeenCalled();
		});
		it("keeps why Dure chose the account when a later status read doesn't say it", async () => {
			const asks = newUncertain(asksInTerminal);
			const accountNotice = { reason: "first", name: "Home", leftPercent: 43 };
			keepStart({ ...asks, accountNotice });
			const shown = setup({ status: vi.fn(async () => answered(asks)) });
			await settle();
			expect(shown.ports.opened).toHaveBeenCalledWith("computer", { ...asks, accountNotice });
		});
		it("lets go when a refused start turns out to have one", async () => {
			const asks = newUncertain(asksInTerminal);
			const shown = await sent({
				start: vi.fn(async () => ({
					hub_agent_spawn_version: 1 as const,
					error: {
						code: "agent_spawn_first_note_settlement_failed",
						message: "Start needs recovery",
						disposition: "terminal" as const,
					},
				})),
				status: vi.fn(async () => answered(asks)),
			});
			choose(shown.root, t("new.changeSettings"));
			await settle();
			expect(shown.root.textContent).not.toContain("Start needs recovery");
			expect(shown.ports.opened).toHaveBeenCalledWith("computer", asks);
			free(shown);
			expect(shown.ports.start).toHaveBeenCalledOnce();
		});
		it.each([
			["its reason", () => newUncertain(asksInTerminal)],
			["that the agent took it", () => newResult],
		])("waits while the message is being given, then goes on by itself with %s", async (_name, outcome) => {
			const giving = newUncertain(null);
			const shown = await sent({
				start: vi.fn(async () => answered(giving)),
				status: vi.fn(async () => answered(giving)),
			});
			await vi.advanceTimersByTimeAsync(4_000);
			expect(shown.ports.status).toHaveBeenCalledTimes(2);
			expect(shown.root.textContent).toContain(t("new.pending"));
			expect(shown.input().readOnly).toBe(true);
			expect(shown.input().value).toBe("Look at the cache");
			expect(shown.ports.opened).not.toHaveBeenCalled();
			vi.mocked(shown.ports.status).mockResolvedValue(answered(outcome()));
			await vi.advanceTimersByTimeAsync(2_000);
			await settle();
			free(shown);
			expect(shown.ports.start).toHaveBeenCalledOnce();
		});
		it("does not wait for good on a delivery that never records an outcome", async () => {
			const giving = newUncertain(null);
			const shown = await sent({
				start: vi.fn(async () => answered(giving)),
				status: vi.fn(async () => answered(giving)),
			});
			await vi.advanceTimersByTimeAsync(9 * 60_000);
			expect(shown.ports.opened).not.toHaveBeenCalled();
			await vi.advanceTimersByTimeAsync(61_000);
			await settle();
			free(shown);
			expect(shown.ports.start).toHaveBeenCalledOnce();
		});
		it("keeps the words when the delivery ends with nothing sent", async () => {
			const giving = newUncertain(null);
			const shown = await sent({
				start: vi.fn(async () => answered(giving)),
				status: vi.fn(async () => answered(giving)),
			});
			const unsent = { ...newFailed("prompt_delivery", "some_code"), conversation: newResult.conversation };
			vi.mocked(shown.ports.status).mockResolvedValue(answered(unsent));
			await vi.advanceTimersByTimeAsync(2_000);
			await settle();
			expect(shown.root.textContent).toContain(t("new.runBlocked"));
			expect(shown.input().value).toBe("Look at the cache");
			expect(readNew(localStorage)?.attempt?.result).toEqual(unsent);
			const read = vi.mocked(shown.ports.status).mock.calls.length;
			await vi.advanceTimersByTimeAsync(10_000);
			expect(shown.ports.status).toHaveBeenCalledTimes(read);
			expect(shown.ports.opened).not.toHaveBeenCalled();
			expect(shown.ports.start).toHaveBeenCalledOnce();
		});
		it("keeps the words when no conversation holds the message", async () => {
			const unheld = newUncertain(asksInTerminal, { conversation: null });
			const shown = await sent({
				start: vi.fn(async () => answered(unheld)),
				status: vi.fn(async () => answered(unheld)),
			});
			expect(shown.root.textContent).toContain(t("new.runBlocked"));
			choose(shown.root, t("new.checkAgain"));
			await settle();
			expect(shown.root.textContent).toContain(t("new.runBlocked"));
			expect(shown.input().value).toBe("Look at the cache");
			expect(shown.input().readOnly).toBe(true);
			expect(readNew(localStorage)?.draft.note).toBe("Look at the cache");
			expect(shown.ports.opened).not.toHaveBeenCalled();
			expect(shown.ports.start).toHaveBeenCalledOnce();
		});
		it("is free for the next agent once a start that waited for its folder got there", async () => {
			keepStart(newFailed("runtime_launch", "agent_spawn_waiting_for_folder_trust"));
			const shown = setup({ status: vi.fn(async () => answered(newUncertain(asksInTerminal))) });
			await settle();
			expect(readNew(localStorage)?.attempt).toBeUndefined();
			expect(shown.input().value).toBe("");
			expect(shown.input().readOnly).toBe(false);
			expect(shown.ports.start).not.toHaveBeenCalled();
		});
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
			{ name: "website-lead", label: "Laptop" },
		);
		expect(ports.start).not.toHaveBeenCalled();
	});

	it("orders At limit before sign-in expiry in the New Agent account picker and omits dates beyond a week or when signed out", async () => {
		const now = Date.now();
		const dayMs = 24 * 60 * 60 * 1000;
		const inOneDay = now + dayMs;
		const inThreeDays = now + 3 * dayMs;
		const inTenDays = now + 10 * dayMs;
		const threeDayDate = new Intl.DateTimeFormat(currentLanguage(), {
			month: "long",
			day: "numeric",
		}).format(new Date(inThreeDays));
		const offerWithExpiry = {
			...newOffer,
			accounts: [
				{
					label: "Work",
					executionProfile: {
						kind: "credential_reference" as const,
						reference_id: "demo-work",
					},
					availability: "limit_reached",
					usage: "100%",
					loginExpiresAtMs: inOneDay,
				},
				{
					label: "Research",
					executionProfile: {
						kind: "credential_reference" as const,
						reference_id: "demo-research",
					},
					availability: "unknown",
					usage: "40%",
					loginExpiresAtMs: inThreeDays,
				},
				{
					label: "Fresh",
					executionProfile: {
						kind: "credential_reference" as const,
						reference_id: "demo-fresh",
					},
					availability: "unknown",
					usage: "12%",
					loginExpiresAtMs: inTenDays,
				},
				{
					label: "Spare",
					executionProfile: {
						kind: "credential_reference" as const,
						reference_id: "demo-spare",
					},
					availability: "signed_out",
					usage: "0%",
					loginExpiresAtMs: inOneDay,
				},
			],
		};
		const { root } = setup({ offer: async () => answered(offerWithExpiry) });
		await settle();
		runLine(root).click();
		choose(root, t("new.account"));
		const labels = [
			...root.querySelectorAll<HTMLButtonElement>(".new-agent__choice"),
		].map((node) => node.textContent);
		expect(labels).toContain(
			`Work · 100% · ${t("new.account.limit_reached")} · ${t("agents.status.signInEndsTomorrow")}`,
		);
		expect(labels).toContain(
			`Research · 40% · ${t("agents.status.signInEnds", { date: threeDayDate })}`,
		);
		expect(labels).toContain("Fresh · 12%");
		expect(labels).toContain(`Spare · ${t("new.account.signed_out")}`);
	});
});

describe("New where the project's tasks use a cloud when possible (#4429)", () => {
	const offered = {
		...newOffer,
		cloudProjects: ["demo-project"],
		defaults: { providerId: "codex", model: "opus" },
	};
	const project = { kind: "project" as const, projectId: "demo-project" };
	const cloudResult = (state: string, code?: string): NewResult => ({
		...newFailed("structured_prompt_delivery", code ?? "cloud_turn_failed"),
		conversation: { conversation: "conversation-demo", seq: 1 },
		receipt: {
			...newFailed("structured_prompt_delivery", code ?? "cloud_turn_failed").receipt!,
			state,
			plan: {
				agentId: "agent-demo",
				request: { agentName: "tidy", providerId: "codex", worktree: { kind: "cloud" } },
			},
		},
	});
	async function shown(overrides: Partial<NewAgentPorts> = {}, draft = {}) {
		keepNew(localStorage, { version: 1, draft: { hubId: "computer", note: "Tidy up", place: project, ...draft } });
		const view = setup({
			computers: () => [
				{ id: "other", label: "Studio", reachable: true, offered: true },
				{ id: "computer", label: "Laptop", reachable: true, offered: true },
			],
			offer: async () => answered(offered),
			...overrides,
		});
		await settle();
		return view;
	}
	const input = ({ ports }: { ports: NewAgentPorts }) => vi.mocked(ports.start).mock.lastCall?.[1];
	const openPlaces = (root: HTMLElement) => {
		runLine(root).click();
		choose(root, t("new.computer"));
	};

	it("names the cloud before Send and lets the computer decide", async () => {
		const view = await shown();
		expect(runLine(view.root).textContent).toBe("Laptop · Codex Cloud if possible");
		openPlaces(view.root);
		const rows = [...view.root.querySelectorAll(".new-agent-sheet .new-agent__choice")];
		expect(rows.map((row) => row.textContent)).toEqual([
			"Studio", "Codex Cloud if possibleOtherwise Laptop", "Laptop",
		]);
		view.send().click();
		await settle();
		expect(input(view)?.cloudIfChosen).toBe(true);
	});

	it("keeps one task on the computer without emptying the rest", async () => {
		const view = await shown({}, { name: "Tidier" });
		openPlaces(view.root);
		choose(view.root, "Laptop");
		await settle();
		expect(readNew(localStorage)?.draft).toMatchObject({ here: true, place: project, name: "Tidier" });
		expect(view.root.textContent).not.toContain("Codex Cloud");
		view.send().click();
		await settle();
		expect(input(view)).not.toHaveProperty("cloudIfChosen");
		expect(input(view)).not.toHaveProperty("here");
	});

	it("says why a picked model keeps the task on the computer", async () => {
		const view = await shown({}, { model: "opus", effort: "high" });
		expect(runLine(view.root).textContent).not.toContain("Codex Cloud");
		openPlaces(view.root);
		const cloud = view.root.querySelector<HTMLButtonElement>(".new-agent__choice--two")!;
		expect(cloud.disabled).toBe(true);
		expect(cloud.textContent).toContain("Codex Cloud can't use the model and effort you picked.");
		view.send().click();
		await settle();
		expect(input(view)).not.toHaveProperty("cloudIfChosen");
	});

	it.each([
		["where nobody chose it", { offer: async () => answered({ ...offered, cloudProjects: undefined }) }, {}],
		["for another project", {}, { place: { kind: "project", projectId: "demo-notes" } }],
		["for a provider whose cloud this phone doesn't know", {}, { providerId: "gemini" }],
	])("shows nothing new %s", async (_name, ports, draft) => {
		const view = await shown(ports, draft);
		openPlaces(view.root);
		expect(view.root.querySelector(".new-agent__choice--two")).toBeNull();
		expect(view.root.textContent).not.toContain("if possible");
	});

	it.each(["en", "ko"] as const)("localizes a fixed login refusal in %s using the offered account label", async (language) => {
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
		const error = { code: "cloud_task_limit", disposition: "terminal" as const,
			message: "Logins with room include demo-personal.", details: { alternative: "demo-personal" } };
		const start = vi.fn(async () => ({ hub_agent_spawn_version: 1 as const, error }));
		const view = await shown({ start }, { executionProfile: newOffer.accounts[0].executionProfile });
		view.send().click();
		await settle();
		expect(view.root.textContent).toContain(t("work.cloud.taskLimit"));
		expect(view.root.textContent).toContain("Personal");
		expect(view.root.textContent).not.toContain("demo-personal");
		expect(view.root.textContent).not.toContain(error.message);
		expect(start).toHaveBeenCalledOnce();
	});

	it.each([
		["with an account name", { kind: "cloud" as const, account: "Work" }, "Codex Cloud can't take more tasks from account “Work” right now."],
		["without an account name", undefined, "Codex Cloud can't take more tasks from its account right now."],
	])("explains a task limit %s without asking the person to set up the cloud", async (_label, placeNotice, expected) => {
		const refused = { ...cloudResult("retry_required", "cloud_task_limit"), cloudRefused: "cloud_task_limit", placeNotice };
		const start = vi.fn(async () => answered<NewResult>(refused));
		const view = await shown({ start });
		view.send().click();
		await settle();
		expect(view.root.textContent).toContain(expected);
		expect(view.root.textContent).not.toContain("isn't set up");
		expect(start).toHaveBeenCalledOnce();
	});

	it.each([
		["en", "Codex Cloud didn't start this task. Codex said: “<b>Not today</b>”"],
		["ko", "Codex Cloud에서 이 작업을 시작하지 못했습니다. Codex가 보낸 메시지: “<b>Not today</b>”"],
	] as const)("quotes an unknown refusal as text in %s", async (language, expected) => {
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
		const code = "cloud_start_refused";
		const result = cloudResult("retry_required", code);
		const refused = { ...result, cloudRefused: code, receipt: { ...result.receipt!,
			recovery: { ...result.receipt!.recovery!, error_detail: "<b>Not today</b>" } } };
		const view = await shown({ start: async () => answered<NewResult>(refused) });
		view.send().click();
		await settle();
		expect(view.root.textContent).toContain(expected);
		expect(view.root.querySelector("b")).toBeNull();
		expect(view.root.textContent).toContain(t("new.changeSettings"));
	});

	it("quotes the start of a long refusal and keeps the whole line in the details", async () => {
		const code = "cloud_start_refused";
		const result = cloudResult("retry_required", code);
		const line = "🙂".repeat(201);
		const refusal = (error_detail: string) => ({ ...result, cloudRefused: code, receipt: { ...result.receipt!,
			recovery: { ...result.receipt!.recovery!, error_detail } } });
		expect(cloudTrouble(refusal("🙂".repeat(200)))!.next).toContain(`“${"🙂".repeat(200)}”`);
		const long = cloudTrouble(refusal(line))!;
		expect(long.next).toContain(`“${"🙂".repeat(199)}…”`);
		expect(long.details).toContain(line);
	});

	it("offers the computer once the cloud surely has nothing of the task", async () => {
		const refused = {
			...cloudResult("retry_required", "cloud_usage_limit"),
			cloudRefused: "cloud_usage_limit",
			placeNotice: { kind: "cloud", account: "Work" },
		};
		const start = vi.fn(async () => answered<NewResult>(refused));
		const view = await shown({ start, status: vi.fn(async () => answered<NewResult>({ ...refused, placeNotice: undefined })) });
		view.send().click();
		await settle();
		expect(view.root.textContent).toContain("Codex Cloud refused the task, because account “Work” reached its limit.");
		expect(view.root.textContent).not.toContain(t("new.checkAgain"));
		const key = readNew(localStorage)?.attempt?.input.idempotencyKey;
		choose(view.root, t("new.changeSettings"));
		await settle();
		expect(start).toHaveBeenCalledOnce();
		expect(runLine(view.root).textContent).not.toContain("Codex Cloud");
		start.mockResolvedValueOnce(answered(newResult));
		view.send().click();
		await settle();
		expect(input(view)).toMatchObject({ note: "Tidy up", insteadOf: key });
		expect(input(view)?.idempotencyKey).not.toBe(key);
		expect(input(view)).not.toHaveProperty("cloudIfChosen");
	});

	it("goes on with a start that somebody sent again meanwhile", async () => {
		const refused = { ...cloudResult("retry_required", "cloud_usage_limit"), cloudRefused: "cloud_usage_limit" };
		const view = await shown({ start: vi.fn(async () => answered<NewResult>(refused)), status: vi.fn(async () => answered(newResult)) });
		view.send().click();
		await settle();
		choose(view.root, t("new.changeSettings"));
		await settle();
		expect(view.ports.opened).toHaveBeenCalledOnce();
		expect(readNew(localStorage)?.draft.insteadOf).toBeUndefined();
	});

	it("starts nothing again while the task may be in the cloud", async () => {
		const unproven = cloudResult("retry_required");
		const view = await shown({ start: vi.fn(async () => answered(unproven)), status: vi.fn(async () => answered(unproven)) });
		view.send().click();
		await settle();
		expect(view.root.textContent).toContain("Check there before you start it again.");
		expect(view.root.textContent).not.toContain(t("new.changeSettings"));
		choose(view.root, t("new.checkAgain"));
		await settle();
		expect(view.ports.start).toHaveBeenCalledOnce();
		// The way out sends nothing: it empties the note for another one.
		choose(view.root, t("new.cloud.newNote"));
		await settle();
		expect(view.input().value).toBe("");
		expect(view.input().readOnly).toBe(false);
		expect(readNew(localStorage)?.attempt).toBeUndefined();
		expect(view.ports.start).toHaveBeenCalledOnce();
	});

	it("doesn't start here once the computer lost the proof", async () => {
		const unproven = { code: "agent_spawn_cloud_unproven", message: "raw", disposition: "terminal" as const };
		const view = await shown(
			{ start: vi.fn(async () => ({ hub_agent_spawn_version: 1 as const, error: unproven })) },
			{ here: true, insteadOf: "refused-key" },
		);
		view.send().click();
		await settle();
		expect(view.root.textContent).toContain(t("new.cloud.sentAgain"));
		expect(view.root.textContent).not.toContain(t("new.changeSettings"));
		choose(view.root, t("new.cloud.newNote"));
		await settle();
		expect(readNew(localStorage)?.draft).toEqual({ hubId: "computer", note: "Tidy up", place: project });
	});

	it("keeps the words where no conversation holds them", async () => {
		const lost = { ...cloudResult("retry_required"), conversation: null };
		const view = await shown({ start: vi.fn(async () => answered<NewResult>(lost)) });
		view.send().click();
		await settle();
		choose(view.root, t("new.cloud.newNote"));
		await settle();
		expect(view.input().value).toBe("Tidy up");
		expect(readNew(localStorage)?.attempt).toBeUndefined();
	});

	it("forgets the refused start on another computer", async () => {
		const view = await shown({}, { here: true, insteadOf: "refused-key" });
		openPlaces(view.root);
		choose(view.root, "Studio");
		await settle();
		const draft = readNew(localStorage)?.draft;
		expect(draft?.hubId).toBe("other");
		expect(draft).not.toHaveProperty("insteadOf");
		expect(draft).not.toHaveProperty("here");
	});

	it("doesn't name another provider's cloud before its computer did", async () => {
		const offer = vi.fn(async (_hub: string, asked: { providerId?: string }) => {
			if (asked.providerId === "claude") throw new Error("offline");
			return answered(offered);
		});
		const view = await shown({ offer });
		runLine(view.root).click();
		choose(view.root, t("new.provider"));
		choose(view.root, "Claude Code");
		await settle();
		expect(runLine(view.root).textContent).not.toContain("Claude Cloud");
	});

	it("names the missing step where the cloud was never asked", async () => {
		const refused = { ...cloudResult("retry_required", "cloud_sign_in"), cloudRefused: "cloud_sign_in" };
		const view = await shown({ start: vi.fn(async () => answered<NewResult>(refused)) });
		view.send().click();
		await settle();
		expect(view.root.textContent).toContain("Codex Cloud isn't set up for this project yet. Sign in to Codex");
		expect(view.root.textContent).not.toContain("refused the task");
	});
});

it("hides a shutdown provider and its default from an older computer", async () => {
	const { root } = setup({
		offer: async () => answered({
			...newOffer,
			defaults: { providerId: "codebuff" },
			providers: [{ providerId: "codebuff", label: "Codebuff" }, ...newOffer.providers],
		}),
	});
	await settle();
	expect(runLine(root).textContent).toBe("Laptop · Claude Code");
	runLine(root).click();
	choose(root, t("new.provider"));
	expect(root.textContent).not.toContain("Codebuff");
	expect(root.textContent).toContain("Codex");
});

it("checks a saved start after shutdown without replaying it on an older computer", async () => {
	keepStart();
	const saved = readNew(localStorage)!;
	saved.attempt!.input.providerId = "codebuff";
	keepNew(localStorage, saved);
	const { root, ports } = setup();
	await settle();
	expect(ports.status).toHaveBeenCalled();
	expect(ports.start).not.toHaveBeenCalled();
	expect(root.textContent).toContain("Codebuff shut down on December 1, 2026. Choose another agent.");
	expect(root.textContent).toContain(t("new.cloud.newNote"));
});

describe("per-project allowed accounts in New (#4643)", () => {
	const restrictedOffer: NewOffer = {
		...newOffer,
		projects: [
			{ projectId: "proj-client", name: "Client Portal", pathHint: "/work/client" },
			{ projectId: "proj-empty", name: "Empty Project", pathHint: "/work/empty" },
			{ projectId: "proj-bad", name: "Corrupt Project", pathHint: "/work/bad" },
		],
		accounts: [
			{ label: "Provider default", executionProfile: { kind: "provider_default" } },
			{ label: "Work", executionProfile: { kind: "credential_reference", reference_id: "acct-work" } },
			{ label: "Personal", executionProfile: { kind: "credential_reference", reference_id: "acct-personal" } },
		],
		projectAccounts: {
			"proj-client": { allowed: ["acct-work"] },
			"proj-empty": { allowed: [] },
			"proj-bad": { unreadable: true },
		},
	};

	it("filters the account sheet with a quiet note and auto-selects the first allowed account when Inherited is excluded", async () => {
		keepNew(localStorage, {
			version: 1,
			draft: {
				hubId: "computer",
				note: "Check the build",
				place: { kind: "project", projectId: "proj-client" },
				placeLabel: "Client Portal",
				providerId: "claude",
			},
		});
		const { root } = setup({ offer: async () => answered(restrictedOffer) });
		await settle();

		// Auto-picked Work and shows it by name in the run line.
		expect(runLine(root).textContent).toContain("Work");

		// Open Run -> Account: shows only Work (no Inherited, no Personal) + quiet note.
		runLine(root).click();
		choose(root, t("new.account"));
		const choices = [...root.querySelectorAll<HTMLButtonElement>(".new-agent-sheet .new-agent__choice")].map(
			(btn) => btn.textContent,
		);
		expect(choices).toEqual(["Work"]);
		expect(root.querySelector(".new-agent__note")?.textContent).toBe(
			"Client Portal uses only these accounts.",
		);
	});

	it("returns an auto-picked account to Inherited when moving to No project or an unrestricted project, while keeping an explicit choice", async () => {
		const withOpen: NewOffer = {
			...restrictedOffer,
			projects: [
				...restrictedOffer.projects,
				{ projectId: "proj-open", name: "Open Project", pathHint: "/work/open" },
			],
		};
		keepNew(localStorage, {
			version: 1,
			draft: {
				hubId: "computer",
				note: "Check the build",
				place: { kind: "project", projectId: "proj-client" },
				placeLabel: "Client Portal",
				providerId: "claude",
			},
		});
		const { root } = setup({ offer: async () => answered(withOpen) });
		await settle();
		expect(runLine(root).textContent).toContain("Work");
		expect(readNew(localStorage)?.draft.autoAccount).toBe(true);

		// Move to No project -> returns to Inherited (Work does not follow!).
		root.querySelector<HTMLButtonElement>(".new-agent__to")!.click();
		choose(root, t("new.noProject"));
		await settle();
		expect(readNew(localStorage)?.draft.executionProfile).toBeUndefined();
		expect(readNew(localStorage)?.draft.autoAccount).toBeUndefined();
		expect(runLine(root).textContent).not.toContain("Work");

		// Move back to Client Portal, explicitly choose Work, then move to Open Project -> Work stays!
		root.querySelector<HTMLButtonElement>(".new-agent__to")!.click();
		choose(root, "Client Portal");
		await settle();
		runLine(root).click();
		choose(root, t("new.account"));
		choose(root, "Work");
		await settle();
		expect(readNew(localStorage)?.draft.autoAccount).toBeUndefined();
		root.querySelector<HTMLButtonElement>(".new-agent__to")!.click();
		choose(root, "Open Project");
		await settle();
		expect(readNew(localStorage)?.draft.executionProfile).toEqual({
			kind: "credential_reference",
			reference_id: "acct-work",
		});
	});

	it("disables Start and shows the explanation above Start for empty and unreadable sets", async () => {
		keepNew(localStorage, {
			version: 1,
			draft: {
				hubId: "computer",
				note: "Check the build",
				place: { kind: "project", projectId: "proj-empty" },
				placeLabel: "Empty Project",
				providerId: "claude",
			},
		});
		const emptyView = setup({ offer: async () => answered(restrictedOffer) });
		await settle();
		expect(emptyView.send().disabled).toBe(true);
		expect(emptyView.root.textContent).toContain(
			"Empty Project has no account for Claude Code. Choose one in Dure on Laptop, under Settings → Agents.",
		);

		keepNew(localStorage, {
			version: 1,
			draft: {
				hubId: "computer",
				note: "Check the build",
				place: { kind: "project", projectId: "proj-bad" },
				placeLabel: "Corrupt Project",
				providerId: "claude",
			},
		});
		const badView = setup({ offer: async () => answered(restrictedOffer) });
		await settle();
		expect(badView.send().disabled).toBe(true);
		expect(badView.root.textContent).toContain(
			"Dure on Laptop can't read Corrupt Project's accounts, so no agent can start there. Choose them again on that computer, under Settings → Agents.",
		);
	});

	it("localizes project_accounts_not_allowed start refusal by code", async () => {
		keepNew(localStorage, {
			version: 1,
			draft: {
				hubId: "computer",
				note: "Check the build",
				place: { kind: "project", projectId: "proj-client" },
				placeLabel: "Client Portal",
				providerId: "claude",
				executionProfile: { kind: "credential_reference", reference_id: "acct-personal" },
			},
		});
		const start = vi.fn(async () => ({
			hub_agent_spawn_version: 1 as const,
			error: {
				code: "project_accounts_not_allowed",
				message: "Raw backend English error",
				disposition: "terminal" as const,
			},
		}));
		// Older/stale offer without projectAccounts lets Start send; computer refuses by code.
		const view = setup({
			offer: async () => answered({ ...restrictedOffer, projectAccounts: undefined }),
			start,
		});
		await settle();
		view.send().click();
		await settle();
		expect(view.root.textContent).toContain(
			"Personal isn't one of Client Portal's accounts. Choose another account.",
		);
		expect(view.root.textContent).not.toContain("Raw backend English error");
	});
});
