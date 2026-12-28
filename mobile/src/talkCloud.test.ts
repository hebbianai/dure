// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AgentChatItem } from "./agentChatItemWire";
import type { AgentChatTimeline } from "./agentChatTimelineWire";
import { cloudAnswers } from "./cloudChanges";
import { t } from "./i18n";
import type { AgentChatActionAnswer, AgentChatTimelineAnswer } from "./ipc";
import { NEW_CARD_HOLD_MS } from "./requestPress";
import { createTalkCloud, type TalkCloud, type TalkCloudPort } from "./talkCloud";

const WAITING: AgentChatItem = {
	kind: "cloud_changes", sequence: 4, place: "waiting", branch: "codex/dure-1", seen_by: "public",
};
const said = (items: AgentChatItem[], turn: AgentChatTimeline["turn"] = null): AgentChatTimelineAnswer => ({
	outcome: "timeline",
	timeline: { provider_id: "codex", items, history_complete: true, latest: 9, turn, pending: [], queued: [] },
});

let agents = 0;
let agentId = "";
let cloud: TalkCloud | undefined;

/** The conversation of an agent that rests; `listed` changes how it is listed. */
function open(over: Partial<TalkCloudPort> = {}) {
	let row = { provider: "codex", displayState: "waiting", activityAt: 1, reachable: true };
	const read = vi.fn(async () => said([WAITING]));
	const act = vi.fn(async (): Promise<AgentChatActionAnswer> => ({ state: "done", delivery: "started" }));
	const changed = vi.fn();
	const port = {
		agent: () => ({
			...row,
			row: { source: {
				kind: "hub", hubId: "hub", reachable: row.reachable,
				session: { agent_chat: true, box_id: "box", session_id: agentId, terminal_epoch: "epoch" },
			} },
		}),
		read,
		act,
		changed,
		approvalGate: () => { throw new Error("a message needs no approval"); },
		storage: localStorage,
		...over,
	} as unknown as TalkCloudPort;
	const opened = createTalkCloud(port);
	cloud = opened;
	const follow = async (patch: Partial<typeof row> = {}, shown = true) => {
		row = { ...row, ...patch };
		opened.follow(shown);
		await vi.advanceTimersByTimeAsync(0);
	};
	const press = async (key: string) => {
		opened.card();
		await vi.advanceTimersByTimeAsync(NEW_CARD_HOLD_MS);
		const card = opened.card();
		document.body.replaceChildren(...(card ? [card] : []));
		[...document.querySelectorAll("button")].find((each) => each.textContent === t(key))?.click();
		await vi.advanceTimersByTimeAsync(0);
	};
	return { act, changed, follow, opened, press, read };
}

beforeEach(() => {
	localStorage.clear();
	agentId = `talk-${++agents}`;
	vi.useFakeTimers();
});
afterEach(() => {
	cloud?.dispose();
	document.body.replaceChildren();
	vi.useRealTimers();
});

describe("the question about a cloud agent's changes in its conversation (#4429)", () => {
	it("stands once the agent rests, and says who would see the branch", async () => {
		const { follow, opened, read } = open();
		await follow({ displayState: "working" });
		await follow({ displayState: "waiting" }, false);
		expect(read).not.toHaveBeenCalled();
		await follow();
		await follow();
		expect(read).toHaveBeenCalledTimes(1);
		expect(opened.card()?.textContent).toContain(t("chat.cloudChanges.askPublic"));
		// It works again: its next turn may be about something else.
		await follow({ displayState: "working" });
		expect(opened.card()).toBeUndefined();
	});

	it("reads nothing of an agent without a cloud, or on a computer that is away", async () => {
		const { follow, read } = open();
		await follow({ provider: "claude" });
		await follow({ provider: "codex", reachable: false });
		expect(read).not.toHaveBeenCalled();
	});

	it("sends one message for a yes, and the agent's own chat counts it", async () => {
		const { act, follow, opened, press } = open();
		await follow();
		await press("chat.cloudChanges.bring");
		expect(act).toHaveBeenCalledTimes(1);
		expect(act.mock.calls[0]).toEqual([
			expect.anything(),
			{ hubId: "hub", target: { boxId: "box", agentId }, terminalEpoch: "epoch" },
			expect.objectContaining({ kind: "send", text: t("chat.cloudChanges.message", { branch: "codex/dure-1" }) }),
		]);
		expect(opened.card()).toBeUndefined();
		expect(cloudAnswers(localStorage, { hubId: "hub", agentId }).has(WAITING as never)).toBe(true);
	});

	it("goes with Not now", async () => {
		const { act, follow, opened, press } = open();
		await follow();
		await press("chat.cloudChanges.notNow");
		expect(act).not.toHaveBeenCalled();
		expect(opened.card()).toBeUndefined();
	});

	it("stands again with the reason where the message did not go", async () => {
		const act = vi.fn(async (): Promise<AgentChatActionAnswer> => ({ state: "refused", code: "unavailable" }));
		const { follow, opened, press } = open({ act });
		await follow();
		await press("chat.cloudChanges.bring");
		expect(opened.card()?.querySelector("[role=alert]")?.textContent).toBe(t("agentChat.refused.unavailable"));
	});

	it("reads again after a read that failed, with the next list", async () => {
		const read = vi.fn<() => Promise<AgentChatTimelineAnswer>>()
			.mockRejectedValueOnce(new Error("away"))
			.mockResolvedValueOnce({ outcome: "refused", code: "unavailable" })
			.mockResolvedValue(said([WAITING]));
		const { follow, opened } = open({ read });
		await follow();
		await follow();
		expect(opened.card()).toBeUndefined();
		await follow();
		expect(opened.card()).toBeDefined();
	});
});
