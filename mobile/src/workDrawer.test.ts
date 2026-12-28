import { describe, expect, it, vi } from "vitest";
import { type RecentSource, recentList } from "@/lib/team/recentConversations";
import type { TeamRecentConversation } from "@/lib/team/teamModel";
import { flattenRows, type HubSessions } from "./allSessions";
import { t } from "./i18n";
import type { HubProbeSession } from "./ipc";
import { behindKey, conversationBehind, createWorkspace, waitingElsewhere, wideWorkspace } from "./workDrawer";
import type { WorkItem, WorkList } from "./workList";

const now = 1_700_000_000_000;

/** An agent on the hub `laptop`, on its computer "Alpha Mac". */
function agent(id: string, patch: Partial<HubProbeSession> = {}): HubProbeSession {
	return {
		session_id: `session-${id}`,
		session_name: `Agent ${id}`,
		workspace_id: "qa",
		session_class: "standalone",
		lifecycle: "ready",
		provider_id: "claude",
		runner_principal: "qa",
		runner_instance: "i",
		channel_epoch: "e",
		host_instance_id: "h",
		terminal_epoch: `epoch-${id}`,
		capabilities: [],
		ready: true,
		box_id: "this-laptop",
		box_label: "Alpha Mac",
		presentation: { displayState: "waiting", activityAt: now, kind: "agent", provider: "claude", agentId: `agent-${id}` },
		...patch,
	};
}

function rows(sessions: HubProbeSession[], reachable = true) {
	const hub: HubSessions = { hubId: "laptop", hubLabel: "Laptop hub", reachable, sessions };
	return flattenRows({ census: [], hubs: [hub] });
}

/** What the agent `login-fix` last said to the person, on the hub `laptop`. */
const said: RecentSource[] = [
	{
		id: "laptop",
		label: "Alpha Mac",
		reachable: true,
		readAtMs: now,
		rows: [
			{
				conversation: "cnv-login-fix",
				kind: "dm",
				with: [{ principal: "prn-login-fix", kind: "agent", agentId: "agent-login-fix", name: "login-fix" }],
				newest: { seq: 2, atMs: now, author: "prn-login-fix", text: "The login works again.", files: 0 },
				unread: 0,
				lastReadSeq: 2,
			} as TeamRecentConversation,
		],
	},
];

/** The key home keeps the one conversation in `said` under. */
const keyOfOnlyTalk = () => recentList(said)[0].key;

const ways = () => ({ openTalk: vi.fn(), openSession: vi.fn() });

describe("the conversation home stands over", () => {
	it("is none when no conversation was open", () => {
		expect(conversationBehind(undefined, said, rows([agent("a")]), ways())).toBeUndefined();
	});

	it("is a conversation its computer still lists, which the drawer's edge opens", () => {
		const open = ways();
		const behind = conversationBehind({ talk: keyOfOnlyTalk() }, said, [], open);
		expect(behind).toMatchObject({ title: "login-fix", machine: "Alpha Mac", chat: { kind: "talk" } });
		behind?.open();
		expect(open.openTalk).toHaveBeenCalledTimes(1);
		expect(open.openSession).not.toHaveBeenCalled();
	});

	it("is none once its computer no longer lists the conversation, so the app opens on the list", () => {
		expect(conversationBehind({ talk: keyOfOnlyTalk() }, [{ ...said[0], rows: [] }], [], ways())).toBeUndefined();
		expect(conversationBehind({ talk: keyOfOnlyTalk() }, undefined, [], ways())).toBeUndefined();
	});

	it("is none for a start that failed, also after the person removed its row", () => {
		const failedStart = { stage: "folder_not_trusted" as const, startFailedAtMs: now };
		const failed = [{ ...said[0], rows: said[0].rows.map((row) => ({ ...row, failedStart })) }];
		expect(conversationBehind({ talk: keyOfOnlyTalk() }, failed, [], ways())).toBeUndefined();
	});

	it("is an agent's terminal under its own name and computer, with no chat drawn", () => {
		const open = ways();
		const behind = conversationBehind({ hubId: "laptop", sessionId: "session-a" }, said, rows([agent("a")]), open);
		expect(behind).toMatchObject({ title: "Agent a", machine: "Alpha Mac" });
		expect(behind?.chat).toBeUndefined();
		behind?.open();
		expect(open.openSession).toHaveBeenCalledWith(expect.objectContaining({ kind: "hub", hubId: "laptop" }));
	});

	it("is an agent's chat where its session opens as a chat", () => {
		const ended = agent("a", { ready: false, lifecycle: "exited", last_conversation: true });
		const behind = conversationBehind({ hubId: "laptop", sessionId: "session-a" }, said, rows([ended]), ways());
		expect(behind?.chat).toMatchObject({
			kind: "agent-chat",
			source: { kind: "hub", id: "laptop", label: "Alpha Mac", boxId: "this-laptop" },
			session: { session_id: "session-a" },
		});
	});

	it("names the hub where the computer has no name", () => {
		const behind = conversationBehind(
			{ hubId: "laptop", sessionId: "session-a" },
			said,
			rows([agent("a", { box_label: "  " })]),
			ways(),
		);
		expect(behind?.machine).toBe("Laptop hub");
	});

	it("is none for a session that no longer opens, or one on another computer", () => {
		const ended = agent("a", { ready: false, lifecycle: "exited" });
		expect(conversationBehind({ hubId: "laptop", sessionId: "session-a" }, said, rows([ended]), ways()))
			.toBeUndefined();
		expect(conversationBehind({ hubId: "laptop", sessionId: "session-a" }, said, rows([agent("a")], false), ways()))
			.toBeUndefined();
		expect(conversationBehind({ hubId: "studio", sessionId: "session-a" }, said, rows([agent("a")]), ways()))
			.toBeUndefined();
	});
});

describe("behindKey", () => {
	it("changes with the conversation drawn behind, and is none without one", () => {
		const last = { hubId: "laptop", sessionId: "session-a" };
		const one = conversationBehind(last, said, rows([agent("a")]), ways());
		const renamed = conversationBehind(last, said, rows([agent("a", { session_name: "Agent b" })]), ways());
		expect(behindKey(last, one)).toBe(behindKey(last, conversationBehind(last, said, rows([agent("a")]), ways())));
		expect(behindKey(last, renamed)).not.toBe(behindKey(last, one));
		expect(behindKey(last, undefined)).toBeUndefined();
	});
});

describe("createWorkspace", () => {
	const conversation = (open = vi.fn()) => ({ title: "login-fix", machine: "Alpha Mac", open });

	it("keeps the conversation inert under the list, and its edge closes the list onto it", () => {
		const workspace = createWorkspace();
		const page = document.createElement("section");
		const open = vi.fn();
		workspace.showList(conversation(open), page);
		expect(page.inert).toBe(true);
		expect(page.getAttribute("aria-hidden")).toBe("true");
		const peek = workspace.node.querySelector<HTMLButtonElement>(".workspace__peek")!;
		expect(peek.getAttribute("aria-label")).toBe(t("work.peek", { name: "login-fix" }));
		peek.click();
		expect(open).toHaveBeenCalledTimes(1);
	});

	it("moves no page that stands on both screens, and lifts its cover as it opens", () => {
		const workspace = createWorkspace();
		const page = document.createElement("section");
		workspace.showScreen([page]);
		const moved = vi.fn();
		const watch = new MutationObserver(moved);
		watch.observe(workspace.node, { childList: true, subtree: true });
		workspace.showList(conversation(), page);
		workspace.showScreen([page]);
		const touched = watch.takeRecords().flatMap(({ addedNodes, removedNodes }) => [...addedNodes, ...removedNodes]);
		expect(touched).not.toContain(page);
		expect(page.inert).toBe(false);
		expect(page.hasAttribute("aria-hidden")).toBe(false);
		expect(workspace.node.querySelector(".workspace__peek")).toBeNull();
	});
});

describe("sliding the Work drawer", () => {
	/** The list, 350 px wide, over a conversation that `close` opens. */
	function stand(close: () => void | Promise<void>) {
		const { node, sidebar, showList, swipe } = createWorkspace();
		sidebar.append(document.createElement("pre"));
		Object.defineProperty(sidebar, "offsetWidth", { value: 350 });
		const redraw = () => showList({ title: "login-fix", machine: "Alpha Mac", open: close }, document.createElement("section"));
		redraw();
		swipe({ close });
		document.body.replaceChildren(node);
		return { redraw, workspace: node, peek: node.querySelector<HTMLButtonElement>(".workspace__peek")! };
	}

	function drawer() {
		const close = vi.fn();
		const { workspace, peek, redraw } = stand(close);
		return { workspace, peek, redraw, close, code: workspace.querySelector("pre")! };
	}

	function move(node: Element, type: string, x: number, at: number) {
		const event = new Event(type, { bubbles: true, cancelable: true });
		Object.defineProperties(event, {
			touches: { value: type === "touchend" ? [] : [{ clientX: x, clientY: 100 }] },
			timeStamp: { value: at },
		});
		node.dispatchEvent(event);
		return event.defaultPrevented;
	}

	it("follows left from the list or edge, reverses and cleans up on cancel", () => {
		const { workspace, code, peek, close } = drawer();
		move(code, "touchstart", 300, 0);
		expect(move(code, "touchmove", 170, 200)).toBe(true);
		// 130 px, less the 10 that only said which way it goes, of the list's 350.
		expect(Number(workspace.style.getPropertyValue("--work-progress"))).toBeCloseTo(1 - 120 / 350);
		move(code, "touchmove", 270, 300);
		expect(Number(workspace.style.getPropertyValue("--work-progress"))).toBeCloseTo(1 - 20 / 350);
		move(code, "touchcancel", 270, 350);
		expect(workspace.className).toBe("workspace workspace--drawer");
		expect(workspace.style.cssText).toBe("");
		expect(close).not.toHaveBeenCalled();
		move(peek, "touchstart", 370, 0);
		move(peek, "touchmove", 330, 40);
		move(peek, "touchend", 330, 50);
		expect(close).toHaveBeenCalledOnce();
	});

	it("follows the next touch after the row under the last one was drawn again", () => {
		const { workspace, code, peek, close, redraw } = drawer();
		move(code, "touchstart", 300, 0);
		move(code, "touchmove", 170, 200);
		// Its row is gone, so nothing says that this touch ended.
		redraw();
		expect(workspace.className).toBe("workspace workspace--drawer");
		move(peek, "touchstart", 370, 1000);
		expect(move(peek, "touchmove", 200, 1200)).toBe(true);
		move(peek, "touchend", 200, 1210);
		expect(close).toHaveBeenCalledOnce();
	});

	it("abandons a close on a second touch or a resize to two columns", () => {
		const { workspace, code, close } = drawer();
		const width = window.innerWidth;
		try {
			for (const interrupt of ["finger", "resize"]) {
				move(code, "touchstart", 300, 0);
				expect(move(code, "touchmove", 150, 160)).toBe(true);
				if (interrupt === "finger") {
					const event = new Event("touchmove", { bubbles: true });
					Object.defineProperty(event, "touches", { value: [{}, {}] });
					code.dispatchEvent(event);
				} else window.innerWidth = 840;
				expect(move(code, "touchmove", 80, 240)).toBe(false);
				move(code, "touchend", 80, 250);
				expect(workspace.style.cssText).toBe("");
				expect(workspace.className).toBe("workspace workspace--drawer");
				expect(close).not.toHaveBeenCalled();
			}
		} finally {
			window.innerWidth = width;
		}
	});

	it("ignores a tap on the invisible peek until the slide is cancelled", () => {
		const { code, peek, close } = drawer();
		move(code, "touchstart", 300, 0);
		move(code, "touchmove", 170, 200);
		peek.click();
		expect(close).not.toHaveBeenCalled();
		move(code, "touchcancel", 170, 210);
		peek.click();
		expect(close).toHaveBeenCalledOnce();
	});

	it("lets a closing drag start within a fractional pixel of the right edge", () => {
		const { code, close } = drawer();
		code.style.overflowX = "auto";
		Object.defineProperties(code, { scrollWidth: { value: 400 }, clientWidth: { value: 200 } });
		code.scrollLeft = 199.5;
		move(code, "touchstart", 300, 0);
		expect(move(code, "touchmove", 170, 200)).toBe(true);
		move(code, "touchend", 170, 220);
		expect(close).toHaveBeenCalledOnce();
	});

	it("lets a code scroller move left until it reaches its far end", () => {
		const { code, close } = drawer();
		code.style.overflowX = "scroll";
		Object.defineProperties(code, { scrollWidth: { value: 400 }, clientWidth: { value: 200 } });
		for (const left of [0, 200]) {
			code.scrollLeft = left;
			move(code, "touchstart", 300, 0);
			expect(move(code, "touchmove", 170, 200)).toBe(left === 200);
			move(code, "touchend", 170, 220);
		}
		expect(close).toHaveBeenCalledOnce();
	});

	it("removes the settling touch shield before awaiting an async commit", async () => {
		let release!: () => void;
		let settlingDuringCommit: boolean | undefined;
		const close = vi.fn(() => new Promise<void>((resolve) => {
			settlingDuringCommit = document.querySelector(".workspace")!.classList.contains("workspace--settling");
			release = resolve;
		}));
		const { workspace, peek } = stand(close);
		move(peek, "touchstart", 370, 0);
		move(peek, "touchmove", 330, 40);
		move(peek, "touchend", 330, 50);
		expect(close).toHaveBeenCalledOnce();
		expect(settlingDuringCommit).toBe(false);
		expect(workspace.classList.contains("workspace--settling")).toBe(false);
		release();
		await Promise.resolve();
		expect(workspace.classList.contains("workspace--sliding")).toBe(false);
	});

	it("leaves a newer slide alone when an older one's navigation ends late", async () => {
		let release!: () => void;
		const { node, showList, showScreen, swipe } = createWorkspace();
		const under = { title: "login-fix", machine: "Alpha Mac", open: () => {} };
		const page = document.createElement("section");
		showList(under, page);
		swipe({ close: () => new Promise<void>((resolve) => { release = resolve; }) });
		document.body.replaceChildren(node);
		move(node, "touchstart", 300, 0);
		move(node, "touchmove", 100, 200);
		move(node, "touchend", 100, 210);
		// The page landed, connecting, and is being swiped away again.
		showScreen([page]);
		swipe({ open: () => {} });
		move(page, "touchstart", 20, 300);
		move(page, "touchmove", 120, 500);
		release();
		await new Promise((resolve) => setTimeout(resolve, 0));
		expect(node.classList.contains("workspace--sliding")).toBe(true);
		expect(Number(node.style.getPropertyValue("--work-progress"))).toBeGreaterThan(0);
	});

	it("uses the 840px layout breakpoint even when the narrow sidebar has a box", () => {
		const { workspace, code, close } = drawer();
		Object.defineProperty(code.parentElement!, "getClientRects", { value: () => [new DOMRect()] });
		const width = window.innerWidth;
		try {
			window.innerWidth = 839;
			expect(wideWorkspace()).toBe(false);
			window.innerWidth = 840;
			expect(wideWorkspace()).toBe(true);
			move(code, "touchstart", 300, 0);
			expect(move(code, "touchmove", 170, 200)).toBe(false);
			move(code, "touchend", 170, 220);
			expect(close).not.toHaveBeenCalled();
			expect(workspace.style.cssText).toBe("");
		} finally {
			window.innerWidth = width;
		}
	});
});

describe("waitingElsewhere", () => {
	const item = (key: string, waits: boolean, patch: Partial<WorkItem> = {}): WorkItem => ({ key, waits, pinned: false, ...patch });
	const view = (hubId: string, sessionId: string) =>
		({ row: { sessionId, source: { kind: "hub", hubId } } }) as unknown as WorkItem["view"];

	it("counts the rows that wait, pinned or not, but the conversation open now", () => {
		const talk = item("talk", true, { talk: { key: "laptop\ncnv-1" } as WorkItem["talk"] });
		const session = item("session", true, { view: view("laptop", "session-a") });
		const list: WorkList = {
			top: [item("pinned", true, { pinned: true }), talk, session],
			groups: [{ key: "project:web", name: "web", items: [item("quiet", false)], under: new Set() }],
			others: [item("ended", true)],
			waiting: 3,
		};
		expect(waitingElsewhere(list, undefined)).toBe(3);
		expect(waitingElsewhere(list, { talk: "laptop\ncnv-1" })).toBe(2);
		expect(waitingElsewhere(list, { hubId: "laptop", sessionId: "session-a" })).toBe(2);
		expect(waitingElsewhere(list, { hubId: "studio", sessionId: "session-a" })).toBe(3);
	});
});
