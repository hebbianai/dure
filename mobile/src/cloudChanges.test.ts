// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { agentsEnglishTranslations as en } from "@/locales/en/agents";
import { agents as ko } from "@/locales/ko/agents";
import { shownItems } from "./agentChat";
import type { AgentChatItem } from "./agentChatItemWire";
import type { AgentChatTimeline } from "./agentChatTimelineWire";
import { type AgentChatController, type AgentChatViewOptions, createAgentChatView } from "./agentChatView";
import { allowRefusals } from "./allowRefusals";
import { cloudAnswers } from "./cloudChanges";
import { t } from "./i18n";
import type { AgentChatAction, AgentChatActionAnswer } from "./ipc";
import { NEW_CARD_HOLD_MS } from "./requestPress";
import { DEFAULT_SETTINGS_PREFERENCES, saveSettingsPreferences } from "./settingsPreferences";

const BRANCH = "codex/dure-1";
const waiting = {
	kind: "cloud_changes", sequence: 4, place: "waiting", branch: BRANCH, seen_by: "public",
} as const satisfies AgentChatItem;
const PUSH = "Push your changes to `codex/dure-1`.";
const TURN: readonly AgentChatItem[] = [
	{ kind: "message", sequence: 1, role: "user", text: "Fix the build" },
	{ kind: "message", sequence: 3, role: "agent", text: "Fixed.\n\nChanges not pushed." },
];

const timeline = (items: readonly AgentChatItem[], over: Partial<AgentChatTimeline> = {}): AgentChatTimeline => ({
	provider_id: "codex",
	items: [...items],
	older: null,
	history_complete: true,
	latest: 9,
	turn: null,
	live_text: null,
	pending: [],
	queued: [],
	...over,
});

let controller: AgentChatController | undefined;
/** What was answered stays while the app runs, so each test has its own agent. */
let agentId = "";
let agents = 0;

/** The chat of an agent whose computer sends `items`, and its question's
 * buttons once they take a press. */
async function shown(items: readonly AgentChatItem[], over: Partial<AgentChatViewOptions> = {}) {
	const act = vi.fn(async (_action: AgentChatAction): Promise<AgentChatActionAnswer> => ({ state: "done", delivery: "started" }));
	let presses = 0;
	const options: AgentChatViewOptions = {
		refusals: allowRefusals({ hubId: "hub", agentId: "agent", terminalEpoch: "epoch" }),
		cloudAnswers: cloudAnswers(localStorage, { hubId: "hub", agentId }),
		fetch: async () => ({ outcome: "timeline", timeline: timeline(items) }),
		act,
		copyText: async () => true,
		openLink: () => {},
		activePollMs: 60_000,
		idlePollMs: 60_000,
		actionId: () => `press-${++presses}`,
		...over,
	};
	controller = createAgentChatView(options);
	const container = document.createElement("div");
	document.body.append(container);
	controller.mount(container);
	controller.setVisible(true);
	await vi.advanceTimersByTimeAsync(NEW_CARD_HOLD_MS);
	const button = (key: string) =>
		[...container.querySelectorAll("button")].find((each) => each.textContent === t(key));
	const press = async (key: string) => {
		await vi.advanceTimersByTimeAsync(NEW_CARD_HOLD_MS);
		button(key)?.click();
		await vi.advanceTimersByTimeAsync(0);
	};
	return { act, button, container, press };
}

beforeEach(() => {
	localStorage.clear();
	saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language: "en" });
	agentId = `agent-${++agents}`;
	vi.useFakeTimers();
});
afterEach(() => {
	controller?.dispose();
	controller = undefined;
	document.body.replaceChildren();
	vi.useRealTimers();
});

describe("a cloud agent's changes on the phone (#4429)", () => {
	it("asks once whether to bring them here, and a yes is the person's own message", async () => {
		const { act, button, container, press } = await shown([...TURN, waiting]);
		expect(container.textContent).toContain(t("chat.cloudChanges.askPublic"));
		// Dure's own row says it, so the answer leaves its last line out.
		expect(container.textContent).not.toContain("Changes not pushed.");
		await press("chat.cloudChanges.bring");
		expect(act.mock.calls).toEqual([
			[{ kind: "send", actionId: "press-1", text: t("chat.cloudChanges.message", { branch: BRANCH }) }],
		]);
		// The computer has it, and its timeline doesn't show it yet.
		expect(button("chat.cloudChanges.bring")).toBeUndefined();
		expect(container.textContent).toContain(t("chat.cloudChanges.stays"));
	});

	it("remembers Not now, for these changes only", async () => {
		const first = await shown([...TURN, waiting]);
		await first.press("chat.cloudChanges.notNow");
		expect(first.act).not.toHaveBeenCalled();
		expect(first.button("chat.cloudChanges.notNow")).toBeUndefined();
		controller?.dispose();
		const again = await shown([...TURN, waiting]);
		expect(again.button("chat.cloudChanges.bring")).toBeUndefined();
		expect(again.container.textContent).toContain(t("chat.cloudChanges.stays"));
		controller?.dispose();
		const later = await shown([...TURN, waiting, { kind: "message", sequence: 5, role: "user", text: "More" }, { ...waiting, sequence: 6 }]);
		expect(later.button("chat.cloudChanges.bring")).toBeDefined();
	});

	it("asks again where the message did not go, and a press without an answer stays the same press", async () => {
		const answers: AgentChatActionAnswer[] = [{ state: "unknown" }, { state: "refused", code: "unavailable" }, { state: "done", delivery: "started" }];
		const act = vi.fn(async (_action: AgentChatAction) => answers.shift());
		const { container, press } = await shown([...TURN, waiting], { act });
		await press("chat.cloudChanges.bring");
		expect(container.textContent).toContain(t("agentChat.uncertain"));
		expect(container.querySelector("textarea")?.value).toBe("");
		await press("chat.cloudChanges.bring");
		await press("chat.cloudChanges.bring");
		// The refusal says nothing of the first press, which may have arrived.
		expect(act.mock.calls.map(([action]) => action.actionId)).toEqual(["press-1", "press-1", "press-1"]);
	});

	it("sends anew after a refusal of the message itself", async () => {
		const answers: AgentChatActionAnswer[] = [{ state: "refused", code: "rejected" }, { state: "refused", code: "unavailable" }, { state: "done", delivery: "started" }];
		const act = vi.fn(async (_action: AgentChatAction) => answers.shift());
		const { press } = await shown([...TURN, waiting], { act });
		for (let at = 0; at < 3; at += 1) await press("chat.cloudChanges.bring");
		expect(act.mock.calls.map(([action]) => action.actionId)).toEqual(["press-1", "press-2", "press-3"]);
	});

	it("finds a press again that was on its way when the chat was left, in the words it went with", async () => {
		let arrive = (_answer: AgentChatActionAnswer) => {};
		const act = vi.fn((_action: AgentChatAction) => new Promise<AgentChatActionAnswer>((resolve) => { arrive = resolve; }));
		const left = await shown([...TURN, waiting], { act });
		await left.press("chat.cloudChanges.bring");
		controller?.dispose();
		const again = await shown([...TURN, waiting]);
		expect(again.button("chat.cloudChanges.bring")).toBeUndefined();
		arrive({ state: "unknown" });
		await vi.advanceTimersByTimeAsync(0);
		controller?.dispose();
		// The computer refuses an ID that comes with other words.
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language: "ko" });
		const later = await shown([...TURN, waiting], { actionId: () => "another" });
		await later.press("chat.cloudChanges.bring");
		expect(t("chat.cloudChanges.message", { branch: BRANCH })).not.toBe(PUSH);
		expect(later.act.mock.calls).toEqual([[{ kind: "send", actionId: "press-1", text: PUSH }]]);	});

	it("takes Not now where nothing can be kept", async () => {
		const storage = { getItem: () => null, setItem: () => { throw new Error("full"); } };
		const { button, press } = await shown([...TURN, waiting], { cloudAnswers: cloudAnswers(storage, { hubId: "hub", agentId }) });
		await press("chat.cloudChanges.notNow");
		expect(button("chat.cloudChanges.notNow")).toBeUndefined();
	});

	it("asks nothing once the conversation went on, while a turn runs, or after the agent ended", async () => {
		const wentOn: AgentChatItem = { kind: "message", sequence: 5, role: "user", text: "Thanks" };
		const closed = document.createElement("p");
		for (const [items, over] of [
			[[...TURN, waiting, wentOn], {}],
			[[...TURN, waiting], { fetch: async () => ({ outcome: "timeline", timeline: timeline([...TURN, waiting], { turn: { turn_id: "turn-2" } }) }) }],
			[[...TURN, waiting], { fetch: async () => ({ outcome: "timeline", timeline: timeline([...TURN, waiting], { queued: [{ preview: "Next" }] }) }) }],
			[[...TURN, waiting], { closed }],
		] as [AgentChatItem[], Partial<AgentChatViewOptions>][]) {
			const { button, container } = await shown(items, over);
			expect(button("chat.cloudChanges.bring")).toBeUndefined();
			expect(container.textContent).toContain(t("chat.cloudChanges.stays"));
			controller?.dispose();
		}
	});

	it("names the branch that has them, and draws nothing for a place it doesn't know", async () => {
		const at = (place: string, sequence: number) => ({ ...waiting, sequence, place }) as AgentChatItem;
		const { container } = await shown([...TURN, at("here", 5), at("archived", 6), at("own_commits", 7)]);
		const rows = [...container.querySelectorAll(".chat__branch")].map((each) => each.closest(".chat__summary")?.textContent?.trim());
		expect(rows).toEqual([
			t("chat.cloudChanges.here", { branch: BRANCH }),
			t("chat.cloudChanges.ownCommits", { branch: BRANCH }),
		]);
		// A long name breaks only after a slash.
		const name = container.querySelector(".chat__branch");
		expect([...(name?.children ?? [])].map((each) => (each.tagName === "WBR" ? "|" : each.textContent)).join("")).toMatch(/^codex\/\|dure-1/);
	});

	it.each(["en", "ko"] as const)("shows the desktop address warning under the branch in %s", async (language) => {
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
		const desktop = language === "en" ? en : ko;
		const commits = ["a".repeat(40), "b".repeat(64), "c".repeat(40)];
		const one = { repository: "public", count: 1, commits: commits.slice(0, 1) } as const;
		const many = { repository: "partners", count: 5, commits };
		const { container } = await shown([
			{ ...waiting, place: "here", address_warning: one },
			{ ...waiting, sequence: 5, place: "checked_out", address_warning: many } as AgentChatItem,
			{ ...waiting, sequence: 6, address_warning: one },
		]);
		const rows = [...container.querySelectorAll(".chat__summary-words")];
		const words = (row: Element) => [...row.children].map((child) => child.textContent);
		expect(words(rows[0])).toEqual([
			t("chat.cloudChanges.here", { branch: BRANCH }),
			[
				desktop["agents.chat.cloudAddress.one"].replace("{ids}", "aaaaaaaa"),
				desktop["agents.chat.cloudAddress.public"],
				desktop["agents.chat.cloudAddress.recovery"],
			].join(" "),
		]);
		expect(words(rows[1])).toEqual([
			t("chat.cloudChanges.checkedOut", { branch: BRANCH }),
			[
				desktop["agents.chat.cloudAddress.many"].replace("{count}", "5").replace("{ids}", "aaaaaaaa, bbbbbbbb, cccccccc, …"),
				desktop["agents.chat.cloudAddress.unknown"],
				desktop["agents.chat.cloudAddress.recovery"],
			].join(" "),
		]);
		expect(rows[0].querySelector("button")).toBeNull();
		expect(rows[2].textContent).toContain(t("chat.cloudChanges.askPublic"));
		expect(rows[2].textContent).not.toContain("aaaaaaaa");
	});

	it.each(["en", "ko"] as const)("names the internal audience for a full hexadecimal ID in %s", async (language) => {
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
		const desktop = language === "en" ? en : ko;
		const { container } = await shown([{
			...waiting, place: "here",
			address_warning: { repository: "internal", count: 1, commits: ["12ABCdef".repeat(8)] },
		}]);
		const warning = container.querySelector(".chat__cloud-warning")?.textContent;
		expect(warning).toContain("12ABCdef");
		expect(warning).toContain(desktop["agents.chat.cloudAddress.internal"]);
	});

	it("keeps just the branch for a missing, private or broken address warning", async () => {
		const id = "a".repeat(40);
		const valid = { repository: "internal", count: 1, commits: [id] } as const;
		const warnings = [
			undefined, { ...valid, repository: "private" as const }, { ...valid, count: 0 },
			{ ...valid, count: 1.5 }, { ...valid, count: Number.MAX_SAFE_INTEGER + 1 },
			{ ...valid, commits: [] }, { ...valid, commits: [id, id] },
			{ ...valid, commits: ["a".repeat(39)] }, { ...valid, commits: ["g".repeat(64)] },
			{ ...valid, commits: ["redacted@example.invalid"] },
		];
		const { container } = await shown(warnings.map((address_warning, sequence) => ({
			...waiting, sequence, place: "here", address_warning,
		})));
		expect([...container.querySelectorAll(".chat__summary")].map((row) => row.textContent))
			.toEqual(warnings.map(() => t("chat.cloudChanges.here", { branch: BRANCH })));
	});

	it("leaves out an answer that was only the line about them", () => {
		const only: AgentChatItem = { kind: "message", sequence: 3, role: "agent", text: "Changes not pushed." };
		expect(shownItems([TURN[0], only, waiting])).toEqual([TURN[0], waiting]);
		// Without Dure's row the line stands.
		expect(shownItems([TURN[0], only])).toEqual([TURN[0], only]);
	});
});
