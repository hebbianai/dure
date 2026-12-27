import { afterEach, describe, expect, it, vi } from "vitest";
import type { RecentListRow } from "@/lib/team/recentConversations";
import { t } from "./i18n";
import { createIncomingBanner, nextIncoming, PLAIN_CARD_MS, renderIncoming } from "./incomingBanner";
import type { WorkItem } from "./workList";

const NOW = 1_700_000_000_000;

/** The person's conversation `id` with the agent `name`, its newest message `seq` at `atMs`. */
function talkItem(id: string, name: string, seq: number, unread: number, atMs = NOW, text = `${name} says ${seq}`): WorkItem {
	const talk = {
		key: JSON.stringify(["laptop", id]),
		source: { id: "laptop", label: "Alpha Mac", reachable: true, readAtMs: atMs, rows: [] },
		row: {
			conversation: id,
			kind: "dm",
			with: [{ principal: `principal-${id}`, kind: "agent", agentId: id, name }],
			newest: { seq, atMs, author: `principal-${id}`, text, files: 0 },
			unread,
			lastReadSeq: seq - unread,
		},
	} as unknown as RecentListRow;
	return { key: talk.key, talk, waits: unread > 0, atMs, pinned: false };
}

const open = (id: string) => ({ talk: JSON.stringify(["laptop", id]) });

/** `item`, its conversation now asking the person a question. */
function asking(item: WorkItem): WorkItem {
	const talk = item.talk!;
	return { ...item, talk: { ...talk, row: { ...talk.row, asking: 1 } } };
}

describe("nextIncoming", () => {
	it("takes the first read as where things stand, with nothing come", () => {
		const next = nextIncoming(undefined, [talkItem("a", "atlas", 3, 1)], undefined, 0);
		expect(next.incoming).toBeUndefined();
		expect([...next.heard]).toEqual([[JSON.stringify(["laptop", "a"]), 3]]);
	});

	it("names the latest unread message that came since, from a conversation other than the one open", () => {
		const heard = nextIncoming(undefined, [talkItem("a", "atlas", 1, 0), talkItem("b", "birch", 1, 0)], undefined, 0).heard;
		const items = [talkItem("a", "atlas", 2, 1, NOW + 10), talkItem("b", "birch", 2, 1, NOW + 20), talkItem("c", "cedar", 1, 1, NOW + 5)];
		expect(nextIncoming(heard, items, open("x"), NOW).incoming?.key).toBe(JSON.stringify(["laptop", "b"]));
		expect(nextIncoming(heard, items, open("b"), NOW).incoming?.key).toBe(JSON.stringify(["laptop", "a"]));
	});

	it("leaves out what was read, what was heard already, and what came while the app was away", () => {
		const heard = nextIncoming(undefined, [talkItem("a", "atlas", 2, 1)], undefined, 0).heard;
		expect(nextIncoming(heard, [talkItem("a", "atlas", 2, 1)], undefined, NOW).incoming).toBeUndefined();
		expect(nextIncoming(heard, [talkItem("a", "atlas", 3, 0)], undefined, NOW).incoming).toBeUndefined();
		expect(nextIncoming(heard, [talkItem("a", "atlas", 3, 2, NOW - 1)], undefined, NOW).incoming).toBeUndefined();
	});
});

describe("renderIncoming", () => {
	/** A touch of one finger at height `y`. */
	const touch = (target: EventTarget, type: string, y: number) => {
		const event = new Event(type, { bubbles: true });
		Object.defineProperty(event, "touches", { value: type === "touchend" ? [] : [{ clientX: 100, clientY: y }] });
		target.dispatchEvent(event);
	};

	it("says who wrote, when and what, opens its conversation on a tap and goes from its grip", () => {
		const actions = { open: vi.fn(), dismiss: vi.fn() };
		const card = renderIncoming(talkItem("a", "atlas lead", 2, 1, NOW, "Skip rows without a date?"), NOW, actions);
		expect(card.querySelector(".incoming__name")?.textContent).toBe("atlas lead");
		expect(card.querySelector(".incoming__words")?.textContent).toBe("Skip rows without a date?");
		expect(card.querySelector(".incoming__time")?.textContent).not.toBe("");
		card.querySelector<HTMLButtonElement>(".incoming__open")?.click();
		expect(actions.open).toHaveBeenCalledOnce();
		const grip = card.querySelector<HTMLButtonElement>(".incoming__grip");
		expect(grip?.getAttribute("aria-label")).toBe(t("work.incoming.dismiss"));
		grip?.click();
		expect(actions.dismiss).toHaveBeenCalledOnce();
	});

	it("wears the waiting amber only for a question or an approval, not for a plain message", () => {
		const actions = { open: vi.fn(), dismiss: vi.fn() };
		const waits = (item: WorkItem) =>
			renderIncoming(item, NOW, actions).querySelector(".incoming__card")?.classList.contains("incoming__card--waits");
		const plain = talkItem("a", "docs lead", 2, 1, NOW, "The help pages are published.");
		expect(waits(plain)).toBe(false);
		expect(waits(asking(plain))).toBe(true);
		expect(waits({ ...plain, card: {} as WorkItem["card"] })).toBe(true);
	});

	it("goes on a swipe up, and stays after a small one or one down", () => {
		const actions = { open: vi.fn(), dismiss: vi.fn() };
		const card = renderIncoming(talkItem("a", "atlas", 2, 1), NOW, actions).querySelector<HTMLElement>(".incoming__card")!;
		for (const [to, gone] of [[110, false], [90, false], [60, true]] as const) {
			touch(card, "touchstart", 100);
			touch(card, "touchmove", to);
			expect(card.style.transform).toBe(to < 100 ? `translateY(${to - 100}px)` : "");
			touch(card, "touchend", to);
			expect(card.style.transform).toBe("");
			expect(actions.dismiss).toHaveBeenCalledTimes(gone ? 1 : 0);
		}
	});
});

describe("createIncomingBanner", () => {
	let hidden = false;
	Object.defineProperty(document, "visibilityState", { configurable: true, get: () => (hidden ? "hidden" : "visible") });
	const made: { dispose(): void }[] = [];
	afterEach(() => {
		for (const banner of made.splice(0)) banner.dispose();
		hidden = false;
		vi.useRealTimers();
	});

	/** A conversation screen as both kinds draw it: the header first. */
	function screen(root: HTMLElement): void {
		const page = document.createElement("section");
		page.className = "session";
		const header = document.createElement("header");
		header.className = "session__header";
		page.append(header, document.createElement("main"));
		root.replaceChildren(page);
	}

	function setup() {
		vi.useFakeTimers({ now: NOW });
		const root = document.createElement("div");
		screen(root);
		let items = [talkItem("a", "atlas", 1, 0, NOW - 100), talkItem("b", "birch", 1, 0, NOW - 100)];
		// The talk open, an SSH host's terminal open instead, and the list beside it in a wide window.
		let current: { talk: string } | undefined = open("a");
		let ssh: string | undefined;
		let beside = false;
		const openTalk = vi.fn();
		const banner = createIncomingBanner({
			root,
			items: () => items,
			open: () => current,
			over: () => (beside ? undefined : (ssh ?? current?.talk)),
			openTalk,
		});
		made.push(banner);
		banner.heard();
		const show = (next: { talk: string } | undefined, how: { ssh?: string; beside?: boolean } = {}) => {
			current = next;
			ssh = how.ssh;
			beside = how.beside ?? false;
			screen(root);
			banner.place();
		};
		return {
			root,
			banner,
			openTalk,
			say: (next: WorkItem[]) => {
				items = next;
				banner.heard();
			},
			show,
		};
	}

	it("shows what came under the header of the conversation open, again after a redraw, and opens it", () => {
		const { root, say, show, openTalk } = setup();
		expect(root.querySelector(".incoming")).toBeNull();
		say([talkItem("a", "atlas", 1, 0), talkItem("b", "birch", 2, 1, NOW + 5)]);
		expect(root.querySelector(".session__header + .incoming .incoming__name")?.textContent).toBe("birch");
		show(open("a"));
		expect(root.querySelector(".session__header + .incoming .incoming__card--entering")).toBeNull();
		root.querySelector<HTMLButtonElement>(".incoming__open")?.click();
		expect(openTalk).toHaveBeenCalledWith(expect.objectContaining({ key: JSON.stringify(["laptop", "b"]) }));
		show(open("b"));
		expect(root.querySelector(".incoming")).toBeNull();
	});

	it("puts a plain card away by itself after a while, and keeps one that waits for the person", () => {
		const { root, say } = setup();
		say([talkItem("a", "atlas", 1, 0), talkItem("b", "birch", 2, 1, NOW + 5)]);
		vi.advanceTimersByTime(PLAIN_CARD_MS - 1);
		expect(root.querySelector(".incoming")).not.toBeNull();
		vi.advanceTimersByTime(1);
		expect(root.querySelector(".incoming")).toBeNull();
		say([talkItem("a", "atlas", 1, 0), asking(talkItem("b", "birch", 3, 2, NOW + 6))]);
		vi.advanceTimersByTime(PLAIN_CARD_MS * 3);
		expect(root.querySelector(".incoming__card--waits .incoming__name")?.textContent).toBe("birch");
		// A plain card that follows starts its own while.
		say([talkItem("a", "atlas", 1, 0), talkItem("b", "birch", 4, 3, NOW + 7)]);
		vi.advanceTimersByTime(PLAIN_CARD_MS - 1);
		expect(root.querySelector(".incoming")).not.toBeNull();
		vi.advanceTimersByTime(1);
		expect(root.querySelector(".incoming")).toBeNull();
	});

	it("says a card once as it comes, in a region the screen's redraws leave alone", () => {
		const { say, show, banner } = setup();
		say([talkItem("a", "atlas", 1, 0), talkItem("b", "birch", 2, 1, NOW + 5, "Skip rows?")]);
		const region = document.querySelector(".incoming__said");
		expect(region?.getAttribute("aria-live")).toBe("polite");
		expect(region?.textContent).toBe("birch: Skip rows?");
		show(open("a"));
		expect(document.querySelectorAll(".incoming__said")).toHaveLength(1);
		expect(document.querySelector(".incoming [aria-live], .incoming [role]")).toBeNull();
		banner.dispose();
		expect(document.querySelector(".incoming__said")).toBeNull();
	});

	it("shows over an SSH host's terminal, and not while the list shows beside the conversation", () => {
		const { root, say, show } = setup();
		show(undefined, { ssh: "ssh-terminal" });
		say([talkItem("a", "atlas", 1, 0), talkItem("b", "birch", 2, 1, NOW + 5)]);
		expect(root.querySelector(".incoming .incoming__name")?.textContent).toBe("birch");
		show(open("a"), { beside: true });
		say([talkItem("a", "atlas", 1, 0), talkItem("b", "birch", 3, 2, NOW + 6)]);
		expect(root.querySelector(".incoming")).toBeNull();
	});

	it("goes when another conversation opens, or when what it said is read elsewhere", () => {
		const { root, say, show } = setup();
		say([talkItem("a", "atlas", 1, 0), talkItem("b", "birch", 2, 1, NOW + 5)]);
		show(open("c"));
		expect(root.querySelector(".incoming")).toBeNull();
		say([talkItem("a", "atlas", 1, 0), talkItem("b", "birch", 3, 2, NOW + 6)]);
		expect(root.querySelector(".incoming")).not.toBeNull();
		say([talkItem("a", "atlas", 1, 0), talkItem("b", "birch", 3, 0, NOW + 6)]);
		expect(root.querySelector(".incoming")).toBeNull();
	});

	it("shows nothing over the list, and drops the card when the conversation is left or dismissed", () => {
		const { root, say, show } = setup();
		show(undefined);
		say([talkItem("a", "atlas", 1, 0), talkItem("b", "birch", 2, 1, NOW + 5)]);
		expect(root.querySelector(".incoming")).toBeNull();
		show(open("a"));
		say([talkItem("a", "atlas", 1, 0), talkItem("b", "birch", 3, 2, NOW + 6)]);
		root.querySelector<HTMLButtonElement>(".incoming__grip")?.click();
		expect(root.querySelector(".incoming")).toBeNull();
		show(open("a"));
		expect(root.querySelector(".incoming")).toBeNull();
	});

	it("shows nothing for what came while the app was away, only what comes once it is in front", () => {
		const { root, say } = setup();
		hidden = true;
		document.dispatchEvent(new Event("visibilitychange"));
		vi.setSystemTime(NOW + 60_000);
		hidden = false;
		document.dispatchEvent(new Event("visibilitychange"));
		// Sent while the app was away, and read once it came back: it was a push.
		say([talkItem("a", "atlas", 1, 0), talkItem("b", "birch", 2, 1, NOW + 30_000)]);
		expect(root.querySelector(".incoming")).toBeNull();
		say([talkItem("a", "atlas", 1, 0), talkItem("b", "birch", 3, 2, NOW + 60_001)]);
		expect(root.querySelector(".incoming .incoming__name")?.textContent).toBe("birch");
		hidden = true;
		document.dispatchEvent(new Event("visibilitychange"));
		expect(root.querySelector(".incoming")).toBeNull();
	});
});
