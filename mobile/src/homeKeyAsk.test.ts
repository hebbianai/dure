import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HubProbe } from "./ipc";
import type { HubKeyAsk, KeyAskWire } from "./keyAskWire";

const native = vi.hoisted(() => ({
	hubList: vi.fn(),
	hubLayouts: vi.fn(),
	listServers: vi.fn(),
	takeSessionCensus: vi.fn(),
	hubOpen: vi.fn(),
	hubSshKeyAnswer: vi.fn(),
	pushActivations: vi.fn(),
	pushAlertActions: vi.fn(),
}));
const biometric = vi.hoisted(() => ({ authenticate: vi.fn() }));
vi.mock("./ipc", () => ({ ipc: native }));
vi.mock("./keyAskWire", () => ({ keyAskCommands: { hubSshKeyAnswer: native.hubSshKeyAnswer } }));
vi.mock("@tauri-apps/plugin-biometric", () => ({
	checkStatus: () => Promise.resolve({ isAvailable: true }),
	authenticate: biometric.authenticate,
}));

import type { HubSessions } from "./allSessions";
import { startApp } from "./app";
import { type ApprovalGate, createApprovalGate } from "./approvalGate";
import { keyAskCards, keyAskKey, type KeyAskCard, readableName } from "./homeKeyAsk";
import { answerHomeAsk, type HomeAskAnswers, type HomeAskPort } from "./homeAsk";
import { homeKeyAsk } from "./homeKeyAskAnswer";
import { renderComputerAsks } from "./workWaits";
import { t } from "./i18n";
import { NEW_CARD_HOLD_MS } from "./requestPress";
import {
	DEFAULT_SETTINGS_PREFERENCES,
	saveSettingsPreferences,
} from "./settingsPreferences";

const FINGERPRINT = "SHA256:x80AO2xVZ5LZayXYSMt7RXjxipgrIW+ISwM7oACcd2A";

function ask(patch: Partial<HubKeyAsk> = {}): HubKeyAsk {
	return {
		host_id: "host-1",
		host_label: "Build box",
		name: "[db.example]:2222",
		key_type: "ssh-ed25519",
		fingerprint: FINGERPRINT,
		since: "2026-12-15T03:01:00Z",
		asked_by: "builder-2",
		plain: true,
		...patch,
	};
}

function hub(id: string, asks: HubKeyAsk[], reachable = true): HubSessions {
	return { hubId: id, hubLabel: `Mac ${id}`, reachable, sessions: [], keyAsks: asks };
}

const answerHomeKeyAsk = (card: KeyAskCard, accept: boolean, port: HomeAskPort) =>
	answerHomeAsk(homeKeyAsk, card, accept, port);

const buttonsOf = (root: ParentNode) =>
	[...root.querySelectorAll(".key-ask button")].map((button) => button.textContent);

describe("keyAskCards", () => {
	it("lists the keys of computers that answer now, newest first", () => {
		const cards = keyAskCards([
			hub("a", [ask({ since: "2026-12-15T03:00:00Z" })]),
			hub("b", [ask({ host_id: "host-2", since: "2026-12-15T03:02:00Z" })]),
			hub("gone", [ask({ host_id: "host-3", since: "2026-12-15T03:05:00Z" })], false),
			{ hubId: "older", hubLabel: "Older", reachable: true, sessions: [] },
		]);
		expect(cards.map((card) => [card.hubId, card.ask.host_id])).toEqual([
			["b", "host-2"],
			["a", "host-1"],
		]);
	});

	it("names each ask by its computer and all four of its facts", () => {
		const card = (patch: Partial<HubKeyAsk>): KeyAskCard => ({ hubId: "a", hubLabel: "A", ask: ask(patch) });
		const keys = new Set([
			keyAskKey(card({})),
			keyAskKey(card({ since: "2026-12-15T03:02:00Z" })),
			keyAskKey(card({ fingerprint: "SHA256:other" })),
			keyAskKey(card({ name: "db" })),
			keyAskKey(card({ host_id: "host-2" })),
			keyAskKey({ ...card({}), hubId: "b" }),
		]);
		expect(keys.size).toBe(6);
	});
});

describe("the key card", () => {
	/** The keys as home draws them above its rows, or nothing when none
	 * waits. */
	const draw = (asks: HubKeyAsk[], answers: HomeAskAnswers = {}, answerKey = vi.fn()) => {
		const keys = { cards: keyAskCards([hub("a", asks)]), answers };
		const cards = renderComputerAsks({ keys, folders: { cards: [], answers: {} } }, { answerKey });
		const list = document.createElement("ul");
		list.className = "work-rows";
		list.dataset.list = "keys";
		list.append(...cards);
		document.body.replaceChildren(...(cards.length ? [list] : []));
		return cards.length ? list : undefined;
	};

	it("shows the server, its key in full and who asked, and offers Decline and Accept", () => {
		const section = draw([ask()]);
		const card = section?.querySelector(".key-ask");
		expect(card?.querySelector(".work-approval__agent")?.textContent).toBe("Build box");
		expect(card?.querySelector(".work-approval__where")?.textContent).toBe("Mac a");
		expect(card?.querySelector(".key-ask__name")?.textContent).toBe("[db.example]:2222");
		expect(card?.querySelector(".key-ask__fingerprint")?.textContent).toBe(FINGERPRINT);
		expect(card?.textContent).toContain(t("home.keyAsk.keyType", { type: "ssh-ed25519" }));
		expect(card?.textContent).toContain(t("home.keyAsk.askedBy", { name: "builder-2" }));
		expect(card?.textContent).toContain(t("home.keyAsk.effect"));
		expect(buttonsOf(document)).toEqual([t("home.keyAsk.decline"), t("home.keyAsk.accept")]);
	});

	it("names a server with no label as people read its address, and keeps the known_hosts name in the block", () => {
		const section = draw([ask({ host_label: null, asked_by: null })]);
		expect(section?.querySelector(".work-approval__agent")?.textContent).toBe("db.example:2222");
		expect(section?.querySelector(".key-ask__name")?.textContent).toBe("[db.example]:2222");
		expect(section?.querySelector(".key-ask__asker")).toBeNull();
	});

	it.each([
		["[db.example]:2222", "db.example:2222"],
		["db.example", "db.example"],
		["[2001:db8::1]:2222", "[2001:db8::1]:2222"],
		["build-alias", "build-alias"],
	])("reads %s as %s", (name, shown) => {
		expect(readableName(name)).toBe(shown);
	});

	it("sends a key the computer's card asks twice about to the computer: Decline only", () => {
		draw([ask({ plain: false })]);
		expect(document.body.textContent).toContain(t("home.keyAsk.checkOnComputer"));
		expect(buttonsOf(document)).toEqual([t("home.keyAsk.decline")]);
	});

	it("offers the same answers whoever asked", () => {
		draw([ask({ asked_by: "someone-else" })]);
		const named = buttonsOf(document);
		draw([ask({ asked_by: null })]);
		expect(buttonsOf(document)).toEqual(named);
	});

	it("offers Decline alone once the computer refused the key or wants a closer look", () => {
		const card = keyAskCards([hub("a", [ask()])])[0]!;
		for (const problem of ["home.keyAsk.notTrusted", "home.keyAsk.onComputer"]) {
			draw([ask()], { [keyAskKey(card)]: { state: "failed", problem } });
			expect(buttonsOf(document)).toEqual([t("home.keyAsk.decline")]);
			expect(document.querySelector(".key-ask__effect")).toBeNull();
		}
		// An answer that never reached the computer may be given again.
		draw([ask()], { [keyAskKey(card)]: { state: "failed", problem: "home.keyAsk.failed" } });
		expect(buttonsOf(document)).toEqual([t("home.keyAsk.decline"), t("home.keyAsk.accept")]);
	});

	it("still offers Accept to a phone the person can allow meanwhile", () => {
		const card = keyAskCards([hub("a", [ask()])])[0]!;
		draw([ask()], { [keyAskKey(card)]: { state: "failed", problem: "answer.phoneNotAllowed" } });
		expect(buttonsOf(document)).toEqual([t("home.keyAsk.decline"), t("home.keyAsk.accept")]);
	});

	it("says why an answer did not land, and leaves once one did", () => {
		const card = keyAskCards([hub("a", [ask()])])[0]!;
		draw([ask()], { [keyAskKey(card)]: { state: "failed", problem: "home.keyAsk.notTrusted" } });
		expect(document.querySelector(".needs-you__problem")?.textContent).toBe(t("home.keyAsk.notTrusted"));
		expect(draw([ask()], { [keyAskKey(card)]: { state: "sent" } })).toBeUndefined();
	});
});

describe("answerHomeKeyAsk", () => {
	const card: KeyAskCard = { hubId: "a", hubLabel: "A", ask: ask() };
	function port(send: (...args: unknown[]) => Promise<unknown>) {
		let answers: HomeAskAnswers = {};
		const admitted: boolean[] = [];
		return {
			answers: () => answers,
			update: (next: HomeAskAnswers) => {
				answers = next;
			},
			gate: (accept: boolean): ApprovalGate => {
				admitted.push(accept);
				native.hubSshKeyAnswer.mockImplementation(send);
				return createApprovalGate({ enabled: () => false, confirm: vi.fn(), refused: vi.fn() });
			},
			admitted,
			now: () => answers,
		};
	}
	const result = (outcome: string) => async () => ({ hub_ssh_key_answer_version: 1, outcome });

	it("sends the exact ask and reads the computer again once it landed", async () => {
		const send = vi.fn(result("accepted"));
		const answering = port(send);
		expect(await answerHomeKeyAsk(card, true, answering)).toBe(true);
		expect(send).toHaveBeenCalledWith("a", card.ask, true);
		expect(answering.admitted).toEqual([true]);
		expect(answering.now()[keyAskKey(card)]).toEqual({ state: "sent" });
	});

	it("never offers an accept of a key that isn't plain", async () => {
		const send = vi.fn(result("accepted"));
		const answering = port(send);
		expect(await answerHomeKeyAsk({ ...card, ask: ask({ plain: false }) }, true, answering)).toBe(false);
		expect(send).not.toHaveBeenCalled();
		expect(await answerHomeKeyAsk({ ...card, ask: ask({ plain: false }) }, false, answering)).toBe(true);
		expect(answering.admitted).toEqual([false]);
	});

	it.each([
		["check_on_computer", true, "home.keyAsk.onComputer", true],
		["refused", true, "home.keyAsk.notTrusted", false],
		["not_unknown", true, "home.keyAsk.notTrusted", false],
		["refused", false, "home.keyAsk.notKept", false],
	])("words %s itself (accept %s)", async (outcome, accept, problem, readAgain) => {
		const answering = port(vi.fn(result(outcome)));
		expect(await answerHomeKeyAsk(card, accept, answering)).toBe(readAgain);
		expect(answering.now()[keyAskKey(card)]).toEqual({ state: "failed", problem });
	});

	it("sends the person to the app from a phone they have not allowed yet", async () => {
		const refused = { ...(await result("check_on_computer")()), phone_not_allowed: true };
		const answering = port(vi.fn(async () => refused));
		await answerHomeKeyAsk(card, true, answering);
		expect(answering.now()[keyAskKey(card)]).toEqual({ state: "failed", problem: "answer.phoneNotAllowed" });
	});

	it("takes the card away once the answer landed, and reads the computer again", async () => {
		for (const outcome of ["accepted", "declined", "already_trusted"]) {
			const answering = port(vi.fn(result(outcome)));
			expect(await answerHomeKeyAsk(card, outcome !== "declined", answering)).toBe(true);
			expect(answering.now()[keyAskKey(card)]).toEqual({ state: "sent" });
		}
	});

	it("leaves the card as it was when the answer may not have landed, and reads the computer again", async () => {
		for (const outcome of ["stale", "unknown"]) {
			const answering = port(vi.fn(result(outcome)));
			expect(await answerHomeKeyAsk(card, false, answering)).toBe(true);
			// Still waiting under the same name and time, it is shown again.
			expect(answering.now()[keyAskKey(card)]).toBeUndefined();
		}
	});

	it("says the answer did not reach the computer when sending failed", async () => {
		const answering = port(vi.fn(async () => Promise.reject(new Error("unreachable"))));
		expect(await answerHomeKeyAsk(card, true, answering)).toBe(false);
		expect(answering.now()[keyAskKey(card)]).toEqual({ state: "failed", problem: "home.keyAsk.failed" });
	});
});

describe("answering a key from home", () => {
	const paired = { id: "qa-hub", box_label: "QA computer", endpoint: "qa", relay_offered: true };
	function probe(asks: HubKeyAsk[]): HubProbe & KeyAskWire {
		return {
			...paired,
			device_label: "QA phone",
			sessions: [],
			layout_note: null,
			direct_pairing: null,
			direct_pairing_error: null,
			unreachable: [],
			layout: { desktop_order: ["QA"], placements: {} },
			ssh_key_asks: asks,
			ssh_key_answer: true,
		};
	}
	async function settle(): Promise<void> {
		for (let i = 0; i < 5; i += 1) {
			await vi.dynamicImportSettled();
			for (let tick = 0; tick < 20; tick += 1) await Promise.resolve();
		}
	}
	let root: HTMLElement;
	let dispose: (() => void) | undefined;
	const press = (label: string) => {
		const found = [...root.querySelectorAll(".key-ask button")].find((button) => button.textContent === label);
		if (!found) throw new Error(`Missing ${label}: ${root.textContent}`);
		vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
		(found as HTMLButtonElement).click();
	};

	beforeEach(() => {
		vi.useFakeTimers();
		vi.clearAllMocks();
		localStorage.clear();
		// The approval setting is off: an accept asks for the owner all the same.
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, approvalBiometric: false });
		Object.defineProperty(document, "visibilityState", { configurable: true, value: "visible" });
		native.hubList.mockResolvedValue([paired]);
		native.hubLayouts.mockResolvedValue({});
		native.listServers.mockResolvedValue({ version: 3, servers: [] });
		native.takeSessionCensus.mockResolvedValue([]);
		native.hubOpen.mockResolvedValue(probe([ask()]));
		native.hubSshKeyAnswer.mockResolvedValue({ hub_ssh_key_answer_version: 1, outcome: "accepted" });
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

	it("accepts only past the owner check, even with the approval setting off", async () => {
		dispose = startApp(root);
		await settle();
		press(t("home.keyAsk.accept"));
		await settle();
		expect(biometric.authenticate).toHaveBeenCalledTimes(1);
		expect(biometric.authenticate.mock.calls[0]?.[0]).toBe(t("home.keyAsk.ownerReason"));
		expect(native.hubSshKeyAnswer).toHaveBeenCalledWith("qa-hub", ask(), true);
		expect(root.querySelector(".key-ask")).toBeNull();
	});

	it("asks for the owner again on each accept", async () => {
		// The first answer never reaches the computer, so Accept stays.
		native.hubSshKeyAnswer.mockRejectedValueOnce(new Error("unreachable"));
		dispose = startApp(root);
		await settle();
		press(t("home.keyAsk.accept"));
		await settle();
		press(t("home.keyAsk.accept"));
		await settle();
		expect(biometric.authenticate).toHaveBeenCalledTimes(2);
		expect(native.hubSshKeyAnswer).toHaveBeenCalledTimes(2);
	});

	it("accepts nothing on a phone with no passcode, and says to set one or use the computer", async () => {
		biometric.authenticate.mockRejectedValue({ code: "passcodeNotSet", message: "Passcode not set" });
		dispose = startApp(root);
		await settle();
		press(t("home.keyAsk.accept"));
		await settle();
		expect(native.hubSshKeyAnswer).not.toHaveBeenCalled();
		expect(root.querySelector(".toast--destructive")?.textContent).toBe(t("home.keyAsk.noOwnerCheck"));
	});

	it("names a cancelled or failed check as the key's, and sends nothing", async () => {
		for (const [rejection, said] of [
			["userCancel", "home.keyAsk.ownerCancelled"],
			[{ code: "authenticationFailed", message: "Face not recognized" }, "home.keyAsk.ownerFailed"],
		] as const) {
			dispose?.();
			biometric.authenticate.mockRejectedValueOnce(rejection);
			dispose = startApp(root);
			await settle();
			press(t("home.keyAsk.accept"));
			await settle();
			expect(native.hubSshKeyAnswer).not.toHaveBeenCalled();
			expect(root.querySelector(".toast--destructive")?.textContent).toBe(t(said));
		}
	});

	it("declines past the approval sheet while the approval setting is on", async () => {
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, approvalBiometric: true });
		native.hubSshKeyAnswer.mockResolvedValue({ hub_ssh_key_answer_version: 1, outcome: "declined" });
		dispose = startApp(root);
		await settle();
		press(t("home.keyAsk.decline"));
		await settle();
		expect(biometric.authenticate).toHaveBeenCalledTimes(1);
		expect(biometric.authenticate.mock.calls[0]?.[0]).toBe(t("approval.biometricRequired"));
		expect(native.hubSshKeyAnswer).toHaveBeenCalledWith("qa-hub", ask(), false);
	});

	it("declines without a sheet while the approval setting is off", async () => {
		native.hubSshKeyAnswer.mockResolvedValue({ hub_ssh_key_answer_version: 1, outcome: "declined" });
		dispose = startApp(root);
		await settle();
		press(t("home.keyAsk.decline"));
		await settle();
		expect(biometric.authenticate).not.toHaveBeenCalled();
		expect(native.hubSshKeyAnswer).toHaveBeenCalledWith("qa-hub", ask(), false);
	});

	it("shows nothing from a computer that takes no answer", async () => {
		native.hubOpen.mockResolvedValue({ ...probe([ask()]), ssh_key_answer: false });
		dispose = startApp(root);
		await settle();
		expect(root.querySelector(".key-ask")).toBeNull();
	});
});
