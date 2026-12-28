// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AgentChatItem } from "./agentChatItemWire";
import type { AgentChatTimeline } from "./agentChatTimelineWire";
import { cloudAnswers } from "./cloudChanges";
import { t } from "./i18n";
import type { AgentChatTimelineAnswer } from "./ipc";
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
	const post = vi.fn<TalkCloudPort["post"]>(async () => undefined);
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
		post,
		changed,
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
	return { changed, follow, opened, post, press, read };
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

	it("posts one message into the conversation for a yes, and the agent's own chat counts it", async () => {
		const { follow, opened, post, press } = open();
		await follow();
		await press("chat.cloudChanges.bring");
		expect(post.mock.calls).toEqual([
			[t("chat.cloudChanges.message", { branch: "codex/dure-1" }), expect.any(String)],
		]);
		expect(opened.card()).toBeUndefined();
		expect(cloudAnswers(localStorage, { hubId: "hub", agentId }).has(WAITING as never)).toBe(true);
	});

	it("goes with Not now", async () => {
		const { follow, opened, post, press } = open();
		await follow();
		await press("chat.cloudChanges.notNow");
		expect(post).not.toHaveBeenCalled();
		expect(opened.card()).toBeUndefined();
	});

	it("stands again with the reason where the message did not go, and a lost answer keeps the press's name", async () => {
		const post = vi.fn<TalkCloudPort["post"]>()
			.mockResolvedValueOnce({ why: "Not confirmed", unsure: true })
			.mockResolvedValueOnce(undefined);
		const { follow, opened, press } = open({ post });
		await follow();
		await press("chat.cloudChanges.bring");
		expect(opened.card()?.querySelector("[role=alert]")?.textContent).toBe("Not confirmed");
		await press("chat.cloudChanges.bring");
		expect(opened.card()).toBeUndefined();
		expect(post.mock.calls[1][1]).toBe(post.mock.calls[0][1]);
	});

	it("keeps why a message didn't go off the next question", async () => {
		let fail = (_why: { why: string; unsure: boolean }) => {};
		const post = vi.fn<TalkCloudPort["post"]>(() => new Promise((resolve) => { fail = resolve; }));
		const read = vi.fn(async () => said([WAITING]));
		const { follow, opened, press } = open({ post, read });
		await follow();
		await press("chat.cloudChanges.bring");
		await follow({ displayState: "working" });
		fail({ why: "Not confirmed", unsure: true });
		read.mockResolvedValue(said([{ ...WAITING, sequence: 8 } as AgentChatItem]));
		await follow({ displayState: "waiting", activityAt: 2 });
		expect(opened.card()).toBeDefined();
		expect(opened.card()?.querySelector("[role=alert]")).toBeNull();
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
