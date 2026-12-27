import { describe, expect, it, vi } from "vitest";
import { type RecentSource, recentList } from "@/lib/team/recentConversations";
import type { TeamRecentConversation } from "@/lib/team/teamModel";
import { flattenRows, type HubSessions } from "./allSessions";
import { t } from "./i18n";
import type { HubProbeSession } from "./ipc";
import { behindKey, conversationBehind, drawerParts, waitingElsewhere } from "./workDrawer";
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

describe("drawerParts", () => {
	it("keeps the conversation inert under the list, and its edge closes the list onto it", () => {
		const page = document.createElement("section");
		const open = vi.fn();
		const { behind, peek } = drawerParts(page, "login-fix", open);
		expect(behind.inert).toBe(true);
		expect(behind.getAttribute("aria-hidden")).toBe("true");
		expect(behind.contains(page)).toBe(true);
		expect(peek.getAttribute("aria-label")).toBe(t("work.peek", { name: "login-fix" }));
		(peek as HTMLButtonElement).click();
		expect(open).toHaveBeenCalledTimes(1);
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
