import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AgentChatPending } from "./agentChatPendingWire";
import type { AgentChatTimelineAnswer, HubProbe, HubProbeSession } from "./ipc";

const native = vi.hoisted(() => ({
	hubList: vi.fn(),
	hubLayouts: vi.fn(),
	listServers: vi.fn(),
	takeSessionCensus: vi.fn(),
	hubOpen: vi.fn(),
	hubAgentChatTimeline: vi.fn(),
	hubAgentChatAction: vi.fn(),
	hubAgentApprovalAnswer: vi.fn(),
	hubAgentQuestionAnswer: vi.fn(),
	pushActivations: vi.fn(),
	pushAlertActions: vi.fn(),
}));
const biometric = vi.hoisted(() => ({ authenticate: vi.fn() }));
vi.mock("./ipc", () => ({ ipc: native }));
vi.mock("@tauri-apps/plugin-biometric", () => ({
	checkStatus: () => Promise.resolve({ isAvailable: true }),
	authenticate: biometric.authenticate,
}));

import { startApp } from "./app";
import { sendAttachedApprovalAnswer, sendAttachedQuestionAnswer } from "./approvalAnswers";
import { createApprovalGate } from "./approvalGate";
import type { BiometricCheck } from "./biometricLock";
import { t } from "./i18n";
import { personalCommands } from "./personalCommands";
import { NEW_CARD_HOLD_MS } from "./requestPress";
import { DEFAULT_SETTINGS_PREFERENCES, saveSettingsPreferences } from "./settingsPreferences";
import { watchCommands } from "./watchCommands";

/** Every source under `root` but tests and the demo, whose answers reach no
 * agent, by its path from there. */
function sources(root: string, extension: string): ReadonlyMap<string, string> {
	return new Map(
		readdirSync(root, { recursive: true, encoding: "utf8" })
			.map((name) => name.replaceAll("\\", "/"))
			.filter((name) => name.endsWith(extension) && !name.endsWith(`.test${extension}`) && !name.startsWith("demo/"))
			.sort()
			.map((name) => [name, readFileSync(join(root, name), "utf8")]),
	);
}

/**
 * Every way an answer to an approval, a permission or a server key leaves the
 * phone. A new sender goes through `approvalAnswers.ts`, and a new caller of
 * that is added here with the gate it passes.
 */
describe("the ways an approval's answer leaves the phone", () => {
	const screen = sources(__dirname, ".ts");
	const shell = sources(join(__dirname, "../src-tauri/src"), ".rs");
	const naming = (files: ReadonlyMap<string, string>, what: RegExp) =>
		[...files].filter(([, text]) => what.test(text)).map(([name]) => name);

	it.each([
		[/\bhubAgentApprovalAnswer\b/, "agentPromptCommands.ts"],
		[/\bhubAgentQuestionAnswer\b/, "agentPromptCommands.ts"],
		[/\bhubAgentChatAction\b/, "ipc.ts"],
		[/\bhubSshKeyAnswer\b/, "keyAskWire.ts"],
		[/\bhubFolderAnswer\b/, "folderQuestionWire.ts"],
		[/\bhubRemoveAgent\b/, "agentRemoveWire.ts"],
	])("calls %s only from the module that takes a gate", (command, wire) => {
		expect(naming(screen, command)).toEqual([wire, "approvalAnswers.ts"].sort());
	});

	it.each([
		// The terminal session's chat card, past its attachment's gate or home's.
		[/\bsendAttachedApprovalAnswer\(/, ["chatAnswers.ts"]],
		[/\bsendAttachedQuestionAnswer\(/, ["chatAnswers.ts"]],
		// Home's, Work's, a conversation's and an alert's, past home's gate.
		[/\bsendApprovalAnswer\(/, ["homeApprovalAnswer.ts"]],
		[/\bsendQuestionAnswer\(/, ["homeApprovalAnswer.ts"]],
		// A chat-owned agent's own card, and its card on home, Work and above a
		// conversation's box, and its alert, all past home's gate.
		[/\bsendChatAction\(/, ["alertTaps.ts", "chatOnlyScreen.ts", "homeChatRequests.ts"]],
		// A key's card: home's gate, or for an accept the owner every time.
		[/\bsendKeyAnswer\(/, ["homeKeyAskAnswer.ts"]],
		// A folder's card: home's gate, or for a Trust the owner every time.
		[/\bsendFolderAnswer\(/, ["homeFolderQuestion.ts"]],
		// Remove from a row's menu or a failed turn, once confirmed: home's gate.
		[/\bsendAgentRemoval\(/, ["agentRemove.ts"]],
	])("knows every caller of %s", (sender, callers) => {
		expect(naming(screen, sender).filter((name) => name !== "approvalAnswers.ts")).toEqual(callers);
	});

	it("knows every command that names an answer", () => {
		const commands = [...screen.values()].flatMap((text) =>
			[...text.matchAll(/invoke(?:<[^(]*>)?\(\s*"([^"]+)"/g)].map(([, command]) => command),
		);
		// The pattern still reads the calls.
		expect(commands).toContain("hub_agent_prompt");
		expect(commands.filter((name) => /answer|approv|permission|allow|decision|chat_action/.test(name)).sort()).toEqual([
			"hub_agent_approval_answer",
			"hub_agent_chat_action",
			"hub_agent_question_answer",
			"hub_folder_answer",
			"hub_ssh_key_answer",
			"plugin:notification|is_permission_granted",
		]);
	});

	/** Nor does an alert action, a widget or a link trust a folder (#3460). */
	it("trusts a folder only from its card", () => {
		expect(naming(shell, /\bFolderAnswerV1 \{/)).toEqual(["hub_folder_questions.rs"]);
		expect(naming(shell, /\bfolder_answer_request\(/)).toEqual(["hub_folder_questions.rs"]);
		expect(naming(screen, /\bhomeFolderQuestion\(/)).toEqual(["homeAsks.ts", "homeFolderQuestion.ts"]);
	});

	/** Nothing outside the app's own screen removes one: no alert action, widget or link (#3587). */
	it("removes an agent only from the screen", () => {
		expect(naming(shell, /\bRemoveAgentV1 \{/)).toEqual(["lib.rs"]);
		expect(naming(shell, /\bsend_agent_remove\(/)).toEqual(["hub_client.rs", "lib.rs"]);
		expect(naming(screen, /\bcreateAgentRemover\(/)).toEqual(["agentRemove.ts", "app.ts"]);
		const removes = [...screen].filter(([, text]) => /"hub_remove_agent"/.test(text)).map(([name]) => name);
		expect(removes).toEqual(["agentRemoveWire.ts"]);
	});

	it("types into a terminal only past its attachment's gate", () => {
		expect(naming(screen, /\bsendTerminalRecord\b/)).toEqual(["app.ts", "ipc.ts"]);
		expect(naming(screen, /\bmountStructuredTerminal\(/)).toEqual(["app.ts", "structuredTerminal.ts"]);
		const app = screen.get("app.ts") ?? "";
		expect(app.match(/\bmountStructuredTerminal\(/g)).toHaveLength(1);
		expect(app).toContain("guardInput: gate.admit,");
	});

	it("answers without a screen only from an alert's action", () => {
		expect(naming(shell, /\bAgentApprovalAnswerV1 \{/)).toEqual(["hub_conversation.rs"]);
		expect(naming(shell, /\banswer_approval\(/)).toEqual(["hub_conversation.rs", "push.rs"]);
		expect(naming(shell, /\bAgentQuestionAnswerV1 \{/)).toEqual(["hub_conversation.rs"]);
		expect(naming(shell, /\bquestion_answer_request\(/)).toEqual(["hub_conversation.rs"]);
		expect(naming(shell, /\bAgentChatAnswerV1 \{/)).toEqual(["hub_conversation.rs"]);
		expect(naming(shell, /\bAgentChatAlertAnswerV1 \{/)).toEqual(["hub_conversation.rs"]);
	});
});

describe("a terminal agent's chat card", () => {
	const written = { state: "written_to_pty" };
	const setUp = () => {
		native.hubAgentApprovalAnswer.mockReset().mockResolvedValue(written);
		const gateWith = () => {
			const confirm = vi.fn(async (): Promise<BiometricCheck> => "passed");
			return { confirm, gate: createApprovalGate({ enabled: () => true, confirm, refused: vi.fn() }) };
		};
		return { attached: gateWith(), home: gateWith() };
	};
	const target = (sessionId: string) => ({ boxId: "box", workspaceId: "qa", sessionId });

	it("asks for the owner before a question's answer by the approval's rule", async () => {
		const { attached, home } = setUp();
		native.hubAgentQuestionAnswer.mockReset().mockResolvedValue(written);
		const pick = (gate: typeof attached.gate | undefined, attentionId: string) =>
			sendAttachedQuestionAnswer(gate, () => home.gate, "hub", target("s"), "e1", attentionId, "Which?", "This one");
		await expect(pick(attached.gate, "attention-1")).resolves.toEqual(written);
		expect(attached.confirm).toHaveBeenCalledOnce();
		await expect(pick(undefined, "attention-1")).resolves.toEqual(written);
		expect(home.confirm).toHaveBeenCalledOnce();
		expect(native.hubAgentQuestionAnswer).toHaveBeenLastCalledWith(
			"hub", target("s"), "e1", "attention-1", "Which?", "This one",
		);
		attached.confirm.mockResolvedValue("cancelled" as BiometricCheck);
		native.hubAgentQuestionAnswer.mockClear();
		await expect(pick(attached.gate, "attention-2")).resolves.toBeUndefined();
		expect(native.hubAgentQuestionAnswer).not.toHaveBeenCalled();
		const open = createApprovalGate({ enabled: () => false, confirm: home.confirm, refused: vi.fn() });
		home.confirm.mockClear();
		await expect(pick(open, "attention-3")).resolves.toEqual(written);
		expect(home.confirm).not.toHaveBeenCalled();
	});

	it("passes its attachment's sheet while a terminal is mounted", async () => {
		const { attached, home } = setUp();
		const answer = ["hub", target("a"), "epoch", "1", "deny", undefined] as const;
		expect(await sendAttachedApprovalAnswer(attached.gate, () => home.gate, ...answer)).toBe(written);
		expect(attached.confirm).toHaveBeenCalledTimes(1);
		expect(home.confirm).not.toHaveBeenCalled();
	});

	it("passes home's sheet with no terminal mounted, once for each agent's approval, and is sent", async () => {
		const { home } = setUp();
		const answer = (sessionId: string, choice: "approve" | "deny") =>
			sendAttachedApprovalAnswer(undefined, () => home.gate, "hub", target(sessionId), "epoch", "1", choice, undefined);
		expect(await answer("a", "deny")).toBe(written);
		expect(await answer("a", "approve")).toBe(written);
		expect(home.confirm).toHaveBeenCalledTimes(1);
		// Another agent's approval that counts to the same id is asked about too.
		expect(await answer("b", "deny")).toBe(written);
		expect(home.confirm).toHaveBeenCalledTimes(2);
		expect(native.hubAgentApprovalAnswer).toHaveBeenCalledTimes(3);

		home.confirm.mockResolvedValueOnce("cancelled");
		expect(await answer("c", "approve")).toBeUndefined();
		expect(native.hubAgentApprovalAnswer).toHaveBeenCalledTimes(3);
	});
});

describe("a chat-owned agent's own card", () => {
	const hub = { id: "qa-hub", box_label: "QA computer", endpoint: "qa", relay_offered: true };
	const chat = {
		session_id: "chat",
		session_name: "Agent chat",
		workspace_id: "qa",
		session_class: "chat_owned",
		lifecycle: "ready",
		provider_id: "claude",
		runner_principal: "qa",
		runner_instance: "i",
		channel_epoch: "e",
		host_instance_id: "h",
		terminal_epoch: "epoch-chat",
		capabilities: [],
		ready: true,
		box_id: "this-laptop",
		box_label: "QA computer",
		agent_chat: true,
		presentation: { displayState: "blocked" },
	} as unknown as HubProbeSession;
	const permission = (id: string): AgentChatPending => ({
		request_id: id,
		kind: "permission",
		tool_name: "Bash",
		summary: "npm test",
		whole: true,
	});
	const question: AgentChatPending = {
		request_id: "question-1",
		kind: "question",
		questions: [
			{ id: "q", header: null, question: "Which?", options: [{ label: "A" }], multi_select: false, allow_other: false, is_secret: false },
		],
	} as unknown as AgentChatPending;
	const asks = (...pending: AgentChatPending[]) =>
		native.hubAgentChatTimeline.mockResolvedValue({
			outcome: "timeline",
			timeline: {
				provider_id: "claude",
				items: [],
				older: null,
				history_complete: true,
				latest: 1,
				turn: null,
				live_text: null,
				pending,
				queued: [],
			},
		} satisfies AgentChatTimelineAnswer);

	async function settle(): Promise<void> {
		for (let i = 0; i < 5; i += 1) {
			await vi.dynamicImportSettled();
			for (let tick = 0; tick < 20; tick += 1) await Promise.resolve();
		}
	}
	let root: HTMLElement;
	let dispose: (() => void) | undefined;
	const press = async (label: string, card = ".agent-chat__card") => {
		const found = [...root.querySelectorAll<HTMLButtonElement>(`${card} button`)].find(
			(button) => button.textContent === label,
		);
		if (!found) throw new Error(`Missing ${label}: ${root.textContent}`);
		vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
		found.click();
		await settle();
	};
	const openChat = async (approvalBiometric: boolean) => {
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, approvalBiometric });
		dispose = startApp(root);
		await settle();
		const row = root.querySelector('[data-needs-you="chat"]') ?? root;
		const open = [...row.querySelectorAll<HTMLButtonElement>("button")].find(
			(button) => button.textContent === t("home.needsYou.open") || button.dataset.sessionId === "chat",
		);
		if (!open) throw new Error(`No row: ${root.innerHTML}`);
		open.click();
		await settle();
	};
	const answers = () => native.hubAgentChatAction.mock.calls.map(([, , action]) => [action.requestId, action.answer]);

	// The lists hold a new card by one clock that lives through these tests.
	// Started again at zero, it would put an earlier test's card in the future.
	let clock = 0;
	beforeEach(() => {
		vi.useFakeTimers();
		vi.advanceTimersByTime(clock);
		vi.clearAllMocks();
		localStorage.clear();
		Object.defineProperty(document, "visibilityState", { configurable: true, value: "visible" });
		native.hubList.mockResolvedValue([hub]);
		native.hubLayouts.mockResolvedValue({});
		native.listServers.mockResolvedValue({ version: 3, servers: [] });
		native.takeSessionCensus.mockResolvedValue([]);
		native.hubOpen.mockResolvedValue({
			...hub,
			device_label: "QA phone",
			sessions: [chat],
			layout_note: null,
			direct_pairing: null,
			direct_pairing_error: null,
			unreachable: [],
			layout: { desktop_order: ["QA"], placements: { chat: { desktop: "QA", project: "Dure", order: 0 } } },
		} as unknown as HubProbe);
		native.hubAgentChatAction.mockResolvedValue({ state: "done" });
		native.pushAlertActions.mockResolvedValue(undefined);
		native.pushActivations.mockResolvedValue(undefined);
		biometric.authenticate.mockResolvedValue(undefined);
		root = document.createElement("div");
		document.body.replaceChildren(root);
	});
	afterEach(() => {
		dispose?.();
		dispose = undefined;
		root.remove();
		clock = performance.now();
		vi.useRealTimers();
	});

	it("sends Allow and Deny after the approval sheet, once per request, with the setting on", async () => {
		asks(permission("request-1"));
		await openChat(true);
		// The first Deny is refused, so the request still waits.
		native.hubAgentChatAction.mockResolvedValueOnce({ state: "refused", code: "unavailable" });
		await press(t("agentChat.permission.deny"));
		expect(biometric.authenticate).toHaveBeenCalledTimes(1);
		await press(t("agentChat.permission.allow"));
		expect(biometric.authenticate).toHaveBeenCalledTimes(1);

		asks(permission("request-2"));
		await vi.advanceTimersByTimeAsync(60_000);
		await settle();
		await press(t("agentChat.permission.allow"));
		expect(biometric.authenticate).toHaveBeenCalledTimes(2);
		expect(answers()).toEqual([
			["request-1", { kind: "permission", allow: false }],
			["request-1", { kind: "permission", allow: true, shown: { scope: "once" } }],
			["request-2", { kind: "permission", allow: true, shown: { scope: "once" } }],
		]);
	});

	it("sends nothing when the sheet is cancelled, says so, and can be answered again", async () => {
		biometric.authenticate.mockRejectedValueOnce("userCancel");
		asks(permission("request-1"));
		await openChat(true);
		await press(t("agentChat.permission.allow"));
		expect(native.hubAgentChatAction).not.toHaveBeenCalled();
		expect(root.querySelector(".toast--destructive")?.textContent).toBe(t("approval.biometricCancelled"));
		await press(t("agentChat.permission.allow"));
		expect(answers()).toHaveLength(1);
	});

	/** #3572: on by default, the setting must not hold a phone with nothing to ask with out of its approvals. */
	it("sends the answer from a phone with no passcode, and nothing where the sheet could not be asked", async () => {
		biometric.authenticate.mockRejectedValueOnce(new Error("plugin biometric not found"));
		asks(permission("request-1"));
		await openChat(true);
		await press(t("agentChat.permission.allow"));
		expect(native.hubAgentChatAction).not.toHaveBeenCalled();
		expect(root.querySelector(".toast--destructive")?.textContent).toBe(t("approval.biometricUnavailable"));

		biometric.authenticate.mockRejectedValue({ code: "passcodeNotSet", message: "Passcode not set." });
		await press(t("agentChat.permission.allow"));
		expect(answers()).toEqual([["request-1", { kind: "permission", allow: true, shown: { scope: "once" } }]]);
	});

	/** On `card`: a cancelled sheet sends nothing and leaves the card, and an
	 * answer past the sheet goes out once. */
	const passesTheSheet = async (card: string) => {
		biometric.authenticate.mockRejectedValueOnce("userCancel");
		await press(t("agentChat.permission.allow"), card);
		expect(biometric.authenticate).toHaveBeenCalledTimes(1);
		expect(native.hubAgentChatAction).not.toHaveBeenCalled();
		expect(root.querySelector(card)).not.toBeNull();
		await press(t("agentChat.permission.allow"), card);
		expect(biometric.authenticate).toHaveBeenCalledTimes(2);
		expect(answers()).toEqual([["request-1", { kind: "permission", allow: true, shown: { scope: "once" } }]]);
		expect(root.querySelector(card)).toBeNull();
	};

	it("passes the same sheet from its card on home and Work", async () => {
		asks(permission("request-1"));
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, approvalBiometric: true });
		dispose = startApp(root);
		await settle();
		await passesTheSheet('[data-needs-you="chat"]');
	});

	async function inTalk(
		waitsForLead: boolean,
		check: (card: string, redraw: () => Promise<void>) => Promise<void>,
	) {
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, approvalBiometric: true });
		const listed = await native.hubOpen();
		const as = (displayState: string) =>
			native.hubOpen.mockResolvedValue({
				...listed,
				personal: true,
				sessions: [{
					...chat,
					presentation: {
						displayState, waitsForLead, activityAt: Date.now(),
						kind: "agent", agentId: "agent-chat", provider: "claude", projectName: "Dure",
					},
				}],
			});
		as("working");
		const items = [{
			conversation: "cnv-chat", kind: "dm", with: [{ principal: "prn-chat", kind: "agent", agentId: "agent-chat", name: "chat" }],
			newest: { seq: 1, atMs: Date.now(), author: "prn-chat", text: "On it.", files: 0 }, unread: 0, lastReadSeq: 1,
		}];
		const query = vi.spyOn(personalCommands, "hubPersonalQuery").mockImplementation(async (_hub, asked) => ({
			result: { answer: asked.read === "recent"
				? { answer: "recent", with: { organizationId: "org-1", items } }
				: { answer: "messages", with: { messages: [], more: false } } },
		}));
		const watch = vi.spyOn(watchCommands, "hubPersonalWatch").mockImplementation(async (_hub, onNotice) => {
			(onNotice as (notice: "changed") => void)("changed");
			return () => {};
		});
		// The list stands beside the conversation, as in a wide window, and is read on.
		const beside = vi.spyOn(HTMLElement.prototype, "getClientRects").mockReturnValue([{}] as unknown as DOMRectList);
		try {
			dispose = startApp(root);
			await settle();
			root.querySelector<HTMLButtonElement>('.work-row__open[data-session-id="chat"]')!.click();
			await settle();
			expect(root.querySelector(".talk__asks")).not.toBeNull();
			// A new activity time makes the census publish another listing even
			// when the request itself has stayed the same.
			const redraw = async () => {
				const home = root.querySelector(".home__body");
				expect(home).not.toBeNull();
				as("blocked");
				await vi.advanceTimersByTimeAsync(60_000);
				await settle();
				expect(root.querySelector(".home__body")).not.toBe(home);
			};
			await redraw();
			await check(".talk__asks .work-approval", redraw);
		} finally {
			dispose?.();
			dispose = undefined;
			for (const mock of [query, watch, beside]) mock.mockRestore();
		}
	}

	it("passes the same sheet from its card above a conversation's box", async () => {
		asks(permission("request-1"));
		await inTalk(false, passesTheSheet);
	});

	const edit = (last = "+one"): AgentChatPending => ({
		request_id: "edit", kind: "permission", whole_with_files: true,
		files: [{ path: "a", change: "update", diff: `${"+one\n".repeat(12)}${last}\n` }],
	});

	const diffRows = (card: string) => root.querySelectorAll(`${card} .diff__row`);

	it("replaces Talk's handlers when only a folded line changed under the same request ID", async () => {
		asks(edit("+old"));
		await inTalk(true, async (card, redraw) => {
			asks(edit("+new"));
			await redraw();
			await press(t("agentChat.files.showChanges"), card);
			expect(diffRows(card)).toHaveLength(13);
			expect(diffRows(card)[12].textContent).toContain("new");
		});
	});

	const allowEdit = async (card: string) => {
		expect(diffRows(card)).toHaveLength(13);
		await press(t("agentChat.permission.allow"), card);
		expect(answers()).toEqual([["edit", {
			kind: "permission", allow: true, shown: { scope: "once", files: true, diffs: true },
		}]]);
		expect(root.querySelector(card)).toBeNull();
	};

	it.each(["before", "after"])("opens a lead's file request in Talk %s Home redraws and allows it", async (when) => {
		asks(edit());
		await inTalk(true, async (card, redraw) => {
			expect(diffRows(card)).toHaveLength(12);
			expect(root.querySelector('.home__body [data-needs-you="chat"]')).toBeNull();
			if (when === "after") await redraw();
			await press(t("agentChat.files.showChanges"), card);
			expect(diffRows(card)).toHaveLength(13);
			if (when === "before") await redraw();
			await allowEdit(card);
		});
	});

	it("keeps a lead's change open in Talk after cancelling the approval sheet", async () => {
		asks(edit());
		await inTalk(true, async (card) => {
			expect(diffRows(card)).toHaveLength(12);
			expect(root.querySelector('.home__body [data-needs-you="chat"]')).toBeNull();
			await press(t("agentChat.files.showAll", { count: 13 }), card);
			expect(diffRows(card)).toHaveLength(13);
			biometric.authenticate.mockRejectedValueOnce("userCancel");
			await press(t("agentChat.permission.allow"), card);
			expect(biometric.authenticate).toHaveBeenCalledOnce();
			expect(answers()).toEqual([]);
			await allowEdit(card);
		});
	});

	it("offers Allow on neither card once the computer refused it on one (#3560)", async () => {
		const refused = { state: "refused", code: "rejected", reason: "answer_on_computer" };
		const labels = (card: string) =>
			[...root.querySelectorAll(`${card} button`)].map((button) => button.textContent);
		const [home, own] = ['[data-needs-you="chat"]', ".agent-chat__card"];
		const reason = t("agentChat.refused.answerOnComputer");

		// Refused on home's card, then opened by a tap on that card.
		asks(permission("refused-on-home"));
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, approvalBiometric: false });
		dispose = startApp(root);
		await settle();
		native.hubAgentChatAction.mockResolvedValueOnce(refused);
		await press(t("agentChat.permission.allow"), home);
		expect(labels(home)).toEqual([t("home.needsYou.open"), t("agentChat.permission.deny")]);
		root.querySelector<HTMLElement>(`${home} .needs-you__summary`)!.click();
		await settle();
		expect(labels(own)).toEqual([t("agentChat.permission.deny")]);
		expect(root.querySelector(own)?.textContent).toContain(reason);
		expect(answers()).toHaveLength(1);
		dispose();

		// Refused on the chat's card, then seen on home's.
		asks(permission("refused-in-chat"));
		await openChat(false);
		native.hubAgentChatAction.mockResolvedValueOnce(refused);
		await press(t("agentChat.permission.allow"));
		expect(labels(own)).toEqual([t("agentChat.permission.deny")]);
		dispose();
		dispose = startApp(root);
		await settle();
		expect(labels(home)).toEqual([t("home.needsYou.open"), t("agentChat.permission.deny")]);
		expect(root.querySelector(home)?.textContent).toContain(reason);

		// A later Deny that fails says so, and why Allow is gone stays.
		native.hubAgentChatAction.mockResolvedValueOnce({ state: "refused", code: "unavailable" });
		await press(t("agentChat.permission.deny"), home);
		const problems = [...root.querySelectorAll(`${home} .needs-you__problem`)].map((line) => line.textContent);
		expect(problems).toHaveLength(2);
		expect(problems[0]).toBe(reason);
	});

	it("asks for nobody with the setting off, nor for a question", async () => {
		asks(permission("request-1"));
		await openChat(false);
		await press(t("agentChat.permission.allow"));
		dispose?.();
		asks(question);
		await openChat(true);
		await press("A");
		await press(t("agentChat.question.submit"));
		expect(biometric.authenticate).not.toHaveBeenCalled();
		expect(answers().map(([id]) => id)).toEqual(["request-1", "question-1"]);
	});
});
