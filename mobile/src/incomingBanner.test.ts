import { afterEach, describe, expect, it, vi } from "vitest";
import { PROVIDERS } from "@/lib/agents/providerCatalog";
import type { RecentListRow } from "@/lib/team/recentConversations";
import { t } from "./i18n";
import { createIncomingBanner, nextIncoming, PLAIN_CARD_MS, renderIncoming } from "./incomingBanner";
import type { HubProbeSession } from "./ipc";
import { compactTime } from "./relativeTime";
import { projectWork, type WorkItem, workItems } from "./workList";
import { needsYouKey } from "./workWaits";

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

/** A Work row, including the cases where no conversation has ever arrived. */
function agent(id: string, state: "blocked" | "input" | "error" | "working" = "blocked", options: {
	at?: number | null;
	attention?: string;
	terminalOnly?: boolean;
	epoch?: string;
	lead?: boolean;
	offline?: boolean;
	chat?: string;
} = {}): WorkItem {
	const session: HubProbeSession = {
		session_id: `session-${id}`, session_name: id, workspace_id: "qa", session_class: "standalone",
		lifecycle: "ready", provider_id: "claude", runner_principal: "qa", runner_instance: "i", channel_epoch: "e",
		host_instance_id: "h", terminal_epoch: options.epoch ?? "one", capabilities: [], ready: true,
		box_id: "this-laptop", box_label: "Alpha Mac", approval_answer: !options.terminalOnly, agent_chat: !!options.chat,
		presentation: {
			displayState: state, kind: "agent", agentId: id, activityAt: options.at === null ? undefined : options.at ?? NOW,
			...(options.lead && { waitsForLead: true }),
			...(options.attention && { approval: { attentionId: options.attention,
				request: { toolName: "Bash", summary: "pnpm test", choices: ["approve", "deny"], whole: true } } }),
		},
	};
	return workItems(projectWork({
		census: [], layout: { desktop_order: [], placements: {} },
		hubs: [{ hubId: "laptop", hubLabel: "Alpha Mac", reachable: !options.offline, sessions: [session] }],
		chatPending: options.chat ? { [session.session_id]: [{ kind: "permission", request_id: options.chat, whole: true }] } : {},
	}).list)[0]!;
}

/** `item`, its conversation now asking the person a question. */
function asking(item: WorkItem): WorkItem {
	const talk = item.talk!;
	return { ...item, talk: { ...talk, row: { ...talk.row, asking: 1 } } };
}

describe("nextIncoming", () => {
	it("baselines existing waits, ignores the lead's and non-waiting rows, and takes the newest person's request", () => {
		const old = agent("old");
		const first = nextIncoming(undefined, [old], open("a"), NOW);
		expect(first.incoming).toBeUndefined();
		const lead = agent("lead", "input", { lead: true });
		expect(lead.asksLead).toBeDefined();
		const ignored = [old, lead, { ...agent("ended"), waits: false }];
		expect(nextIncoming(first.heard, ignored, open("a"), NOW).incoming).toBeUndefined();
		const question = agent("lead", "input", { at: NOW + 1 });
		expect(nextIncoming(first.heard, [...ignored, question, agent("b")], open("a"), NOW).incoming).toBe(question);
	});

	it("takes a request from a computer whose clock runs behind once this foreground saw it not waiting, or waiting for another", () => {
		const behind = (attention: string, at = NOW - 30_000) => agent("birch", "blocked", { attention, at });
		const working = nextIncoming(undefined, [agent("birch", "working")], open("a"), NOW).heard;
		const first = nextIncoming(working, [behind("1")], open("a"), NOW);
		expect(first.incoming?.key).toBe(behind("1").key);
		expect(nextIncoming(first.heard, [behind("1")], open("a"), NOW).incoming).toBeUndefined();
		expect(nextIncoming(first.heard, [behind("2", NOW - 25_000)], open("a"), NOW).incoming?.key).toBe(behind("2").key);
		// Away since that read: it may have begun meanwhile, so it brings no card.
		expect(nextIncoming(working, [behind("1")], open("a"), NOW + 60_000).incoming).toBeUndefined();
	});

	it("matches the open conversation, agent and session in either direction, scoped to their computer", () => {
		const heard = nextIncoming(undefined, [], undefined, NOW).heard;
		const self = agent("self", "input");
		const other = agent("other");
		const talk = talkItem("self", "self", 2, 1);
		const merged = { ...self, talk: talk.talk };
		for (const current of [open("self"), { hubId: "laptop", sessionId: "session-self" }]) {
			expect(nextIncoming(heard, [other, merged], current, NOW).incoming).toBe(other);
		}
		expect(nextIncoming(heard, [self], { ...open("self"), agentId: "self", place: "laptop" }, NOW).incoming).toBeUndefined();
		expect(nextIncoming(heard, [other, asking(talk)], { hubId: "laptop", sessionId: "self" }, NOW).incoming).toBe(other);
		expect(nextIncoming(heard, [self], { hubId: "studio", sessionId: "session-self" }, NOW).incoming).toBe(self);
	});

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
		const openSession = vi.fn();
		const answers: Record<string, { attentionId: string; state: "sent" }> = {};
		const banner = createIncomingBanner({
			root,
			items: () => items,
			open: () => current,
			over: () => (beside ? undefined : (ssh ?? current?.talk)),
			openTalk,
			openSession,
			answers: () => ({ approvalAnswers: answers }),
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
			openSession,
			answers,
			say: (next: WorkItem[]) => {
				items = next;
				banner.heard();
			},
			show,
		};
	}

	it("shows and announces the resume question even with an earlier message in the conversation", () => {
		const { say, root } = setup();
		const item = agent("birch", "input");
		const card = { ...item.card!, resumeChoice: { attentionId: "resume-7", choices: ["summary"] as const, remember: false } };
		say([{ ...item, card, talk: talkItem("birch", "birch", 2, 0).talk }]);
		const question = t("home.resumeChoice.question", { provider: PROVIDERS.claude.label });
		expect(root.querySelector(".incoming__words")?.textContent).toBe(question);
		expect(document.querySelector(".incoming__said")?.textContent).toBe(`birch: ${question}`);
	});

	it("takes down an approval as soon as Work has its answer, before the next catalog", () => {
		const { say, root, answers } = setup();
		const item = agent("birch", "blocked", { attention: "7" });
		say([item]);
		expect(root.querySelector(".incoming")).not.toBeNull();
		answers[needsYouKey(item.card!)] = { attentionId: "7", state: "sent" };
		say([item]);
		expect(root.querySelector(".incoming")).toBeNull();
	});

	it.each([
		["blocked", "home.needsYou.approval"], ["input", "home.needsYou.input"], ["error", "agents.chat.lifecycle.turn_failed"],
	] as const)("opens a row in state %s without a talk, showing what it waits for and since when", (state, words) => {
		const { say, root, openSession } = setup();
		const item = agent("birch", state);
		vi.setSystemTime(NOW + 120_000);
		say([item]);
		expect(root.querySelector(".incoming__card--waits .incoming__name")?.textContent).toBe("birch");
		expect(root.querySelector(".incoming__time")?.textContent).toBe(compactTime(NOW, Date.now()));
		expect(root.querySelector(".incoming__words")?.textContent).toBe(t(words));
		expect(document.querySelector(".incoming__said")?.textContent).toBe(`birch: ${t(words)}`);
		root.querySelector<HTMLButtonElement>(".incoming__open")?.click();
		expect(openSession).toHaveBeenCalledWith(item.view!.row.source);
	});

	it.each(["ssh", "chat"])("follows the Work row of a %s agent without a conversation", (kind) => {
		const { say, root, openSession } = setup();
		const item = agent("birch", "blocked", { chat: kind === "chat" ? "permission" : undefined });
		const { row } = item.view!;
		const source = kind === "ssh"
			? { kind: "ssh" as const, serverId: "build", serverLabel: "Build", reachable: true, session: row.source.session }
			: row.source;
		const view = { ...item.view!, row: { ...row, source } };
		say([{ ...item, view, card: { ...item.card!, view } }]);
		expect(root.querySelector(".incoming__open")).not.toBeNull();
		root.querySelector<HTMLButtonElement>(".incoming__open")?.click();
		expect(openSession).toHaveBeenCalledWith(source);
	});

	it("keeps a dismissal across rereads, missing rows and reconnects, then accepts another attention ID or epoch", () => {
		const { say, root, show } = setup();
		const first = agent("birch", "blocked", { attention: "7" });
		expect(first.card?.approval?.attentionId).toBe("7");
		say([first]);
		expect(root.querySelector(".incoming")).not.toBeNull();
		root.querySelector<HTMLButtonElement>(".incoming__grip")?.click();
		show(open("a"));
		say([agent("birch", "blocked", { attention: "7", at: NOW + 1 })]);
		expect(root.querySelector(".incoming")).toBeNull();
		say([]);
		say([first]);
		expect(root.querySelector(".incoming")).toBeNull();
		say([agent("birch", "working")]);
		say([agent("birch", "blocked", { attention: "8" })]);
		expect(root.querySelector(".incoming")).not.toBeNull();
		root.querySelector<HTMLButtonElement>(".incoming__grip")?.click();
		say([agent("birch", "blocked", { attention: "8", epoch: "two" })]);
		expect(root.querySelector(".incoming")).not.toBeNull();
	});

	it("uses a carried attention ID even when only the terminal can answer it", () => {
		const { say, root } = setup();
		const request = (attention: string) => agent("birch", "blocked", { attention, terminalOnly: true });
		say([request("one")]);
		root.querySelector<HTMLButtonElement>(".incoming__grip")?.click();
		say([request("two")]);
		expect(root.querySelector(".incoming")).not.toBeNull();
	});

	it("recognizes a Chat request when the timeline fills in its ID and shows the next ID once", () => {
		const { say, root } = setup();
		say([agent("birch")]);
		expect(root.querySelector(".incoming")).not.toBeNull();
		root.querySelector<HTMLButtonElement>(".incoming__grip")?.click();
		say([agent("birch", "blocked", { chat: "one" })]);
		expect(root.querySelector(".incoming")).toBeNull();
		say([agent("birch", "blocked", { chat: "two" })]);
		expect(root.querySelector(".incoming")).not.toBeNull();
	});

	it("uses the wait start or, without one, a transition out of and back into waiting", () => {
		const { say, root } = setup();
		for (const at of [NOW, null]) {
			say([agent("birch", "working")]);
			say([agent("birch", "error", { at })]);
			expect(root.querySelector(".incoming")).not.toBeNull();
			root.querySelector<HTMLButtonElement>(".incoming__grip")?.click();
			say([agent("birch", "error", { at })]);
			expect(root.querySelector(".incoming")).toBeNull();
			if (at !== null) say([agent("birch", "error", { at: NOW + 1 })]);
			else {
				say([agent("birch", "working")]);
				say([agent("birch", "error", { at })]);
			}
			expect(root.querySelector(".incoming")).not.toBeNull();
		}
	});

	it("drops an answered request even with unread words, or when the agent leaves", () => {
		const { say, root } = setup();
		const talk = talkItem("birch", "birch", 1, 1, NOW - 1);
		say([{ ...agent("birch"), talk: talk.talk }]);
		expect(root.querySelector(".incoming")).not.toBeNull();
		say([talk]);
		expect(root.querySelector(".incoming")).toBeNull();
		say([agent("birch", "input", { at: NOW + 1 })]);
		expect(root.querySelector(".incoming")).not.toBeNull();
		say([]);
		expect(root.querySelector(".incoming")).toBeNull();
	});

	it("keeps a swiped request dismissed even if its words arrive later", () => {
		const { say, root } = setup();
		const wait = agent("birch");
		say([wait]);
		const card = root.querySelector(".incoming__card")!;
		expect(card).not.toBeNull();
		for (const [type, clientY] of [["touchstart", 100], ["touchmove", 60], ["touchend", 60]] as const) {
			card.dispatchEvent(new TouchEvent(type, { touches: [{ clientY } as Touch] }));
		}
		expect(root.querySelector(".incoming")).toBeNull();
		say([{ ...wait, talk: talkItem("birch", "birch", 2, 1).talk }]);
		expect(root.querySelector(".incoming")).toBeNull();
	});

	it("prefers a wait to plain news, replaces it only with a newer wait and never restores the older one", () => {
		const { say, root } = setup();
		const first = agent("birch", "input", { at: NOW + 2 });
		const name = () => root.querySelector(".incoming__name")?.textContent;
		say([first, talkItem("c", "cedar", 1, 1, NOW + 3)]);
		expect(name()).toBe("birch");
		say([first, talkItem("c", "cedar", 2, 1, NOW + 4), agent("older")]);
		expect(name()).toBe("birch");
		say([first, asking(talkItem("c", "cedar", 3, 1, NOW + 5))]);
		expect(name()).toBe("cedar");
		say([first]);
		expect(root.querySelector(".incoming")).toBeNull();
	});

	it.each([true, false])("combines the message and wait in place, speaking once (message first: %s)", (messageFirst) => {
		const { say, root, show, openTalk } = setup();
		const wait = agent("birch");
		const message = talkItem("birch", "birch", 2, 1, NOW + 60_000);
		say([messageFirst ? message : wait]);
		const card = root.querySelector(".incoming__card");
		expect(card).not.toBeNull();
		const region = document.querySelector(".incoming__said")!;
		const spoken = region.firstChild;
		expect(region.textContent).toBe(messageFirst ? "birch: birch says 2" : `birch: ${t("home.needsYou.approval")}`);
		vi.setSystemTime(NOW + 120_000);
		say([{ ...wait, talk: message.talk }]);
		expect(root.querySelector(".incoming__card--waits")).toBe(card);
		expect(root.querySelector(".incoming__words")?.textContent).toBe("birch says 2");
		expect(root.querySelector(".incoming__time")?.textContent).toBe(compactTime(NOW, Date.now()));
		show(open("a"));
		say([{ ...wait, talk: talkItem("birch", "birch", 2, 0, NOW, "Edited").talk }]);
		vi.advanceTimersByTime(PLAIN_CARD_MS * 2);
		expect(root.querySelectorAll(".incoming")).toHaveLength(1);
		expect(region.firstChild).toBe(spoken);
		expect(document.querySelectorAll(".incoming__said")).toHaveLength(1);
		root.querySelector<HTMLButtonElement>(".incoming__open")?.click();
		expect(openTalk).toHaveBeenCalledWith(expect.objectContaining({ key: message.talk!.key }));
	});

	it("shows new waits over a lone terminal and consumes those seen on or beside the list", () => {
		const { say, root, show } = setup();
		show(undefined);
		say([agent("list")]);
		expect(root.querySelector(".incoming")).toBeNull();
		show(open("a"), { beside: true });
		say([agent("wide")]);
		expect(root.querySelector(".incoming")).toBeNull();
		show(undefined, { ssh: "build" });
		say([agent("list"), agent("wide")]);
		expect(root.querySelector(".incoming")).toBeNull();
		say([agent("terminal")]);
		expect(root.querySelector(".incoming__name")?.textContent).toBe("terminal");
	});

	it("does not infer an undated transition across a foreground or connectivity gap", () => {
		const { say, root } = setup();
		const idle = agent("birch", "working");
		const waiting = agent("birch", "blocked", { at: null });
		say([idle]);
		hidden = true;
		document.dispatchEvent(new Event("visibilitychange"));
		vi.setSystemTime(NOW + 100);
		hidden = false;
		document.dispatchEvent(new Event("visibilitychange"));
		say([waiting]);
		expect(root.querySelector(".incoming")).toBeNull();
		say([idle]);
		say([agent("birch", "working", { offline: true })]);
		say([waiting]);
		expect(root.querySelector(".incoming")).toBeNull();
		say([idle]);
		say([waiting]);
		expect(root.querySelector(".incoming")).not.toBeNull();
	});

	it("ignores waits from before the foreground and on reconnect, then shows one begun since", () => {
		const { say, root } = setup();
		const old = agent("birch", "blocked", { at: NOW + 5 });
		hidden = true;
		document.dispatchEvent(new Event("visibilitychange"));
		say([agent("hidden")]);
		vi.setSystemTime(NOW + 100);
		hidden = false;
		document.dispatchEvent(new Event("visibilitychange"));
		say([old]);
		expect(root.querySelector(".incoming")).toBeNull();
		const fresh = agent("birch", "blocked", { at: NOW + 101 });
		say([fresh]);
		expect(root.querySelector(".incoming")).not.toBeNull();
		say([agent("birch", "blocked", { offline: true })]);
		expect(root.querySelector(".incoming")).toBeNull();
		say([fresh]);
		expect(root.querySelector(".incoming")).toBeNull();
		say([agent("birch", "blocked", { at: NOW + 102 })]);
		expect(root.querySelector(".incoming")).not.toBeNull();
	});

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
