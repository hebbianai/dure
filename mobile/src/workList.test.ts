import { describe, expect, it, vi } from "vitest";
import { type RecentSource, recentKey } from "@/lib/team/recentConversations";
import type { TeamRecentConversation } from "@/lib/team/teamModel";
import type { CensusModel } from "./censusView";
import cases from "@/lib/work/finishedAgents.cases.json";
import { changeRow, noChoices } from "@/lib/work/workSections";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { workConversationList, type WorkConversationRow } from "@/lib/work/conversationList";
import { readHostAnswer } from "@/lib/team/client/contract";
import { sessionPresentation } from "@/lib/hub/sessionPresentation";
import { keepDraft } from "./personalKept";
import type { HubSessions } from "./allSessions";
import type { HubProbeSession } from "./ipc";
import {
	projectWork,
	finishedWorkRows,
	searchWork,
	type WorkItem,
	type WorkList,
	workItemAway,
	workItemName,
	workItemOpens,
	workItems,
	workItemWords,
	workItemWorks,
	workRowState,
	workScopes,
} from "./workList";
import { waitingElsewhere } from "./workDrawer";
import { heldAccounts, oneOfEachAccount } from "./hostAccounts";
import { agentWay, createHomeListing } from "./homeListing";
import { type HomeRow, openRequests } from "./homeProjection";
import { rowStateWords } from "./homeSessionRow";
import { t } from "./i18n";
import { talkAskCard } from "./talkAsk";

const now = 1_700_000_000_000;
const MINUTE = 60_000;

interface AgentOptions {
	readonly minutes?: number;
	readonly manager?: string;
	readonly pinned?: boolean;
	readonly project?: string;
	readonly patch?: Partial<HubProbeSession>;
}

/** An agent its computer names, in `displayState`, last active `minutes` ago. */
function agent(id: string, displayState: string, options: AgentOptions = {}): HubProbeSession {
	const { minutes = 60, manager, pinned, project = "Atlas", patch = {} } = options;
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
		...patch,
		presentation: {
			displayState: displayState as never,
			activityAt: now - minutes * MINUTE,
			projectName: project,
			kind: "agent",
			provider: "claude",
			agentId: `agent-${id}`,
			...(pinned ? { pinned: true } : {}),
			...(manager ? { managerAgentId: `agent-${manager}` } : {}),
			...patch.presentation,
		},
	};
}

interface TalkOptions {
	readonly unread?: number;
	readonly asking?: number;
	readonly files?: number;
	/** The agent the conversation is with, when not `agent-${id}`. */
	readonly with?: string;
	/** The newest words are the person's own. */
	readonly mine?: boolean;
}

/** What agent `id` last said to the person, `minutes` ago. */
function talk(id: string, minutes: number, text: string, options: TalkOptions = {}): TeamRecentConversation {
	const unread = options.unread ?? 0;
	return {
		conversation: `cnv-${id}`,
		kind: "dm",
		with: [{ principal: `prn-${id}`, kind: "agent", agentId: options.with ?? `agent-${id}`, name: `Talk ${id}` }],
		newest: {
			seq: 4,
			atMs: now - minutes * MINUTE,
			author: options.mine ? "prn-reader" : `prn-${id}`,
			text,
			files: options.files ?? 0,
		},
		unread,
		lastReadSeq: 4 - unread,
		...(options.asking === undefined ? {} : { asking: options.asking }),
	} as TeamRecentConversation;
}

function hub(id: string, label: string, sessions: HubProbeSession[], reachable = true): HubSessions {
	return { hubId: id, hubLabel: label, reachable, sessions };
}

function said(id: string, label: string, rows: TeamRecentConversation[]): RecentSource {
	return { id, label, reachable: true, readAtMs: now, rows };
}

function model(hubs: HubSessions[], sources: readonly RecentSource[] = [], placed = false): CensusModel {
	const sessions = hubs.flatMap((each) => each.sessions);
	return {
		census: [],
		hubs,
		failures: [],
		busy: false,
		emptyMessage: "",
		layout: placed
			? {
					desktop_order: ["Work"],
					placements: { [sessions[0].session_id]: { desktop: "Work", project: "Atlas", order: 0 } },
				}
			: { desktop_order: [], placements: {} },
		said: sources,
	};
}

const listOf = (census: CensusModel, first?: string): WorkList =>
	projectWork(census, first === undefined ? {} : { first }).list;
const names = (items: readonly WorkItem[]) => items.map((item) => workItemName(item));
/** Each group as its name ("(pinned)" for the pinned ones, none where no
 * project is known), then its rows' names. */
const grouped = (list: WorkList) =>
	list.groups.map((group) => [group.pinned ? "(pinned)" : group.name, ...names(group.items)]);
/** The rows under the groups' headings, in the list's order. */
const inGroups = (list: WorkList) => list.groups.flatMap((group) => group.items);

describe("failed starts in Work", () => {
	const failedStart = { startFailedAtMs: now - 1440 * MINUTE, stage: "runtime_launch" as const };
	const laptop = hub("a", "Alpha Mac", []);
	const direct = talk("a", 1440, "First note", { mine: true });
	const source = said("a", "Alpha Mac", [{ ...direct, failedStart,
		with: [{ ...direct.with[0], name: "Notes", provider: "codex", project: "Atlas" }] }]);
	it("keeps New's failed start once above Finished for as long as its direct conversation is listed", () => {
		const list = listOf(model([laptop], [source]));
		expect(names(list.top)).toEqual(["Notes"]);
		expect(list.waiting).toBe(1);
		expect(list.groups).toEqual([]);
		expect(workItems(list)).toHaveLength(1);
		expect(workItemOpens(list.top[0])).toBeUndefined();
		expect(names(searchWork(list, { query: "atlas" }))).toEqual(["Notes"]);
		expect(list.top[0].failedStart?.computer).toBe("Alpha Mac");
	});
	it("lists a declined start without counting it, until it is hidden", () => {
		const declined = said("a", "Alpha Mac", [{ ...direct, failedStart: { ...failedStart, stage: "folder_not_trusted" } }]);
		const context = model([laptop], [declined]);
		const list = listOf(context);
		expect(list.waiting).toBe(0);
		expect(list.top).toEqual([]);
		const hidden = workItems(list)[0].failedStart?.hideOnRemove;
		expect(hidden).toBeDefined();
		const after = listOf({ ...context, choices: { ...noChoices, hidden: hidden! } });
		expect(after.waiting).toBe(0);
		expect(workItems(after)).toEqual([]);
	});
	it("can hide a declined start whose first message was never confirmed", () => {
		const row = { ...direct, failedStart: { ...failedStart, stage: "folder_not_trusted" as const } };
		const declined = said("a", "Alpha Mac", [row]);
		const context = { ...model([laptop], [declined]), notSent: new Set([recentKey(declined.id, row.conversation)]) };
		const hidden = workItems(listOf(context))[0].failedStart?.hideOnRemove;
		expect(hidden).toBeDefined();
		expect(workItems(listOf({ ...context, choices: { ...noChoices, hidden: hidden! } }))).toEqual([]);
	});
	it("ignores a catalog of unrelated failed starts without a direct conversation", () => {
		const old = { ...laptop, agentSpawn: { version: 1 as const, capabilities: [], failed_starts:
			["dure-run", "child", "schedule"].map((agentId) => ({ agentId, name: agentId, ...failedStart })) } };
		expect(workItems(listOf(model([old])))).toEqual([]);
	});
	it("lets a real session win and forgets the failure on the next good answer", () => {
		const running = { ...laptop, sessions: [agent("a", "working")] };
		const resumed = { ...laptop, sessions: [agent("a", "error", { patch: { presentation: { restingSinceMs: now } } })] };
		expect(names(workItems(listOf(model([running], [source]))))).toEqual(["Agent a"]);
		expect(workItems(listOf(model([resumed], [source])))[0].view?.restingSinceMs).toBe(now);
		expect(names(workItems(listOf(model([laptop], [source]))))).toEqual(["Notes"]);
		expect(workItems(listOf(model([laptop])))).toEqual([]);
	});
});

describe("the Work list's order", () => {
	it("keeps both pins at a tied position and all unranked pins in their prior order", () => {
		const list = listOf(model([hub("alpha", "Alpha Mac", [
			agent("legacy", "waiting", { minutes: 2, pinned: true }),
			agent("older", "waiting", { minutes: 20, pinned: true, patch: { presentation: { pinOrder: 0 } } }),
			agent("newer", "waiting", { minutes: 10, pinned: true, patch: { presentation: { pinOrder: 0 } } }),
			agent("last", "waiting", { minutes: 3, pinned: true }),
		])]));
		expect(grouped(list)).toEqual([["(pinned)", "Agent newer", "Agent older", "Agent legacy", "Agent last"]]);
	});

	it("ignores a leftover order on an unpinned row and keeps it in its project", () => {
		const list = listOf(model([hub("alpha", "Alpha Mac", [
			agent("plain", "waiting", { patch: { presentation: { pinned: false, pinOrder: 0 } } }),
			agent("pinned", "waiting", { pinned: true, patch: { presentation: { pinOrder: 0 } } }),
		])]));
		expect(grouped(list)).toEqual([["(pinned)", "Agent pinned"], ["Atlas", "Agent plain"]]);
	});

	it("keeps the computer's pin order across new activity and leaves legacy pins together", () => {
		const list = listOf(model([hub("alpha", "Alpha Mac", [
			agent("recent", "waiting", { minutes: 1, pinned: true, patch: { presentation: { pinOrder: 2 } } }),
			agent("first", "waiting", { minutes: 20, pinned: true, patch: { presentation: { pinOrder: 0 } } }),
			agent("legacy", "waiting", { minutes: 5, pinned: true }),
			agent("plain", "waiting", { patch: { presentation: { pinOrder: 1 } } }),
		])]));
		expect(grouped(list)).toEqual([
			["(pinned)", "Agent first", "Agent recent", "Agent legacy"],
			["Atlas", "Agent plain"],
		]);
	});

	it("keeps a quiet turn in place without adding to the waiting count", () => {
		const list = (quietSinceMs?: number) => listOf(model([hub("a", "Laptop", [
			agent("asks", "input"),
			agent("first", "working", { minutes: 1 }),
			agent("tests", "working", { minutes: 2, patch: { presentation: { quietSinceMs } } }),
			agent("last", "working", { minutes: 3 }),
		])]));
		const before = list();
		const quiet = list(now - 83 * MINUTE);
		expect(grouped(quiet)).toEqual(grouped(before));
		expect(quiet.waiting).toBe(before.waiting);
		expect(names(quiet.top)).toEqual(["Agent asks"]);
		const tests = inGroups(quiet).find(item => workItemName(item) === "Agent tests")!;
		expect(workItemWorks(tests)).toBe(true);
		expect(tests.atMs).toBe(now - 2 * MINUTE);
		expect(agentWay([tests.view!], "agent-tests", vi.fn()).works).toMatchObject({ quietSinceMs: now - 83 * MINUTE });
	});

	it("puts what waits first, then the newest words, then live agents before ones it can't reach", () => {
		const list = listOf(
			model(
				[
					hub("alpha", "Alpha Mac", [
						agent("quiet", "working", { minutes: 1 }),
						agent("older", "waiting"),
						agent("newer", "waiting"),
						agent("asks", "input", { minutes: 40 }),
						agent("unread", "waiting"),
						agent("unseen", "unknown", { minutes: 0 }),
					]),
				],
				[
					said("alpha", "Alpha Mac", [
						talk("older", 5, "Older words"),
						talk("newer", 2, "Newer words"),
						talk("unread", 30, "Words not read yet", { unread: 1 }),
					]),
				],
			),
		);
		// What waits is on top, out of its project's group.
		expect(names(list.top)).toEqual(["Agent unread", "Agent asks"]);
		expect(list.top.every((item) => item.waits)).toBe(true);
		expect(grouped(list)).toEqual([["Atlas", "Agent newer", "Agent older", "Agent quiet", "Agent unseen"]]);
		expect(list.waiting).toBe(2);
		// A row's time is its newest word's, else its agent's last activity.
		const at = (name: string) => workItems(list).find((item) => workItemName(item) === name)?.atMs;
		expect(at("Agent newer")).toBe(now - 2 * MINUTE);
		expect(at("Agent asks")).toBe(now - 40 * MINUTE);
	});

	it("puts the pins in their own group before the projects, each once, an ended one too", () => {
		const list = listOf(
			model(
				[
					hub("alpha", "Alpha Mac", [
						agent("pinned", "waiting", { pinned: true }),
						agent("plain", "waiting"),
						agent("gone", "exited", { pinned: true, patch: { ready: false, lifecycle: "exited" } }),
					]),
				],
				[said("alpha", "Alpha Mac", [talk("pinned", 3, "Pinned words")])],
			),
		);
		expect(grouped(list)).toEqual([
			["(pinned)", "Agent pinned", "Agent gone"],
			["Atlas", "Agent plain"],
		]);
		expect(list.groups.map((group) => group.key)).toEqual(["pinned", "project:Atlas"]);
		expect(list.others).toEqual([]);
		expect(names(workItems(list))).toEqual(["Agent pinned", "Agent gone", "Agent plain"]);
	});

	it("lists every agent whose session goes on, a lead's worker too, and leaves an ended one to Search", () => {
		const list = listOf(
			model([
				hub("alpha", "Alpha Mac", [
					agent("lead", "working", { minutes: 1 }),
					agent("worker", "working", { manager: "lead", minutes: 2 }),
					agent("stuck", "input", { manager: "lead", minutes: 9 }),
					agent("gone", "exited", { minutes: 3, patch: { ready: false, lifecycle: "exited" } }),
				]),
			]),
		);
		// The worker that waits is on top; the other stands under its lead.
		expect(names(list.top)).toEqual(["Agent stuck"]);
		expect(list.top[0].waits).toBe(true);
		expect(grouped(list)).toEqual([["Atlas", "Agent lead", "Agent worker"]]);
		const [group] = list.groups;
		expect(names(group.items.filter((item) => group.under.has(item.key)))).toEqual(["Agent worker"]);
		expect(names(list.others)).toEqual(["Agent gone"]);
		expect(names(searchWork(list, { query: "worker" }))).toEqual(["Agent worker"]);
		expect(names(searchWork(list, { query: "gone" }))).toEqual(["Agent gone"]);
	});
});

describe("the Work list's groups", () => {
	it("prefers the worker's own lead when another place lists the same lead ID first", () => {
		const local = agent("local", "working", { patch: { box_id: "build", presentation: { agentId: "agent-lead" } } });
		const worker = agent("worker", "working", { manager: "lead", minutes: 1, patch: { box_id: "build" } });
		const [group] = listOf(model([hub("mac", "Mac", [agent("lead", "working"), local, worker])])).groups;
		const index = group.items.findIndex((item) => workItemName(item) === "Agent worker");
		expect(group.under.has(group.items[index].key)).toBe(true);
		expect(workItemName(group.items[index - 1])).toBe("Agent local");
	});

	it.each(["hub", "ssh"])("nests a server worker reached by %s under its lead on the computer", (route) => {
		const worker = agent("worker", "working", { manager: "lead", minutes: 1, patch: { box_id: "build" } });
		const list = listOf({
			...model([hub("mac", "Mac", [agent("lead", "working"), worker])]),
			census: route === "ssh" ? [{ serverId: "build", serverLabel: "Build", reachable: true, session: worker }] : [],
		});
		const [group] = list.groups;
		expect(group.items.find((item) => workItemName(item) === "Agent worker")?.view?.row.source.kind).toBe(route);
		expect(names(group.items.filter((item) => group.under.has(item.key)))).toEqual(["Agent worker"]);
		expect(grouped(list)).toEqual([["Atlas", "Agent lead", "Agent worker"]]);
	});

	it("groups the rows by project, by name, one project on two computers as one, and no project last", () => {
		const list = listOf(
			model([
				hub("alpha", "Alpha Mac", [
					agent("web", "working", { project: "web-app", minutes: 9 }),
					agent("data", "working", { project: "data-pipeline", minutes: 5 }),
					agent("loose", "working", { project: "", minutes: 1 }),
				]),
				hub("beta", "Beta Mac", [agent("web-two", "working", { project: "web-app", minutes: 3 })]),
			]),
		);
		expect(list.top).toEqual([]);
		expect(grouped(list)).toEqual([
			["data-pipeline", "Agent data"],
			["web-app", "Agent web-two", "Agent web"],
			[undefined, "Agent loose"],
		]);
		expect(list.groups.map((group) => group.key)).toEqual(["project:data-pipeline", "project:web-app", "other"]);
		// Search reads them in the list's order.
		expect(names(workItems(list))).toEqual(["Agent data", "Agent web-two", "Agent web", "Agent loose"]);
	});

	it("stands a lead before its workers, each under it, and leaves a worker of another project on its own", () => {
		const list = listOf(
			model([
				hub("alpha", "Alpha Mac", [
					agent("solo", "working", { project: "web-app", minutes: 1 }),
					agent("worker", "working", { project: "web-app", manager: "lead", minutes: 2 }),
					agent("lead", "working", { project: "web-app", minutes: 30 }),
					agent("far", "working", { project: "docs", manager: "lead", minutes: 4 }),
				]),
			]),
		);
		expect(grouped(list)).toEqual([
			["docs", "Agent far"],
			["web-app", "Agent lead", "Agent worker", "Agent solo"],
		]);
		const under = list.groups.map((group) => names(group.items.filter((item) => group.under.has(item.key))));
		expect(under).toEqual([[], ["Agent worker"]]);
	});

	it("puts a pinned row that waits on top with the others that wait, and counts it as pinned", () => {
		const list = listOf(
			model([
				hub("alpha", "Alpha Mac", [
					agent("asks", "input", { pinned: true, minutes: 2 }),
					agent("kept", "working", { pinned: true, minutes: 8 }),
					agent("plain", "working", { minutes: 1 }),
				]),
			]),
		);
		expect(names(list.top)).toEqual(["Agent asks"]);
		expect(grouped(list)).toEqual([
			["(pinned)", "Agent kept"],
			["Atlas", "Agent plain"],
		]);
		expect(workScopes(list).pinned).toBe(2);
		expect(names(searchWork(list, { query: "", scope: { kind: "pinned" } }))).toEqual(["Agent asks", "Agent kept"]);
	});
});

describe("the Work list's conversations", () => {
	it.each([
		["a-old", false, "b-new"],
		["z-old", false, "b-new"],
		["a-old", true, "b-new"],
		["a-old", true, "a-old"],
		["z-old", true, "b-new"],
		["z-old", true, "z-old"],
	] as const)("matches one Host across pairings (old %s, reachable %s, last read %s)", (old, reachable, last) => {
		const account = { user: "dev", host_key_fingerprints: ["key"] };
		const hubs = [old, "b-new"].map((id) => ({
			...hub(id, id, [agent("worker", "input")], id !== old || reachable), account,
		}));
		const held = heldAccounts(hubs.map(({ hubId }) => ({ id: hubId, account })), [], hubs, (hub) => hub.id);
		const sources = hubs.map(({ hubId, reachable }) => ({
			...said(hubId, hubId, [talk("worker", 1, "Check?", { unread: 1 })]), reachable, readAtMs: hubId === last ? now : now - 1,
		}));
		const listing = { ...model(hubs, oneOfEachAccount(sources, held.hubs)), held };
		const { list, rows } = projectWork(listing);
		expect(list.waiting).toBe(1);
		expect(workItems(list)).toHaveLength(1);
		expect(list.top[0].talk?.source.id).toBe(last);
		expect(list.top[0].card?.status.kind).toBe("input");
		const asks = { listing: () => listing, answers: () => ({}), open: vi.fn(), answer: vi.fn() };
		expect(talkAskCard(asks, { key: recentKey(last, "cnv-worker") })).toBeDefined();
		// A later inbox read through the other pairing must not lose an open conversation's card.
		const other = last === old ? "b-new" : old;
		if (reachable) expect(talkAskCard(asks, { key: recentKey(other, "cnv-worker") })).toBeDefined();
		expect(talkAskCard(asks, { key: recentKey("unrelated", "cnv-worker") })).toBeUndefined();
		expect(agentWay(rows, "agent-worker", vi.fn(), last).project).toBe("Atlas");
	});

	it.each([false, true])("prefers the writable resting row only when SSH cannot open (SSH ready %s)", (ready) => {
		const resting = agent("worker", "exited", { patch: {
			box_id: "build", ready: false, lifecycle: "exited", presentation: { restingSinceMs: now - MINUTE },
		} });
		const ssh = { ...resting, presentation: undefined, ready, lifecycle: ready ? "ready" : "exited" };
		const list = listOf({
			...model([{ ...hub("mac", "Mac", [resting]), personal: true }]),
			census: [{ serverId: "build", serverLabel: "Build", reachable: true, session: ssh }],
		});
		expect(workItems(list)).toHaveLength(1);
		expect(workItemOpens(workItems(list)[0])).toMatchObject({ source: { kind: ready ? "ssh" : "hub" } });
	});

	it("keeps a server Chat agent, its question and its unread message on one row", () => {
		const place = JSON.stringify(["mac", "build"]);
		const chat = agent("chat", "input", { patch: { agent_chat: true, box_id: "this-laptop", runs_on: "build" } });
		const listing = model([hub("mac", "Mac", [chat])], [said(place, "Build", [talk("chat", 1, "Check?", { unread: 1 })])]);
		const { list, rows } = projectWork(listing);
		expect(list.waiting).toBe(1);
		expect(workItems(list)).toHaveLength(1);
		expect(list.top[0].view?.row.sessionId).toBe("session-chat");
		expect(list.top[0].card?.status.kind).toBe("input");
		expect(list.top[0].talk?.source.id).toBe(place);
		expect(agentWay(rows, "agent-chat", vi.fn(), place).project).toBe("Atlas");
		const asks = { listing: () => listing, answers: () => ({}), open: vi.fn(), answer: vi.fn() };
		expect(talkAskCard(asks, { key: recentKey(place, "cnv-chat") })).toBeDefined();
	});

	it.each([false, true])("keeps the Host conversation on the computer's stand-in approval row (Host reachable %s)", (reachable) => {
		const account = { user: "dev", host_key_fingerprints: ["key"] };
		const mac = { ...hub("mac", "Mac", [agent("worker", "blocked", { patch: { box_id: "build" } })]),
			boxes: [{ ...account, box_id: "build" }] };
		const host = { ...hub("host", "Build", [agent("worker", "waiting")], reachable), account };
		const held = heldAccounts([{ id: "mac" }, { id: "host", account }], [], [mac, host], (hub) => hub.id);
		const { rows, list } = projectWork({
			...model([mac, host], [said("host", "Build", [talk("worker", 1, "Approve?", { unread: 1 })])]), held,
		});
		expect(rows[0].row.source).toMatchObject({ kind: "hub", hubId: "mac" });
		expect(list.waiting).toBe(1);
		expect(workItems(list)).toHaveLength(1);
		expect(list.top[0].card?.status.kind).toBe("approval");
		expect(list.top[0].talk?.source.id).toBe("host");
		expect(agentWay(rows, "agent-worker", vi.fn(), "host").project).toBe("Atlas");
	});

	it("keeps a full Host conversation on one row when the Host hub goes offline and SSH lists the session", () => {
		const account = { user: "dev", host_key_fingerprints: ["key"] };
		const session = agent("worker", "working");
		const host = { ...hub("host", "Build", [session], false), account };
		const ssh = { ...session, presentation: undefined };
		const held = heldAccounts(
			[{ id: "host", account }],
			[{ id: "srv-build", username: "dev", host_key_fingerprint: "key" }],
			[host],
			(h) => h.id,
		);
		const { list } = projectWork({
			...model([host], [{ ...said("host", "Build", [talk("worker", 1, "Ready?", { unread: 1 })]), reachable: false }]),
			census: [{ serverId: "srv-build", serverLabel: "Build", reachable: true, session: ssh }],
			held,
		});
		expect(workItems(list)).toHaveLength(1);
		expect(list.top[0].talk?.source.id).toBe("host");
	});

	it("does not take another computer's conversation when a resting agent has the same ID", () => {
		const resting = (id: string): HubSessions => ({
			...hub(id, id, [agent(id, "exited", { patch: {
				ready: false, lifecycle: "exited", presentation: { agentId: "shared", restingSinceMs: now - MINUTE },
			} })]),
			personal: true,
		});
		const rows = workItems(listOf(model(
			[resting("alpha"), resting("beta")],
			[said("beta", "Beta", [talk("beta", 1, "On Beta", { with: "shared" })])],
		)));
		const alpha = rows.find((row) => row.view?.row.sessionId === "session-alpha");
		expect(alpha && workItemOpens(alpha)).toEqual({ source: expect.objectContaining({ hubId: "alpha" }) });
		expect(rows.find((row) => row.view?.row.sessionId === "session-beta")?.talk?.source.id).toBe("beta");
	});

	it("gives a conversation its agent's row by the agent's id, and one with no listed agent its own", () => {
		const list = listOf(
			model(
				[hub("alpha", "Alpha Mac", [agent("known", "waiting")])],
				[
					said("alpha", "Alpha Mac", [
						talk("known", 3, "From a listed agent"),
						talk("removed", 1, "From an agent no computer lists"),
					]),
				],
			),
		);
		// The one with no listed agent is of no known project.
		expect(grouped(list)).toEqual([
			["Atlas", "Agent known"],
			[undefined, "Talk removed"],
		]);
		const [known, removed] = inGroups(list);
		expect(known.view?.row.sessionId).toBe("session-known");
		expect(known.talk?.key).toBe(recentKey("alpha", "cnv-known"));
		expect(removed.view).toBeUndefined();
		expect(workItemName(removed)).toBe("Talk removed");
		expect(workItemWords(removed)).toBe("From an agent no computer lists");
	});

	it("keeps a row for each of two computers' conversations with one agent, under keys of their own", () => {
		const list = listOf(
			model(
				[hub("alpha", "Alpha Mac", [agent("both", "waiting")])],
				[
					said("alpha", "Alpha Mac", [talk("both", 4, "Said on Alpha")]),
					said("beta", "Beta Mac", [{ ...talk("both", 2, "Said on Beta"), conversation: "cnv-both-beta" }]),
				],
			),
		);
		// Both are of the agent's project, whichever computer keeps them.
		expect(list.groups.map((group) => group.name)).toEqual(["Atlas"]);
		const rows = inGroups(list);
		expect(rows.map((item) => workItemWords(item))).toEqual(["Said on Beta", "Said on Alpha"]);
		expect(rows.filter((item) => item.view)).toHaveLength(1);
		const keys = rows.map((item) => item.key);
		expect(new Set(keys).size).toBe(keys.length);
	});

	it("puts the conversation named first on top, ahead of one that waits and out of its group, unless it is pinned", () => {
		const census = model(
			[hub("alpha", "Alpha Mac", [agent("asks", "input"), agent("fresh", "waiting"), agent("pin", "waiting", { pinned: true })])],
			[said("alpha", "Alpha Mac", [talk("fresh", 50, "Started from New"), talk("pin", 1, "Pinned words")])],
		);
		const resting = [
			["(pinned)", "Agent pin"],
			["Atlas", "Agent fresh"],
		];
		expect(names(listOf(census).top)).toEqual(["Agent asks"]);
		expect(grouped(listOf(census))).toEqual(resting);
		const list = listOf(census, recentKey("alpha", "cnv-fresh"));
		expect(names(list.top)).toEqual(["Agent fresh", "Agent asks"]);
		// Its group held nothing else, so it goes.
		expect(grouped(list)).toEqual([["(pinned)", "Agent pin"]]);
		// A pinned one stays under Pinned.
		const pinned = listOf(census, recentKey("alpha", "cnv-pin"));
		expect(names(pinned.top)).toEqual(["Agent asks"]);
		expect(grouped(pinned)).toEqual(resting);
		// A key no row has changes nothing.
		const none = listOf(census, recentKey("alpha", "cnv-none"));
		expect(names(none.top)).toEqual(["Agent asks"]);
		expect(grouped(none)).toEqual(resting);
	});

	it("lists every row a computer's sidebar seats nowhere", () => {
		const list = listOf(
			model([hub("alpha", "Alpha Mac", [agent("seated", "waiting"), agent("unseated", "waiting", { minutes: 1 })])], [], true),
		);
		expect(names(workItems(list))).toEqual(["Agent unseated", "Agent seated"]);
	});

	it("gives a row to an agent an older computer says little of", () => {
		const { presentation: _presentation, ...bare } = agent("old", "waiting");
		const list = listOf(model([hub("alpha", "Alpha Mac", [bare])]));
		expect(names(workItems(list))).toEqual(["Agent old"]);
		const [item] = workItems(list);
		expect(item.atMs).toBeUndefined();
		expect(workItemWords(item)).toBeUndefined();
		expect(workItemOpens(item)).toEqual({ source: item.view?.row.source });
	});
});

describe("a Work row", () => {
	it("says its newest words as one paragraph, and none for a message of only files", () => {
		const list = listOf(
			model(
				[hub("alpha", "Alpha Mac", [agent("lines", "waiting"), agent("files", "waiting")])],
				[
					said("alpha", "Alpha Mac", [
						talk("lines", 2, "  First line\n\n   second\tline  "),
						talk("files", 1, "   ", { files: 2 }),
					]),
				],
			),
		);
		const words = Object.fromEntries(workItems(list).map((item) => [workItemName(item), workItemWords(item)]));
		expect(words).toEqual({ "Agent lines": "First line second line", "Agent files": undefined });
	});

	it("says its agent works now, unless something waits for the person", () => {
		const list = listOf(
			model(
				[
					hub("alpha", "Alpha Mac", [
						agent("busy", "working"),
						agent("asks", "working"),
						agent("rests", "waiting"),
						agent("alone", "working"),
					]),
				],
				[
					said("alpha", "Alpha Mac", [
						talk("busy", 2, "On it."),
						talk("asks", 1, "A or B?", { unread: 1 }),
						talk("rests", 3, "Done."),
					]),
				],
			),
		);
		const works = Object.fromEntries(workItems(list).map((item) => [workItemName(item), workItemWorks(item)]));
		expect(works).toEqual({ "Agent busy": true, "Agent asks": false, "Agent rests": false, "Agent alone": true });
	});

	it("opens its conversation, else its agent's session where that opens now", () => {
		const list = listOf(
			model(
				[
					hub("alpha", "Alpha Mac", [
						agent("talks", "waiting"),
						agent("ready", "waiting", { minutes: 1 }),
						agent("starting", "waiting", { minutes: 2, patch: { ready: false, lifecycle: "starting" } }),
						agent("chat", "waiting", { minutes: 3, patch: { ready: false, lifecycle: "starting", agent_chat: true } }),
					]),
					hub("beta", "Beta Mac", [agent("away", "waiting", { minutes: 4 })], false),
				],
				[said("alpha", "Alpha Mac", [talk("talks", 5, "Hello")])],
			),
		);
		const opens = Object.fromEntries(
			workItems(list).map((item) => {
				const way = workItemOpens(item);
				return [workItemName(item), way === undefined ? "nothing" : "talk" in way ? "talk" : "session"];
			}),
		);
		expect(opens).toEqual({
			"Agent talks": "talk",
			"Agent ready": "session",
			"Agent starting": "nothing",
			"Agent chat": "session",
			"Agent away": "nothing",
		});
	});
});

describe("Search over the Work list", () => {
	const census = model(
		[
			hub("alpha", "Alpha Mac", [
				agent("billing", "working", { project: "Ledger", minutes: 1, pinned: true }),
				agent("docs", "input", { project: "Handbook", minutes: 9 }),
				agent("idle", "waiting", { project: "Handbook", minutes: 20 }),
			]),
			hub("beta", "Beta Mac", [agent("search", "working", { project: "Index", minutes: 3 })]),
		],
		[said("alpha", "Alpha Mac", [talk("billing", 2, "The invoice export is ready")])],
	);
	const list = listOf(census);

	it("finds a row only when every word is in its name, its newest words or its project", () => {
		expect(names(searchWork(list, { query: "billing export" }))).toEqual(["Agent billing"]);
		expect(names(searchWork(list, { query: "BILLING   Invoice" }))).toEqual(["Agent billing"]);
		expect(names(searchWork(list, { query: "billing missing" }))).toEqual([]);
		expect(names(searchWork(list, { query: "handbook" }))).toEqual(["Agent docs", "Agent idle"]);
		expect(names(searchWork(list, { query: "   " }))).toEqual(names(workItems(list)));
	});

	it("keeps to a quick scope", () => {
		expect(names(searchWork(list, { query: "", scope: { kind: "waiting" } }))).toEqual(["Agent docs"]);
		expect(names(searchWork(list, { query: "", scope: { kind: "working" } }))).toEqual([
			"Agent billing",
			"Agent search",
		]);
		expect(names(searchWork(list, { query: "", scope: { kind: "pinned" } }))).toEqual(["Agent billing"]);
		expect(names(searchWork(list, { query: "", scope: { kind: "computer", label: "Beta Mac" } }))).toEqual([
			"Agent search",
		]);
		expect(names(searchWork(list, { query: "handbook", scope: { kind: "waiting" } }))).toEqual(["Agent docs"]);
	});

	it("counts each scope and names each computer once, in the order the list first names them", () => {
		expect(workScopes(list)).toEqual({
			waiting: 1,
			working: 2,
			pinned: 1,
			computers: ["Alpha Mac", "Beta Mac"],
		});
	});
});

describe("an ended agent on the Work list", () => {
	/** The Host's record of a provider that exited on its own. */
	const exit = (id: string, code = "provider_exited") => ({
		code,
		terminal_epoch: `epoch-${id}`,
		occurred_unix_ms: String(now - 5 * MINUTE),
	});
	const ended = (id: string) => ({ ready: false, lifecycle: "exited", failure: exit(id) });

	it("leaves it to Search, waiting on no one, whatever ended it", () => {
		const list = listOf(
			model([
				hub("alpha", "Alpha Mac", [
					agent("asks", "input", { minutes: 30 }),
					agent("crashed", "exited", { minutes: 2, patch: ended("crashed") }),
					agent("signed-out", "exited", {
						minutes: 3,
						patch: { ...ended("signed-out"), failure: exit("signed-out", "provider_exited_at_sign_in") },
					}),
					// What its screen said last no longer holds: the session ended.
					agent("broke", "error", { minutes: 4, patch: { ready: false, lifecycle: "exited" } }),
					agent("plain", "exited", { minutes: 5, patch: { ready: false, lifecycle: "exited" } }),
					// Its Host still lists it, but its provider exited on its own.
					agent("left", "waiting", { minutes: 6, patch: { failure: exit("left") } }),
				]),
			]),
		);
		expect(names(list.top)).toEqual(["Agent asks"]);
		expect(inGroups(list)).toEqual([]);
		expect(names(list.others)).toEqual([
			"Agent crashed",
			"Agent signed-out",
			"Agent broke",
			"Agent plain",
			"Agent left",
		]);
		expect(list.others.filter((item) => item.waits)).toEqual([]);
		// Search still says what ended it.
		expect(list.others.map((item) => item.card?.status.kind)).toEqual([
			"unexpected_exit",
			"sign_in_exit",
			undefined,
			undefined,
			"unexpected_exit",
		]);
		// Only the question counts: in Waiting, in the list, and on the back.
		expect(list.waiting).toBe(1);
		expect(workScopes(list).waiting).toBe(1);
		expect(waitingElsewhere(list, undefined)).toBe(1);
		expect(names(searchWork(list, { query: "", scope: { kind: "waiting" } }))).toEqual(["Agent asks"]);
		expect(names(searchWork(list, { query: "crashed" }))).toEqual(["Agent crashed"]);
	});

	it("waits on one whose provider exited on its own while the person's message is its newest, as the desktop does (#3407)", () => {
		const list = listOf(
			model(
				[
					hub("alpha", "Alpha Mac", [
						agent("asked", "exited", { minutes: 2, patch: ended("asked") }),
						agent("answered", "exited", { minutes: 3, patch: ended("answered") }),
						agent("stopped", "exited", { minutes: 4, patch: { ready: false, lifecycle: "exited" } }),
					]),
				],
				[
					said("alpha", "Alpha Mac", [
						talk("asked", 5, "Can you rerun the build?", { mine: true }),
						talk("answered", 6, "The build passed."),
						talk("stopped", 7, "Rebase it, please.", { mine: true }),
					]),
				],
			),
		);
		// The exit cut off what the person asked: it waits for them, on top.
		expect(names(list.top)).toEqual(["Agent asked"]);
		expect(list.top[0].waits).toBe(true);
		expect(list.top[0].card?.status.kind).toBe("unexpected_exit");
		// The person stopped it before it had their message: plain, by time.
		// Its own words came last: it is finished.
		expect(grouped(list)).toEqual([["Atlas", "Agent stopped"], [undefined, "Agent answered"]]);
		expect(inGroups(list).filter((item) => item.waits)).toEqual([]);
		expect(list.waiting).toBe(1);
		expect(workScopes(list).waiting).toBe(1);
		expect(waitingElsewhere(list, undefined)).toBe(1);
	});

	it("keeps one the person pinned or talked with, waiting on no one, and an agent that asks on top", () => {
		const list = listOf(
			model(
				[
					hub("alpha", "Alpha Mac", [
						agent("asks", "blocked", { minutes: 20 }),
						agent("kept", "exited", { pinned: true, minutes: 2, patch: ended("kept") }),
						agent("talked", "exited", { minutes: 3, patch: ended("talked") }),
					]),
				],
				[said("alpha", "Alpha Mac", [talk("talked", 8, "The export is done.")])],
			),
		);
		expect(names(list.top)).toEqual(["Agent asks"]);
		expect(list.top[0].waits).toBe(true);
		expect(grouped(list)).toEqual([
			["(pinned)", "Agent kept"],
			[undefined, "Agent talked"],
		]);
		expect(inGroups(list).filter((item) => item.waits)).toEqual([]);
		expect(list.others).toEqual([]);
		expect(list.waiting).toBe(1);
		expect(workScopes(list).waiting).toBe(1);
	});

	it("keeps an agent under its lead while its lead may answer its request, and shows the request where it is opened (#4149)", () => {
		const listing = (waitsForLead?: true, code?: string) =>
			model(
				[
					hub("alpha", "Alpha Mac", [
						agent("lead", "working", { minutes: 1 }),
						agent("worker", "blocked", {
							manager: "lead",
							patch: {
								presentation: { waitsForLead },
								...(code ? ended("worker") : {}),
							},
						}),
					]),
				],
				[said("alpha", "Alpha Mac", [talk("worker", 5, "On it.")])],
			);
		const asks = (of: CensusModel) =>
			talkAskCard(
				{ listing: () => of, answers: () => ({}), open: vi.fn(), answer: vi.fn() },
				{ key: recentKey("alpha", "cnv-worker") },
			);

		const { list, rows } = projectWork(listing(true));
		expect(list.top).toEqual([]);
		expect(list.waiting).toBe(0);
		expect(openRequests(rows).map((card) => [card.status.kind, card.view.need])).toEqual([["approval", undefined]]);
		const row = workItems(list).find((item) => workItemName(item) === "Agent worker") as WorkItem;
		expect(list.groups.some((group) => group.under.has(row.key))).toBe(true);
		expect([row.card, row.waits, workRowState(row.view as HomeRow)]).toEqual([undefined, false, "waiting"]);
		expect(rowStateWords(row.view as HomeRow, now)).toMatchObject({ namesState: true });
		expect(rowStateWords(row.view as HomeRow, now).fields.map((field) => field.textContent)).toEqual([
			t("work.row.waitsForLead"),
		]);
		expect(asks(listing(true))).toBeDefined();

		// A computer that says no more of a lead needs the person now.
		const needed = projectWork(listing()).list;
		expect(needed.top.map(workItemName)).toEqual(["Agent worker"]);
		expect(needed.waiting).toBe(1);
		expect(asks(listing())).toBeDefined();

		// An exit is the person's, whatever the last state said.
		expect(openRequests(projectWork(listing(true, "exit")).rows).map((card) => card.status.kind)).toEqual(["unexpected_exit"]);
	});

	it("puts a running agent whose turn failed on top, waiting, as the desktop does", () => {
		const list = listOf(
			model([hub("alpha", "Alpha Mac", [agent("broke", "error", { minutes: 2 }), agent("quiet", "working", { minutes: 1 })])]),
		);
		expect(list.top.map(workItemName)).toEqual(["Agent broke"]);
		expect(list.top[0].card?.status.kind).toBe("error");
		expect(list.top[0].waits).toBe(true);
		expect(grouped(list)).toEqual([["Atlas", "Agent quiet"]]);
		expect(list.waiting).toBe(1);
		expect(workScopes(list).waiting).toBe(1);
	});
});

describe("Finished on the phone", () => {
	it.each(cases)("$name", (test) => {
		const atMs = now - (test.minutes ?? 1440) * MINUTE;
		const row = (id: string, lead?: string): WorkConversationRow => ({
			key: `alpha\n${id}`,
			agent: {
				id, profile: "alpha", session: "live", managed: !!lead, lead, leads: !lead,
				needsPerson: !!test.needsPerson, pinned: test.pinned,
				activityAt: test.maintenance ? now : test.active !== undefined ? now - test.active * MINUTE : test.noMessage ? undefined : atMs,
				...(test.rested !== undefined && { restingSince: now - test.rested * MINUTE }),
			},
			waits: false,
			startWaits: test.startWaits,
			...(!test.noMessage && {
				atMs,
				direct: {
					...talk(id, test.minutes ?? 1440, "Done", { ...test, mine: test.person }),
					...(test.received && { messagesReceived: true as const }),
					...(test.unconfirmed && { messagesUnconfirmed: true as const }),
					key: id, source: { profile: "alpha" }, notSent: test.notSent,
				},
			}),
		});
		const lead = row("lead");
		const rows = test.worker ? [lead, row("worker", lead.key)] : [lead];
		const choices = test.section ? changeRow(noChoices, lead, { operation: "move", section: test.section })
			: test.marked ? changeRow(noChoices, lead, { operation: "unread" }) : noChoices;
		const states = { lead: test.state ?? "waiting", worker: test.worker } as Record<string, AgentDisplayState>;
		const turns = new Map(rows.map((each) => [each.key, test.completed ?? true]));
		const { finished } = finishedWorkRows(rows, choices, states, { nowMs: now, turns });
		expect(finished).toEqual(test.finished ? rows : []);
	});

	const old = talk("lead", 1440, "The build passed.");
	const settledAtMs = old.newest.atMs;
	const idle = agent("lead", "waiting", { minutes: 0, patch: { presentation: { settledAtMs } } });
	const project = (sessions: HubProbeSession[], words: TeamRecentConversation[]) =>
		projectWork(model([hub("alpha", "Mac", sessions)], [said("alpha", "Mac", words)]), { now }).list;
	const finished = (list: WorkList) => names(list.groups.find((group) => group.key === "finished")?.items ?? []);

	it.each(["terminal", "Chat", "cloud"])("matches the desktop's exact message milliseconds for a %s row", (kind) => {
		const time = settledAtMs - 123;
		const newest = { ...old.newest, atMs: time };
		const read = readHostAnswer({ answer: "recent", with: { items: [{ ...old, newest }] } }, () => "agent");
		if (!("answer" in read) || read.answer !== "recent") throw new Error("No recent conversations");
		const desktop = workConversationList([{
			id: "agent-lead", profile: "local", managed: false, leads: false,
			needsPerson: false, session: "live", activityAt: now,
		}], [{ ...read.items[0], key: "local cnv-lead", source: { profile: "local" } }]).rows[0];
		expect(desktop.atMs).toBe(time);
		const presentation = sessionPresentation({
			kind: "agent", provider: "codex", displayState: "waiting", activityAt: now, settledAtMs: desktop.atMs,
		}, undefined, { agentId: "agent-lead" });
		const session = agent("lead", "waiting", { patch: {
			agent_chat: kind !== "terminal", provider_id: "codex", presentation: JSON.parse(JSON.stringify(presentation)),
		} });
		expect(finished(project([session], [...read.items]))).toEqual(["Agent lead"]);
		expect(workItems(project([session], [...read.items]))[0].atMs).toBe(time);
	});

	it("folds an agent without a conversation by the rest and activity it lists, as the desktop", () => {
		const rested = (restingSinceMs: number, settled: number | undefined, minutes: number) => finished(project([
			agent("lead", "exited", { minutes, patch: {
				lifecycle: "exited", ready: false, presentation: { settledAtMs: settled, restingSinceMs },
			} }),
		], []));
		const two = now - 2880 * MINUTE;
		expect(rested(two, two, 0)).toEqual(["Agent lead"]);
		expect(rested(now, two, 2880)).toEqual(["Agent lead"]);
		expect(rested(two, undefined, 2880)).toEqual([]);
		expect(rested(now - 120 * MINUTE, now - 120 * MINUTE, 0)).toEqual([]);
		// The computer means another moment: a message this phone hasn't read.
		expect(rested(two, two - 1, 0)).toEqual([]);
	});

	it("requires the exact time of the message, or of the last activity without one, even when both dates are old", () => {
		for (const value of [undefined, settledAtMs - 1, settledAtMs + 1, settledAtMs - MINUTE, 0, NaN]) {
			const session = agent("lead", "waiting", { patch: { presentation: { settledAtMs: value } } });
			expect(finished(project([session], [old]))).toEqual([]);
		}
		expect(finished(project([agent("lead", "waiting", {
			minutes: 1441, patch: { presentation: { settledAtMs } },
		})], []))).toEqual([]);
	});

	it("uses the listing computer's value for a server Chat and its namesake", () => {
		const server = agent("lead", "waiting", { patch: { agent_chat: true, runs_on: "build", presentation: { settledAtMs } } });
		const other = agent("lead", "waiting", { patch: { session_id: "second" } });
		const place = JSON.stringify(["mac", "build"]);
		const { list } = projectWork(model(
			[hub("mac", "Mac", [server]), hub("other", "Other", [other])],
			[said(place, "Build", [old]), said("other", "Other", [old])],
		), { now });
		expect(workItems(list)).toHaveLength(2);
		expect(list.groups.find((group) => group.key === "finished")?.items.map((item) => item.talk?.source.id)).toEqual([place]);
	});

	it("does not borrow confirmation from a different computer listing the same session", () => {
		const both = (first: HubProbeSession, chosen: HubProbeSession) => projectWork(model(
			[hub("other", "Other", [{ ...first, ready: false }]), hub("alpha", "Mac", [chosen])],
			[said("alpha", "Mac", [old])],
		), { now }).list;
		const missing = agent("lead", "waiting");
		expect(finished(both(idle, missing))).toEqual([]);
		expect(finished(both(idle, agent("lead", "working", { patch: { presentation: { settledAtMs } } })))).toEqual([]);
		expect(finished(both(missing, idle))).toEqual(["Agent lead"]);
	});

	it("folds on the message clock and returns on a turn, either writer's message or a question", () => {
		const build = (session = idle, message = old) => project([{ ...session, presentation: { ...session.presentation, settledAtMs } }], [message]);
		const list = build();
		expect(finished(list)).toEqual(["Agent lead"]);
		expect(names(searchWork(list, { query: "build" }))).toEqual(["Agent lead"]);
		expect(workItemOpens(workItems(list)[0])).toEqual({ talk: workItems(list)[0].talk });
		expect(grouped(build(agent("lead", "working")))).toEqual([["Atlas", "Agent lead"]]);
		for (const mine of [true, false])
			expect(grouped(build(idle, talk("lead", 0, "Again", { mine })))).toEqual([["Atlas", "Agent lead"]]);
		expect(names(build(idle, { ...old, asking: 1 }).top)).toEqual(["Agent lead"]);
		expect(names(build(agent("lead", "input")).top)).toEqual(["Agent lead"]);
	});

	it("keeps pins and unread rows and leaves the back count alone", () => {
		const list = project(
			[idle, agent("pin", "waiting", { pinned: true, patch: { presentation: { settledAtMs } } }), agent("new", "waiting", { patch: { presentation: { settledAtMs } } })],
			[old, talk("pin", 1440, "Pinned"), talk("new", 1440, "Answer", { unread: 2 })],
		);
		expect(finished(list)).toEqual(["Agent lead"]);
		expect(names(list.top)).toEqual(["Agent new"]);
		expect(list.top[0].talk?.row.unread).toBe(2);
		expect(names(list.groups[0].items)).toEqual(["Agent pin"]);
		expect([list.waiting, workScopes(list).waiting, waitingElsewhere(list, undefined)]).toEqual([1, 1, 1]);
	});

	it("keeps a lead for working, asking or unconfirmed workers and folds the whole quiet team together", () => {
		const team = (state: string, confirmed = true) => project(
			[idle, agent("worker", state, { manager: "lead", patch: {
				presentation: { waitsForLead: true, settledAtMs: confirmed ? settledAtMs : undefined },
			} })],
			[old, talk("worker", 1440, "Done")],
		);
		expect(finished(team("working"))).toEqual([]);
		expect(finished(team("blocked"))).toEqual([]);
		expect(finished(team("waiting", false))).toEqual([]);
		expect(finished(team("waiting"))).toEqual(["Agent lead", "Agent worker"]);
	});

	it("keeps a row whose last turn was stopped, and says so, until its computer confirms it after a week (#4436)", () => {
		const read = (presentation: object, choices = noChoices) => projectWork({ ...model(
			[hub("alpha", "Mac", [agent("lead", "waiting", { patch: { presentation } })])], [said("alpha", "Mac", [old])],
		), choices }, { now }).list;
		const stays = read({ stoppedAtMs: settledAtMs });
		expect(finished(stays)).toEqual([]);
		expect(workItems(stays)[0].stopped).toBe(true);
		// Marked unread, its newest words come first.
		const unread = { [workItems(stays)[0].key]: JSON.stringify([old.conversation, old.newest.seq]) };
		expect(workItems(read({ stoppedAtMs: settledAtMs }, { ...noChoices, unread }))[0].stopped).toBeUndefined();
		// The computer means another message than this phone has read.
		expect(workItems(read({ stoppedAtMs: settledAtMs - 1 }))[0].stopped).toBeUndefined();
		const folds = read({ settledAtMs });
		expect(finished(folds)).toEqual(["Agent lead"]);
		expect(workItems(folds)[0].stopped).toBeUndefined();
	});

	it("keeps a failed resting agent visible without a settled time even with an old confirmation", () => {
		const failed = agent("lead", "error", { patch: {
			lifecycle: "exited", ready: false, presentation: { settledAtMs, restingSinceMs: now },
		} });
		const { list, rows } = projectWork(model([hub("alpha", "Mac", [failed])], [said("alpha", "Mac", [old])]), { now });
		expect(finished(list)).toEqual([]);
		expect(names(list.top)).toEqual(["Agent lead"]);
		expect(rows[0].settledAtMs).toBeUndefined();
	});

	it("keeps unsent replies visible and accepts the desktop's confirmation for resting agents", () => {
		const session = agent("lead", "exited", { patch: {
			lifecycle: "exited", ready: false, presentation: { settledAtMs, restingSinceMs: now },
		} });
		const listing = hub("alpha", "Mac", [session]);
		const home = createHomeListing(() => ({
			hubs: [], servers: [], hubSessions: { alpha: listing }, hubErrors: {}, hubLayouts: {}, serverListings: {},
		}), vi.fn());
		const folded = () => finished(projectWork({ ...home.current(), said: [said("alpha", "Mac", [old])] }, { now }).list);
		try {
			expect(folded()).toEqual(["Agent lead"]);
			keepDraft(localStorage, "alpha", "cnv-lead", { text: "Again", answer: { text: "Again", clientId: "retry" } }, () => true);
			expect(folded()).toEqual([]);
			keepDraft(localStorage, "alpha", "cnv-lead", { text: "" }, () => true);
			expect(folded()).toEqual(["Agent lead"]);
		} finally {
			home.dispose();
			localStorage.clear();
		}
	});

	it("folds agents that ended or were removed at once, as the desktop does, unless something waits (#4436)", () => {
		const gone = { ready: false, lifecycle: "exited" };
		const removed = (id: string, options?: TalkOptions) => {
			const row = talk(id, 5, "Done", options);
			return { ...row, with: row.with.map((party) => ({ ...party, here: false, provider: "codex" as const })) };
		};
		const list = project(
			[
				agent("ended", "exited", { patch: gone }),
				agent("received", "exited", { patch: gone }),
				agent("unheard", "exited", { patch: gone }),
				agent("lost", "exited", { patch: gone }),
				agent("unread", "exited", { patch: gone }),
				agent("moving", "exited", { patch: { ...gone, presentation: { switchingAccount: true } } }),
				agent("running", "waiting"),
			],
			[
				talk("ended", 5, "Done"),
				{ ...talk("received", 6, "Rebase it", { mine: true }), messagesReceived: true },
				talk("unheard", 7, "Rebase it", { mine: true }),
				// Nobody knows whether it had the person's message (#4301): it keeps
				// its place, as one whose message waits does.
				{ ...talk("lost", 4, "Rebase it", { mine: true }), messagesUnconfirmed: true },
				talk("unread", 8, "Done", { unread: 1 }),
				talk("moving", 9, "Done"),
				talk("running", 10, "Done"),
				removed("removed"),
			],
		);
		expect(finished(list)).toEqual(["Agent ended", "Talk removed", "Agent received"]);
		expect(names(list.top)).toEqual(["Agent unread"]);
		expect(names(workItems(list))).toHaveLength(8);
	});

	it("calls the person for an unconfirmed message of an agent that runs, not of one that is stopped (#4301)", () => {
		const lost = (id: string) => ({ ...talk(id, 4, "Rebase it", { mine: true }), messagesUnconfirmed: true as const });
		const list = (state: string) => project(
			[agent("stopped", state, { patch: state === "exited" ? { ready: false, lifecycle: "exited" } : {} }), agent("moved", "waiting")],
			[lost("stopped"), lost("moved")],
		);
		// A stopped agent takes nothing until someone resumes it: its row stays
		// where it was and the number leaves it out.
		const stopped = list("exited");
		expect(names(stopped.top)).toEqual(["Agent moved"]);
		expect(stopped.waiting).toBe(1);
		expect(workScopes(stopped).waiting).toBe(1);
		expect(names(workItems(stopped))).toContain("Agent stopped");
		expect(finished(stopped)).toEqual([]);
		// Resumed, it is counted like the others.
		const resumed = list("waiting");
		expect(names(resumed.top).sort()).toEqual(["Agent moved", "Agent stopped"]);
		expect(resumed.waiting).toBe(2);
	});

	it("keeps a lead that ended in its place while its worker still runs", () => {
		const team = (state: string) => project(
			[
				agent("lead", "exited", { patch: { ready: false, lifecycle: "exited" } }),
				agent("worker", state, { manager: "lead", patch: state === "exited" ? { ready: false, lifecycle: "exited" } : {} }),
			],
			[talk("lead", 5, "Done"), talk("worker", 6, "Done")],
		);
		expect(finished(team("working"))).toEqual([]);
		expect(finished(team("exited"))).toEqual(["Agent lead", "Agent worker"]);
	});

	it("keeps an agent that ended with an unconfirmed cloud turn, and its lead, until the turn is settled (#4607)", () => {
		const team = (told: Record<string, unknown>) => {
			const gone = { ready: false, lifecycle: "exited" };
			return project(
				[
					agent("lead", "exited", { patch: gone }),
					// A chat row is always openable: only its state says that it ended.
					agent("worker", "exited", { manager: "lead", patch: { agent_chat: true, presentation: told } }),
					agent("other", "exited", { patch: gone }),
				],
				[talk("lead", 5, "Done"), talk("worker", 6, "On it"), talk("other", 7, "Done")],
			);
		};
		const unconfirmed = team({ cloudTurnUnconfirmed: true });
		expect(finished(unconfirmed)).toEqual(["Agent other"]);
		expect(grouped(unconfirmed)[0]).toEqual(["Atlas", "Agent lead", "Agent worker"]);
		// The answer came, or the computer is older: nothing is said of it.
		const settled = team({});
		expect(finished(settled)).toEqual(["Agent lead", "Agent worker", "Agent other"]);
		for (const odd of [undefined, null, false, "true", 1, {}, []])
			expect(finished(team({ cloudTurnUnconfirmed: odd }))).toEqual(finished(settled));
	});

	it("lists a stopped cloud agent as its computer sends it: not running, in place with its lead, no mark (#4607)", () => {
		// `phone_list.rs` pins what the hub says of the row; with the app
		// closed it names no project of its own.
		const sent = (presentation: Record<string, unknown>) =>
			agent("worker", "exited", { manager: "lead", patch: { agent_chat: true, chat_watch: true, mark_read: true, presentation } });
		const list = project(
			[
				agent("lead", "exited", { patch: { ready: false, lifecycle: "exited" } }),
				sent({ cloudTurnUnconfirmed: true, removable: true }),
			],
			[talk("lead", 5, "Done"), talk("worker", 6, "On it")],
		);
		const row = workItems(list).find((each) => each.view?.agentId === "agent-worker")!;
		expect(finished(list)).toEqual([]);
		expect(grouped(list)[0]).toEqual(["Atlas", "Agent lead", "Agent worker"]);
		expect(row.waits).toBe(false);
		expect(row.card).toBeUndefined();
		expect(row.view?.need).toBeUndefined();
		expect(list.waiting).toBe(0);
		expect(workRowState(row.view!)).toBe("exited");
		expect(workItemAway(row)?.kind).toBe("notRunning");
		expect(workItemOpens(row)).toBeDefined();
		// The next list comes without it, and its lead folds.
		const gone = project([agent("lead", "exited", { patch: { ready: false, lifecycle: "exited" } })], [talk("lead", 5, "Done")]);
		expect(finished(gone)).toEqual(["Agent lead"]);
	});

	it("leaves pinned, asking and unread rows with an unconfirmed cloud turn where they were", () => {
		const places = (told: Record<string, unknown>) => {
			const patch = { ready: false, lifecycle: "exited", presentation: told };
			const list = project(
				[
					agent("pinned", "exited", { pinned: true, patch }),
					agent("asking", "exited", { patch }),
					agent("unread", "exited", { patch }),
					agent("resting", "exited", { patch: { ...patch, presentation: { ...told, restingSinceMs: now } } }),
				],
				[talk("pinned", 5, "Done"), talk("asking", 6, "Which?", { asking: 1 }), talk("unread", 7, "Done", { unread: 1 }), talk("resting", 8, "Done")],
			);
			return { top: names(list.top), groups: grouped(list) };
		};
		expect(places({ cloudTurnUnconfirmed: true })).toEqual(places({}));
		expect(places({}).top).toEqual(["Agent asking", "Agent unread"]);
	});

	it("never takes a count, an old computer's missing state or a cached inbox for confirmation", () => {
		const read = { terminalEpoch: "epoch-lead", turns: 2, readThrough: 2 };
		for (const agent_chat of [true, false]) {
			const session = agent("lead", "waiting", { patch: { agent_chat, presentation: { read } } });
			expect(grouped(project([session], [old]))).toEqual([["Atlas", "Agent lead"]]);
		}
		for (const presentation of [
			{ displayState: undefined }, { displayState: "input" as const, signedOut: true as const },
			{ displayState: "error" as const, continuesAtMs: now + MINUTE }, { switchingAccount: true as const },
			{ heldPrompts: 1 }, { terminalDialog: true as const },
		]) {
			const session = agent("lead", "waiting", { patch: { presentation: { settledAtMs, ...presentation } } });
			expect(finished(project([session], [old]))).toEqual([]);
		}
		const stale = { ...said("alpha", "Mac", [old]), reachable: false };
		const census = model([hub("alpha", "Mac", [idle])], [stale]);
		expect(finished(projectWork(census, { now }).list)).toEqual([]);
	});

	it("keeps unfinished agents (including DM-less ended ones and their leads) out of Finished until dismissed (#4859)", () => {
		const unfinished = {
			episode: "rest:term:ep1:1",
			trigger: "stopped" as const,
			worktree: { uncommittedFiles: 3, unpushedCommits: 1, branch: "agent/auth-refresh" },
			lastSentence: "Stopped before committing.",
			observedAtMs: now - 1_000,
			dismissable: true,
		};
		const endedLead = agent("lead", "exited", { patch: { ready: false, lifecycle: "exited" } });
		const dmLessUnfinished = agent("worker", "exited", {
			manager: "lead",
			patch: {
				ready: false,
				lifecycle: "exited",
				last_conversation: true,
				presentation: { unfinished },
			},
		});
		const cleanEnded = agent("clean", "exited", { patch: { ready: false, lifecycle: "exited" } });
		// An unrelated DM-less ended lead of a quiet settled child must not be
		// resurrected just because another agent is unfinished.
		const unrelatedDmLessLead = agent("other-lead", "exited", { patch: { ready: false, lifecycle: "exited" } });
		const settledChild = agent("quiet-child", "waiting", {
			manager: "other-lead",
			patch: { presentation: { settledAtMs: now - 25 * 60 * 60 * 1000, activityAt: now - 25 * 60 * 60 * 1000 } },
		});

		const census = model(
			[hub("alpha", "Mac", [endedLead, dmLessUnfinished, cleanEnded, unrelatedDmLessLead, settledChild])],
			[said("alpha", "Mac", [talk("lead", 5, "Done"), talk("clean", 6, "All set"), talk("quiet-child", 1500, "Done long ago")])],
		);
		const list = projectWork(census, { now }).list;
		expect(finished(list)).toEqual(["Agent clean", "Agent quiet-child"]);
		const visibleIds = [...list.top, ...list.groups.flatMap((g) => g.items)].map((each) => each.view?.agentId);
		expect(visibleIds).not.toContain("agent-other-lead");
		expect(list.others.map((each) => each.view?.agentId)).toContain("agent-other-lead");
		expect(grouped(list)[0]).toEqual(["Atlas", "Agent lead", "Agent worker"]);
		const workerItem = workItems(list).find((each) => each.view?.agentId === "agent-worker")!;
		expect(workerItem.unfinished).toEqual(unfinished);
		expect(workerItem.waits).toBe(false);

		// Once locally dismissed, the DM-less worker leaves active Work and its clean lead folds into Finished.
		const dismissedList = projectWork(
			{
				...census,
				unfinishedChoices: {
					isDismissed: (hubId, agentId, ep) =>
						hubId === "alpha" && agentId === "agent-worker" && ep === "rest:term:ep1:1",
				},
			},
			{ now },
		).list;
		expect(finished(dismissedList)).toEqual(["Agent lead", "Agent clean", "Agent quiet-child"]);
		expect(grouped(dismissedList)).toEqual([[undefined, "Agent lead", "Agent clean", "Agent quiet-child"]]);
	});
});
