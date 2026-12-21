import { describe, expect, it } from "vitest";
import { type RecentSource, recentKey } from "@/lib/team/recentConversations";
import type { TeamRecentConversation } from "@/lib/team/teamModel";
import type { CensusModel } from "./censusView";
import type { HubSessions } from "./allSessions";
import type { HubProbeSession } from "./ipc";
import {
	projectWork,
	searchWork,
	type WorkItem,
	type WorkList,
	workItemName,
	workItemOpens,
	workItems,
	workItemWords,
	workItemWorks,
	workScopes,
} from "./workList";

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
}

/** What agent `id` last said to the person, `minutes` ago. */
function talk(id: string, minutes: number, text: string, options: TalkOptions = {}): TeamRecentConversation {
	const unread = options.unread ?? 0;
	return {
		conversation: `cnv-${id}`,
		kind: "dm",
		with: [{ principal: `prn-${id}`, kind: "agent", agentId: options.with ?? `agent-${id}`, name: `Talk ${id}` }],
		newest: { seq: 4, atMs: now - minutes * MINUTE, author: `prn-${id}`, text, files: options.files ?? 0 },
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

function model(hubs: HubSessions[], sources: RecentSource[] = [], placed = false): CensusModel {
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
	projectWork(census, now, first === undefined ? {} : { first }).list;
const names = (items: readonly WorkItem[]) => items.map((item) => workItemName(item));

describe("the Work list's order", () => {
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
		expect(names(list.rest)).toEqual([
			"Agent unread",
			"Agent asks",
			"Agent newer",
			"Agent older",
			"Agent quiet",
			"Agent unseen",
		]);
		expect(list.waiting).toBe(2);
		expect(list.rest.filter((item) => item.waits).map((item) => workItemName(item))).toEqual([
			"Agent unread",
			"Agent asks",
		]);
		// A row's time is its newest word's, else its agent's last activity.
		expect(list.rest.find((item) => workItemName(item) === "Agent newer")?.atMs).toBe(now - 2 * MINUTE);
		expect(list.rest.find((item) => workItemName(item) === "Agent asks")?.atMs).toBe(now - 40 * MINUTE);
	});

	it("puts the pins first, each once, an ended one too", () => {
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
		expect(names(list.pinned)).toEqual(["Agent pinned", "Agent gone"]);
		expect(names(list.rest)).toEqual(["Agent plain"]);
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
		expect(names(list.rest)).toEqual(["Agent stuck", "Agent lead", "Agent worker"]);
		expect(list.rest[0].waits).toBe(true);
		expect(names(list.others)).toEqual(["Agent gone"]);
		expect(names(searchWork(list, { query: "worker" }))).toEqual(["Agent worker"]);
		expect(names(searchWork(list, { query: "gone" }))).toEqual(["Agent gone"]);
	});
});

describe("the Work list's conversations", () => {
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
		expect(list.rest).toHaveLength(2);
		const [removed, known] = list.rest;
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
		expect(list.rest.map((item) => workItemWords(item))).toEqual(["Said on Beta", "Said on Alpha"]);
		expect(list.rest.filter((item) => item.view)).toHaveLength(1);
		const keys = list.rest.map((item) => item.key);
		expect(new Set(keys).size).toBe(keys.length);
	});

	it("puts the conversation named first ahead of the rows not pinned, even one that waits", () => {
		const census = model(
			[hub("alpha", "Alpha Mac", [agent("asks", "input"), agent("fresh", "waiting"), agent("pin", "waiting", { pinned: true })])],
			[said("alpha", "Alpha Mac", [talk("fresh", 50, "Started from New"), talk("pin", 1, "Pinned words")])],
		);
		expect(names(listOf(census).rest)).toEqual(["Agent asks", "Agent fresh"]);
		const list = listOf(census, recentKey("alpha", "cnv-fresh"));
		expect(names(list.rest)).toEqual(["Agent fresh", "Agent asks"]);
		expect(names(list.pinned)).toEqual(["Agent pin"]);
		// A key no row has changes nothing.
		expect(names(listOf(census, recentKey("alpha", "cnv-none")).rest)).toEqual(["Agent asks", "Agent fresh"]);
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
		const words = Object.fromEntries(list.rest.map((item) => [workItemName(item), workItemWords(item)]));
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
