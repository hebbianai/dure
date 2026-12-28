import { describe, expect, it } from "vitest";
import type { WorkConversationRow } from "@/lib/work/conversationList";
import {
	changeRow,
	groupDropChange,
	noChoices,
	organizeWorkRows,
	placedWorkRows,
	repositoryProject,
	rowChoices,
	withGroupFolded,
} from "@/lib/work/workSections";

function row(key: string): WorkConversationRow {
	return { key, waits: false };
}

type ProjectRow = WorkConversationRow & { project?: string };

/** One of the app's agents in `project`, under this computer's `manager`.
 * It runs on this computer unless `profile` names a server. */
function agent(id: string, project: string, manager?: string, leads = false, profile = "local"): ProjectRow {
	return {
		key: `${profile}\n${id}`,
		waits: false,
		project,
		agent: { id, profile, managed: manager !== undefined, ...(manager ? { lead: `local\n${manager}` } : {}), leads, needsPerson: false, session: "live" },
	};
}

const projectOf = (each: ProjectRow) => (each.project ? { id: `p-${each.project}`, name: each.project } : undefined);

/** Each group's name with its agents' ids, an agent under its lead marked ">". */
function shape(rows: readonly ProjectRow[], choices = noChoices) {
	return organizeWorkRows({ rows, every: rows }, choices, projectOf).groups.map((group) => [
		group.name ?? null,
		...group.rows.map((each) => `${group.under.has(each.key) ? ">" : ""}${each.agent?.id ?? each.key}`),
	]);
}

describe("Work sections", () => {
	it("brings a search result into its new section, before the rest", () => {
		const rows = Array.from({ length: 3 }, (_, i) => row(String(i)));
		const result = row("server\nmanaged");
		const list = { rows, every: [...rows, result] };
		const first = changeRow(noChoices, result, { operation: "move", section: "  Cafe\u0301 " });
		const next = changeRow(first, rows[1], { operation: "move", section: "Café" });
		const view = organizeWorkRows(list, next);
		expect(view.names).toEqual(["Café"]);
		expect(view.groups.map(({ key, name, section, rows: held }) => [key, name, section, held])).toEqual([
			["section:Café", "Café", true, [rows[1], result]],
			["other", undefined, false, [rows[0], rows[2]]],
		]);
		expect(view.rows).toEqual([rows[1], result, rows[0], rows[2]]);
		expect(organizeWorkRows(list, changeRow(first, result, { operation: "ungroup" }))).toMatchObject({
			rows,
			names: [],
			groups: [{ key: "other", rows }],
		});
	});

	it("keeps a waiting row at the top only once and remembers where it returns", () => {
		const a = row("a");
		const b = row("b");
		const c = { ...row("c"), waits: true };
		const choices = changeRow(noChoices, c, { operation: "move", section: "Build" });
		const rows = [c, a, b];
		const view = organizeWorkRows({ rows, every: rows }, choices);
		expect(view.names).toEqual(["Build"]);
		expect(view.urgent).toEqual([c]);
		expect(view.rows).toEqual(rows);
		expect(view.groups.map((group) => group.name)).toEqual([undefined]);
		const quiet = [a, b, { ...c, waits: false }];
		expect(organizeWorkRows({ rows: quiet, every: quiet }, choices).groups[0]).toMatchObject({
			name: "Build",
			rows: [quiet[2]],
		});
	});

	it("hides only the declined start and message the person removed", () => {
		const declined = (at: number, seq = 1): WorkConversationRow => ({
			key: "local\na", waits: true, startWaits: true,
			direct: {
				key: "talk", source: { profile: "local" }, conversation: "dm", kind: "dm", with: [],
				newest: { seq, atMs: 5, text: "hello", files: 0, author: "me" }, unread: 0, lastReadSeq: 1,
				failedStart: { stage: "folder_not_trusted", startFailedAtMs: at },
			},
		});
		const first = declined(10);
		const choices = changeRow(noChoices, first, { operation: "hide" });
		expect(rowChoices(first, choices).hidden).toBe(true);
		expect(rowChoices(declined(11), choices).hidden).toBe(false);
		expect(rowChoices(declined(10, 2), choices).hidden).toBe(false);
		expect(rowChoices({ ...first, direct: { ...first.direct!, asking: 1 } }, choices).hidden).toBe(false);
		const cached = { ...first, startWaits: false, direct: { ...first.direct!, failedStart: undefined } };
		expect(rowChoices(cached, choices).hidden).toBe(true);
		expect(rowChoices({ ...cached, agent: agent("a", "web").agent }, choices).hidden).toBe(false);
	});

	it("lets go of a declined start that holds unsent words, but of no other failed start (#4391)", () => {
		const failed = (stage: "folder_not_trusted" | "runtime_launch"): WorkConversationRow => ({
			key: "local\na", waits: true, startWaits: true,
			direct: {
				key: "talk", source: { profile: "local" }, conversation: "dm", kind: "dm", with: [], notSent: true,
				newest: { seq: 1, atMs: 5, text: "hello", files: 0, author: "me" }, unread: 0, lastReadSeq: 1,
				failedStart: { stage, startFailedAtMs: 10 },
			},
		});
		const declined = failed("folder_not_trusted");
		expect(rowChoices(declined, noChoices)).toMatchObject({ hidden: false, canHide: true });
		expect(changeRow(noChoices, declined, { operation: "hide" }).hidden).toEqual({ "local\na": '["dm",1]@10' });
		// After a restart the desktop hasn't read the start again, but still keeps the unsent words.
		const { failedStart: _, ...unread } = declined.direct!;
		const restarted: WorkConversationRow = { ...declined, waits: false, startWaits: false, direct: unread };
		const hidden = changeRow(noChoices, declined, { operation: "hide" });
		expect(rowChoices(restarted, hidden)).toMatchObject({ hidden: true, canHide: true });
		expect(rowChoices(restarted, noChoices)).toMatchObject({ hidden: false, canHide: false });
		const newer = { ...restarted, direct: { ...unread, newest: { ...unread.newest, seq: 2 } } };
		expect(rowChoices(newer, hidden)).toMatchObject({ hidden: false, canHide: false });
		const other = failed("runtime_launch");
		expect(rowChoices(other, noChoices).canHide).toBe(false);
		expect(rowChoices({ ...other, direct: { ...other.direct!, notSent: false } }, noChoices).canHide).toBe(false);
	});

	it("holds a row while nobody knows whether its agent has a message of the person's, also a hidden one (#4301)", () => {
		const talk: WorkConversationRow = {
			key: "local\na", waits: false,
			direct: {
				key: "talk", source: { profile: "local" }, conversation: "dm", kind: "dm",
				with: [{ principal: "p-a", kind: "agent", agentId: "a" }],
				newest: { seq: 1, atMs: 5, text: "do it", files: 0, author: "me" }, unread: 0, lastReadSeq: 1,
			},
		};
		const hidden = changeRow(noChoices, talk, { operation: "hide" });
		expect(rowChoices(talk, hidden)).toMatchObject({ hidden: true, canHide: true });
		const lost: WorkConversationRow = { ...talk, direct: { ...talk.direct!, messagesUnconfirmed: true } };
		expect(rowChoices(lost, hidden)).toMatchObject({ hidden: false, canHide: false });
		// Its agent was removed and answers nothing any more: nothing holds it.
		const gone = { ...lost, direct: { ...lost.direct!, with: [{ principal: "p-a", kind: "agent" as const, agentId: "a", here: false }] } };
		expect(rowChoices(gone, hidden)).toMatchObject({ hidden: true, canHide: true });
		// Nor does anything hold the row of a stopped agent, which takes nothing
		// until it is resumed. Resumed, its row comes back.
		const run = (session: "live" | "ended") => ({ id: "a", profile: "local", managed: false, leads: false, needsPerson: false, session });
		expect(rowChoices({ ...lost, agent: run("ended") }, hidden)).toMatchObject({ hidden: true, canHide: true });
		expect(rowChoices({ ...lost, agent: run("live") }, hidden)).toMatchObject({ hidden: false, canHide: false });
	});

	it("keeps a declined start hidden that was hidden before its row knew of the start (#4391)", () => {
		const plain = {
			key: "local\na", waits: false,
			direct: {
				key: "talk", source: { profile: "local" }, conversation: "dm", kind: "dm" as const, with: [],
				newest: { seq: 1, atMs: 5, text: "hello", files: 0, author: "me" }, unread: 0, lastReadSeq: 1,
			},
		};
		const choices = changeRow(noChoices, plain, { operation: "hide" });
		const declined = { ...plain, direct: { ...plain.direct, failedStart: { stage: "folder_not_trusted" as const, startFailedAtMs: 10 } } };
		expect(rowChoices(declined, choices).hidden).toBe(true);
	});

	it("keeps the last hidden row reachable and surfaces a request without hiding the agent", () => {
		const a = row("local\na");
		const choices = changeRow(noChoices, a, { operation: "hide" });
		expect(organizeWorkRows({ rows: [a], every: [a] }, choices)).toMatchObject({ rows: [], hidden: [a] });
		const request = {
			...a, waits: true,
			agent: { profile: "local", id: "a", managed: false, leads: false, session: "live", needsPerson: true },
		} as const;
		expect(rowChoices(request, choices)).toMatchObject({ hidden: false, canHide: false });
		expect(organizeWorkRows({ rows: [request], every: [request] }, choices).rows).toEqual([request]);
	});
});

describe("the Work list's groups (#2651)", () => {
	it("stands by project, by name, with the conversations of no known project last", () => {
		const rows = [agent("w1", "web"), row("far"), agent("d1", "data"), agent("w2", "web")];
		expect(shape(rows)).toEqual([
			["data", "d1"],
			["web", "w1", "w2"],
			[null, "far"],
		]);
	});

	it("puts the person's sections before the projects, and a row in one place only", () => {
		const rows = [agent("w1", "web"), agent("d1", "data"), agent("w2", "web")];
		const choices = changeRow(noChoices, rows[2], { operation: "move", section: "Zoo" });
		expect(shape(rows, choices)).toEqual([
			["Zoo", "w2"],
			["data", "d1"],
			["web", "w1"],
		]);
	});

	it("puts each lead first with its workers right under it", () => {
		const rows = [
			agent("solo", "web"),
			agent("fix", "web", "lead"),
			agent("lead", "web", undefined, true),
			agent("tests", "web", "lead"),
			agent("other-lead", "web", undefined, true),
		];
		expect(shape(rows)).toEqual([["web", "lead", ">fix", ">tests", "other-lead", "solo"]]);
	});

	it("leaves a worker on its own where its lead stands in another group", () => {
		const lead = agent("lead", "web", undefined, true);
		const elsewhere = agent("crawler", "data", "lead");
		const moved = agent("notes", "web", "lead");
		const rows = [lead, elsewhere, moved, agent("fix", "web", "lead")];
		const choices = changeRow(noChoices, moved, { operation: "move", section: "Release" });
		expect(shape(rows, choices)).toEqual([
			["Release", "notes"],
			["data", "crawler"],
			["web", "lead", ">fix"],
		]);
	});

	it("takes a worker that waits out of its lead's group, to the top", () => {
		const waiting = { ...agent("fix", "web", "lead"), waits: true };
		const rows = [waiting, agent("lead", "web", undefined, true)];
		const view = organizeWorkRows({ rows, every: rows }, noChoices, projectOf);
		expect(view.urgent).toEqual([waiting]);
		expect(shape(rows)).toEqual([["web", "lead"]]);
	});

	it("groups copies of one repository as one, and joins nothing by a shared name alone", () => {
		const projects = [
			{ id: "p-web", name: "web", path: "/repo/web", repositoryKey: "example.com/team/web" },
			{ id: "p-web-on-server", name: "web", path: "/srv/web", sshHostId: "server", repositoryKey: "example.com/team/web" },
			{ id: "p-other", name: "web", path: "/repo/other" },
		];
		expect(repositoryProject(projects, "p-web-on-server")).toEqual({ id: "p-web", name: "web" });
		expect(repositoryProject(projects, "p-other")).toEqual({ id: "p-other", name: "web" });
		expect(repositoryProject(projects, "p-gone")).toBeUndefined();
		expect(repositoryProject(projects, undefined)).toBeUndefined();
	});

	it("disambiguates local and SSH projects with the same name while keeping unique names plain (#2174)", () => {
		const hosts = [{ id: "h1", name: "build-box" }];
		const projects = [
			{ id: "p-local-dure", name: "dure", path: "/Users/dev/dure" },
			{ id: "p-ssh-dure", name: "dure", path: "/srv/dure", sshHostId: "h1" },
			{ id: "p-solo", name: "solo", path: "/Users/dev/solo" },
		];
		expect(repositoryProject(projects, "p-local-dure", hosts)).toEqual({
			id: "p-local-dure",
			name: "dure",
			hint: "dev/dure",
		});
		expect(repositoryProject(projects, "p-ssh-dure", hosts)).toEqual({
			id: "p-ssh-dure",
			name: "dure",
			hint: "build-box",
		});
		expect(repositoryProject(projects, "p-solo", hosts)).toEqual({
			id: "p-solo",
			name: "solo",
		});
		const rows = [
			agent("a-local", "p-local-dure"),
			agent("a-ssh", "p-ssh-dure"),
			agent("a-solo", "p-solo"),
		];
		const view = organizeWorkRows({ rows, every: rows }, noChoices, (each) =>
			repositoryProject(projects, each.project, hosts),
		);
		expect(view.groups.map(({ name, hint }) => [name, hint])).toEqual([
			["dure", "build-box"],
			["dure", "dev/dure"],
			["solo", undefined],
		]);
	});

	it("puts the pinned rows first among the groups, in the order they were pinned", () => {
		/** The row with its agent pinned at that place among the pinned ones. */
		const pinnedAt = (each: ProjectRow, at: number): ProjectRow =>
			each.agent ? { ...each, agent: { ...each.agent, pinned: at } } : each;
		const rows = [agent("a", "web"), agent("b", "docs"), pinnedAt(agent("c", "web", "a"), 1), pinnedAt(agent("d", "web"), 0)];
		const waits = { ...pinnedAt(agent("waits", "web"), 2), waits: true };
		const ended = pinnedAt(agent("ended", "web"), 3);
		const hidden = pinnedAt(agent("hidden", "web"), 4);
		let choices = changeRow(noChoices, rows[3], { operation: "move", section: "Release" });
		choices = changeRow(choices, hidden, { operation: "hide" });
		const list = { rows: [...rows, waits, hidden], every: [...rows, waits, hidden, ended] };
		const organized = organizeWorkRows(list, choices, projectOf);
		expect(organized.groups.map((group) => [group.pinned ? "(pinned)" : group.name, ...group.rows.map((each) => each.agent?.id)])).toEqual([
			// Out of its section and from under its lead, with no lead's indent; and
			// one the list left out shows, since the person pinned it.
			["(pinned)", "d", "c", "ended"],
			["docs", "b"],
			["web", "a"],
		]);
		expect(organized.groups[0]).toMatchObject({ key: "pinned", section: false, under: new Set() });
		// What waits stays on top, and what is hidden stays hidden, pinned or not.
		expect(organized.urgent.map((each) => each.agent?.id)).toEqual(["waits"]);
		expect(organized.hidden.map((each) => each.agent?.id)).toEqual(["hidden"]);
		expect(placedWorkRows(list, choices, projectOf).slice(0, 3).map(({ place }) => place.kind)).toEqual([
			"waiting",
			"pinned",
			"pinned",
		]);
		// No pin, no such group.
		const plain = [agent("a", "web"), agent("b", "docs")];
		expect(organizeWorkRows({ rows: plain, every: plain }, noChoices, projectOf).groups.some((group) => group.pinned)).toBe(false);
	});

	it("says what a row dropped on a group changes: into a section, or out of one on its own project's group", () => {
		const plain = agent("plain", "web");
		const grouped = agent("grouped", "web");
		const unknown: ProjectRow = { key: "far", waits: false };
		let choices = changeRow(noChoices, grouped, { operation: "move", section: "Release" });
		choices = changeRow(choices, unknown, { operation: "move", section: "Release" });
		const drop = (each: ProjectRow, group: { key: string; name?: string; section: boolean }) =>
			groupDropChange(each, choices, group, projectOf);
		const release = { key: "section:Release", name: "Release", section: true };
		const web = { key: "project:p-web", name: "web", section: false };
		expect(drop(plain, release)).toEqual({ operation: "move", section: "Release" });
		expect(drop(grouped, { key: "section:Later", name: "Later", section: true })).toEqual({ operation: "move", section: "Later" });
		expect(drop(grouped, release)).toBeUndefined();
		expect(drop(grouped, web)).toEqual({ operation: "ungroup" });
		expect(drop(plain, web)).toBeUndefined();
		// A row's project is a fact: another project's group takes it nowhere.
		expect(drop(grouped, { key: "project:p-docs", name: "docs", section: false })).toBeUndefined();
		expect(drop(unknown, { key: "other", section: false })).toEqual({ operation: "ungroup" });
		expect(drop(unknown, web)).toBeUndefined();
	});

	it("says where each row stands, in the list's order, and names the rows it doesn't show", () => {
		const waits = { ...agent("waits", "web"), waits: true };
		const rows: ProjectRow[] = [agent("docs-1", "docs"), waits, agent("web-1", "web"), agent("grouped", "web"), row("unknown")];
		const leftOut = agent("ended", "web");
		const hidden = agent("hidden", "web");
		let choices = changeRow(noChoices, rows[3], { operation: "move", section: "Release" });
		choices = changeRow(choices, hidden, { operation: "hide" });
		const placed = placedWorkRows({ rows: [...rows, hidden], every: [...rows, hidden, leftOut] }, choices, projectOf);
		expect(placed.map(({ row: each, place }) => [each.key.split("\n")[1] ?? each.key, place])).toEqual([
			["waits", { kind: "waiting" }],
			["grouped", { kind: "section", key: "section:Release", name: "Release" }],
			["docs-1", { kind: "project", key: "project:p-docs", name: "docs" }],
			["web-1", { kind: "project", key: "project:p-web", name: "web" }],
			["unknown", { kind: "other" }],
			["hidden", { kind: "not_shown" }],
			["ended", { kind: "not_shown" }],
		]);
	});

	it("keeps two that manage each other, in their order", () => {
		expect(shape([agent("a", "web", "b"), agent("b", "web", "a")])).toEqual([["web", "a", ">b"]]);
	});

	it("folds a group and opens it again, and changes nothing where it stands so already", () => {
		const folded = withGroupFolded(noChoices, "project:p-web", true);
		expect(folded.folded).toEqual({ "project:p-web": "1" });
		expect(withGroupFolded(folded, "project:p-web", true)).toBe(folded);
		expect(withGroupFolded(folded, "project:p-web", false).folded).toEqual({});
		expect(withGroupFolded(noChoices, "project:p-web", false)).toBe(noChoices);
	});
});
