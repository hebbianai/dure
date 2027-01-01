import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import vector from "../../crates/dure-hub-protocol/testdata/folder-question-v1.json";
import type { FolderQuestionWire, HubFolderQuestion } from "./folderQuestionWire";
import type { HubProbe } from "./ipc";
import { answered, newFailed, newOffer } from "../qa/newAgentFixture";

const native = vi.hoisted(() => ({
	hubList: vi.fn(),
	hubLayouts: vi.fn(),
	listServers: vi.fn(),
	takeSessionCensus: vi.fn(),
	hubOpen: vi.fn(),
	hubAgentSpawnOffer: vi.fn(),
	hubAgentSpawnStatus: vi.fn(),
	pushActivations: vi.fn(),
	pushAlertActions: vi.fn(),
}));
const invoke = vi.hoisted(() => vi.fn());
const biometric = vi.hoisted(() => ({ authenticate: vi.fn() }));
vi.mock("./ipc", () => ({ ipc: native }));
vi.mock("./invokeCommand", () => ({ invoke }));
vi.mock("@tauri-apps/plugin-biometric", () => ({
	checkStatus: () => Promise.resolve({ isAvailable: true }),
	authenticate: biometric.authenticate,
}));

import type { HubSessions } from "./allSessions";
import { startApp } from "./app";
import type { HomeAskAnswers } from "./homeAsk";
import { folderCardKey, folderCards } from "./homeFolderQuestion";
import { t } from "./i18n";
import { keepNew, NEW_CAPABILITY } from "./newAgent";
import { NEW_CARD_HOLD_MS } from "./requestPress";
import { DEFAULT_SETTINGS_PREFERENCES, saveSettingsPreferences } from "./settingsPreferences";
import { renderComputerAsks } from "./workWaits";

/** What a computer serves, as the shared vector has it. */
const [asked, gone, scheduled] = vector.catalog.folder_questions as HubFolderQuestion[];
const [onServer] = vector.catalog.server_folder_questions as HubFolderQuestion[];

function hub(id: string, folderQuestions: HubFolderQuestion[], reachable = true): HubSessions {
	return { hubId: id, hubLabel: `Mac ${id}`, reachable, sessions: [], folderQuestions };
}

const buttonsOf = (root: ParentNode) =>
	[...root.querySelectorAll<HTMLButtonElement>(".folder-ask button")].map((button) => button.textContent);

function draw(questions: HubFolderQuestion[], answers: HomeAskAnswers = {}): HTMLElement {
	const folders = { cards: folderCards([hub("a", questions)]), answers };
	const list = document.createElement("ul");
	list.append(...renderComputerAsks({ keys: { cards: [], answers: {} }, folders }, { answerFolder: vi.fn() }));
	return list;
}

describe("the folder card", () => {
	it("shows the whole folder, for whom, who asked and what trust covers", () => {
		const card = draw([asked]);
		expect(card.querySelector(".folder-ask__path")?.textContent).toBe(asked.folder);
		for (const said of [
			t("home.folderAsk.title", { provider: "Antigravity" }),
			t("home.folderAsk.account", { account: "Work" }),
			t("home.folderAsk.askedBy", { asker: "planner", agent: "report-builder" }),
			t("home.folderAsk.effectAntigravity", { where: t("home.folderAsk.onComputer") }),
			"Mac a",
		])
			expect(card.textContent).toContain(said);
		expect(buttonsOf(card)).toEqual([t("home.folderAsk.dontTrust"), t("home.folderAsk.trust")]);
	});

	it("says for a move that it waits for the answer, not that an agent starts", () => {
		const { asked_by: _, ...own } = asked;
		const said = draw([{ ...own, provider_id: "codex", provider_name: "Codex", moves: true }]).textContent;
		const agent = asked.agent_name;
		expect(said).toContain(t("home.folderAsk.forMove", { agent, provider: "Codex" }));
		expect(said).not.toContain(t("home.folderAsk.forAgent", { agent }));
	});

	it("says a Codex answer reaches the accounts only for the person's own login", () => {
		const codex = { ...asked, provider_id: "codex", provider_name: "Codex" };
		const said = (question: HubFolderQuestion) =>
			draw([question]).querySelector(".folder-ask__effect")?.textContent;
		const effect = t("home.folderAsk.effectCodex");
		expect(said(codex)).toBe(effect);
		const { account: _account, account_name: _name, ...own } = codex;
		expect(said(own)).toBe(t("home.folderAsk.effectCodexOwnLogin", { effect, where: t("home.folderAsk.onComputer") }));
	});

	it("promises other Codex logins only when the server asks for shared trust", () => {
		const { account: _account, account_name: _name, ...shared } = {
			...onServer, provider_id: "codex", provider_name: "Codex",
		};
		const said = (question: HubFolderQuestion) =>
			draw([question]).querySelector(".folder-ask__effect")?.textContent;
		const effect = t("home.folderAsk.effectCodex");
		const where = t("home.folderAsk.onServer", { server: onServer.server!.name });
		expect(said({ ...shared, account: "codex-work" })).toBe(effect);
		expect(said(shared)).toBe(t("home.folderAsk.effectCodexOwnLogin", { effect, where }));
		expect(draw([shared]).querySelector(".folder-ask__line")?.textContent).toBe(
			t("home.folderAsk.codexOwnLogin"),
		);
	});

	it("names the server the folder is on, and the computer that tells of it", () => {
		const server = onServer.server!.name;
		const card = draw([onServer]);
		for (const said of [
			t("home.folderAsk.titleOnServer", { provider: "Claude Code", server }),
			t("home.folderAsk.effectClaude", { where: t("home.folderAsk.onServer", { server }) }),
		])
			expect(card.textContent).toContain(said);
		expect(card.querySelector(".work-approval__where")?.textContent).toBe("Mac a");
		expect(draw([{ ...onServer, account_gone: true }]).textContent).toContain(
			t("home.folderAsk.goneTitleOnServer", { agent: onServer.agent_name, server }),
		);
	});

	it("never splits a server's name, with what is joined to it", () => {
		const name = "gpu-runner-eu-west-1.corp.example";
		const named = { ...onServer, server: { id: "ssh-1", name } };
		const { account: _account, account_name: _name, ...own } = { ...named, provider_id: "codex" };
		for (const [question, times] of [
			[named, 2],
			[{ ...named, account_gone: true }, 1],
			// Codex's effect names it only in what the person's own login adds.
			[own, 2],
		] as const) {
			const card = draw([question]);
			const whole = [...card.querySelectorAll(".text-whole")].map((part) => part.textContent);
			expect(whole).toHaveLength(times);
			for (const part of whole) expect(part).toMatch(/^\S*gpu-runner-eu-west-1\.corp\.example\S*$/);
			expect(card.textContent).not.toContain("\u0000");
		}
	});

	it("keeps a server's start apart from the computer's of the same name", () => {
		const { server: _server, ...here } = onServer;
		const [there, own] = folderCards([hub("a", [onServer, here])]);
		expect(folderCardKey(there!)).not.toBe(folderCardKey(own!));
	});

	it("breaks a path of a computer that runs Windows between its folders too", () => {
		const path = draw([{ ...asked, folder: "C:\\Users\\dev\\My Work" }]).querySelector(".folder-ask__path");
		const names = [...(path?.querySelectorAll(".folder-ask__name") ?? [])].map((name) => name.textContent);
		expect(names).toEqual(["C:\\", "Users\\", "dev\\", "My Work"]);
	});

	it("breaks the path only between folders", () => {
		const path = draw([{ ...asked, folder: "/Users/dev/northwind-traders/My Work" }]).querySelector(".folder-ask__path");
		expect([...(path?.querySelectorAll(".folder-ask__name") ?? [])].map((name) => name.textContent)).toEqual([
			"/", "Users/", "dev/", "northwind-traders/", "My Work",
		]);
		expect(path?.querySelectorAll("wbr")).toHaveLength(3);
	});

	it("names the person's own login and a provider it has no words for", () => {
		const { account: _account, account_name: _name, asked_by: _by, ...own } = asked;
		const card = draw([{ ...own, provider_id: "other", provider_name: "Other" }]);
		expect(card.textContent).toContain(t("home.folderAsk.ownLogin"));
		expect(card.textContent).toContain(t("home.folderAsk.forAgent", { agent: "report-builder" }));
		expect(card.textContent).toContain(t("home.folderAsk.effect", { provider: "Other" }));
	});

	it("says Don't trust pauses the schedule whose run it is", () => {
		const card = draw([scheduled]);
		expect(card.textContent).toContain(t("home.folderAsk.forSchedule", { schedule: "Nightly review" }));
		expect(card.textContent).toContain(t("home.folderAsk.pausesSchedule"));
		expect(card.querySelector(".work-approval__agent")?.textContent).toBe("Nightly review");
		expect(draw([asked]).textContent).not.toContain(t("home.folderAsk.pausesSchedule"));
		expect(draw([{ ...scheduled, account_gone: true }]).textContent).not.toContain(t("home.folderAsk.pausesSchedule"));
	});

	it("only ends a start whose account is gone", () => {
		const card = draw([gone]);
		expect(card.textContent).toContain(t("home.folderAsk.goneTitle", { agent: gone.agent_name }));
		expect(buttonsOf(card)).toEqual([t("home.folderAsk.endStart")]);
	});

	it("says why an answer did not land, and leaves once one did", () => {
		const key = folderCardKey(folderCards([hub("a", [asked])])[0]!);
		const failed = draw([asked], { [key]: { state: "failed", problem: "home.folderAsk.notTrusted" } });
		expect(failed.querySelector("[role=alert]")?.textContent).toBe(t("home.folderAsk.notTrusted"));
		expect(draw([asked], { [key]: { state: "sent" } }).children).toHaveLength(0);
	});

	it("lists no question of a computer that doesn't answer now", () => {
		expect(folderCards([hub("a", [asked], false), hub("b", [asked])]).map((card) => card.hubId)).toEqual(["b"]);
	});
});

describe("answering from home", () => {
	const paired = { id: "qa-hub", box_label: "QA computer", endpoint: "qa", relay_offered: true };
	const probe = (questions: HubFolderQuestion[]): HubProbe & FolderQuestionWire => ({
		...paired,
		device_label: "QA phone",
		sessions: [],
		layout_note: null,
		direct_pairing: null,
		direct_pairing_error: null,
		unreachable: [],
		layout: { desktop_order: ["QA"], placements: {} },
		folder_questions: questions,
		folder_answer: true,
	});
	let root: HTMLElement;
	let dispose: (() => void) | undefined;
	const settle = async () => {
		for (let i = 0; i < 5; i += 1) {
			await vi.dynamicImportSettled();
			for (let tick = 0; tick < 20; tick += 1) await Promise.resolve();
		}
	};
	const open = async () => {
		dispose = startApp(root);
		await settle();
	};
	const press = async (label: string) => {
		const found = [...root.querySelectorAll<HTMLButtonElement>(".folder-ask button")].find(
			(button) => button.textContent === t(label),
		);
		if (!found) throw new Error(`Missing ${label}: ${root.textContent}`);
		vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
		found.click();
		await settle();
	};
	const answers = () => invoke.mock.calls.filter(([command]) => command === "hub_folder_answer");
	const outcome = (outcome: string) =>
		invoke.mockImplementation(async (command: string) =>
			command === "hub_folder_answer" ? { hub_folder_answer_version: 1, outcome } : undefined,
		);
	const approvalSetting = (approvalBiometric: boolean) =>
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, approvalBiometric });

	beforeEach(() => {
		vi.useFakeTimers();
		vi.clearAllMocks();
		localStorage.clear();
		approvalSetting(false);
		Object.defineProperty(document, "visibilityState", { configurable: true, value: "visible" });
		native.hubList.mockResolvedValue([paired]);
		native.hubLayouts.mockResolvedValue({});
		native.listServers.mockResolvedValue({ version: 3, servers: [] });
		native.takeSessionCensus.mockResolvedValue([]);
		native.hubOpen.mockResolvedValue(probe([asked]));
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
		vi.useRealTimers();
	});

	it("opens at the question of the start New waits for, and stays in the list after a restart", async () => {
		const waits = newFailed("structured_launch", "agent_spawn_waiting_for_folder_trust");
		waits.receipt!.operationId = asked.operation_id;
		native.hubAgentSpawnOffer.mockResolvedValue(answered(newOffer));
		native.hubAgentSpawnStatus.mockResolvedValue(answered(waits));
		keepNew(localStorage, {
			version: 1,
			draft: { hubId: paired.id, note: "Look at the cache", place: { kind: "no_project" } },
			attempt: {
				hubId: paired.id,
				input: { schemaVersion: 1, idempotencyKey: "key", note: "Look at the cache", place: { kind: "no_project" } },
				uncertain: true,
			},
		});
		// The computer hasn't told the question yet.
		const agent_spawn = { version: 1 as const, capabilities: [NEW_CAPABILITY] };
		native.hubOpen.mockResolvedValue({ ...probe([]), agent_spawn });
		await open();
		const show = [...root.querySelectorAll("button")].find((button) => button.textContent === t("new.showQuestion"));
		expect(show, root.textContent ?? "").toBeDefined();
		native.hubOpen.mockResolvedValue({ ...probe([asked]), agent_spawn });
		show?.click();
		await settle();
		expect(root.querySelector(".folder-ask")?.textContent).toContain(asked.folder);

		dispose?.();
		await open();
		expect(root.querySelector(".folder-ask")).not.toBeNull();
		expect(root.querySelector(".new-agent")).toBeNull();
	});

	it("trusts past the owner check even with the approval setting off, for what the card showed", async () => {
		outcome("trusted");
		await open();
		await press("home.folderAsk.trust");
		expect(biometric.authenticate.mock.calls.map(([reason]) => reason)).toEqual([t("home.folderAsk.ownerReason")]);
		const { operation_id, folder, provider_id, account, trust } = vector.request;
		expect(answers()).toEqual([
			["hub_folder_answer", {
				id: "qa-hub",
				input: { operationId: operation_id, folder, providerId: provider_id, account, server: null, trust },
			}],
		]);
		expect(root.querySelector(".folder-ask")).toBeNull();
	});

	it("answers a server's question for that server, through the computer", async () => {
		native.hubOpen.mockResolvedValue(probe([onServer]));
		outcome("trusted");
		await open();
		await press("home.folderAsk.trust");
		const { operation_id, folder, provider_id, server, trust } = vector.server_request;
		expect(answers()).toEqual([
			["hub_folder_answer", {
				id: "qa-hub",
				input: { operationId: operation_id, folder, providerId: provider_id, account: null, server, trust },
			}],
		]);
	});

	it.each([
		[{ code: "passcodeNotSet", message: "Passcode not set" }, "home.folderAsk.noOwnerCheck"],
		["userCancel", "home.folderAsk.ownerCancelled"],
		[{ code: "authenticationFailed", message: "Face not recognized" }, "home.folderAsk.ownerFailed"],
	])("sends nothing when the owner check ends with %j", async (rejection, said) => {
		biometric.authenticate.mockRejectedValue(rejection);
		await open();
		await press("home.folderAsk.trust");
		expect(answers()).toEqual([]);
		expect(root.querySelector(".toast--destructive")?.textContent).toBe(t(said));
		expect(root.querySelector(".folder-ask")).not.toBeNull();
	});

	it.each([[true, 1], [false, 0]])(
		"doesn't trust by the approval setting (%s), and says which folder it was",
		async (setting, sheets) => {
			approvalSetting(setting);
			outcome("ended");
			await open();
			await press("home.folderAsk.dontTrust");
			expect(biometric.authenticate).toHaveBeenCalledTimes(sheets);
			expect(answers()[0]?.[1].input.trust).toBe(false);
			expect(root.textContent).toContain(
				t("home.folderAsk.notStarted", { agent: asked.agent_name, folder: asked.folder }),
			);
			await vi.advanceTimersByTimeAsync(3_000);
			expect(root.querySelector(".toast")).toBeNull();
		},
	);

	it.each([
		["refused", "home.folderAsk.notTrusted"],
		["phone_not_allowed", "answer.phoneNotAllowed"],
		["unconfirmed", "home.folderAsk.unconfirmed"],
		["stale", undefined],
		["unknown", undefined],
	])("keeps the card while the computer still lists it after %s", async (what, problem) => {
		outcome(what);
		await open();
		await press("home.folderAsk.trust");
		expect(root.querySelector(".folder-ask")).not.toBeNull();
		expect(root.querySelector(".folder-ask [role=alert]")?.textContent).toBe(problem && t(problem));
	});

	it.each([
		["home.folderAsk.trust", "home.folderAsk.moveNotTrusted"],
		["home.folderAsk.dontTrust", "home.folderAsk.moveNotCancelled"],
	])("says of a move that it still waits, after %s failed", async (button, problem) => {
		native.hubOpen.mockResolvedValue(probe([{ ...asked, moves: true }]));
		outcome("refused");
		await open();
		await press(button);
		expect(root.querySelector(".folder-ask [role=alert]")?.textContent).toBe(t(problem));
	});

	it("asks again when an answered start comes back to wait", async () => {
		outcome("trusted");
		const read = async (questions: HubFolderQuestion[], forMs = 3_000) => {
			native.hubOpen.mockResolvedValue(probe(questions));
			await vi.advanceTimersByTimeAsync(forMs);
			await settle();
		};
		await open();
		await press("home.folderAsk.trust");
		await read([asked]);
		expect(root.querySelector(".folder-ask")).toBeNull();
		await read([]);
		await read([asked]);
		expect(root.querySelector(".folder-ask")).not.toBeNull();
		// It can come back before the phone ever read a list without it.
		await press("home.folderAsk.trust");
		await read([asked]);
		expect(root.querySelector(".folder-ask")).toBeNull();
		await read([asked], 10_000);
		expect(root.querySelector(".folder-ask")).not.toBeNull();
	});

	it("shows nothing from a computer that takes no answer", async () => {
		native.hubOpen.mockResolvedValue({ ...probe([asked]), folder_answer: false });
		await open();
		expect(root.querySelector(".folder-ask")).toBeNull();
	});
});
