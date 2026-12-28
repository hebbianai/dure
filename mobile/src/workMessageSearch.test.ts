import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { PersonalOutcome, PersonalQuery } from "./personalCommands";
import { createWorkMessageSearch, type WorkMatches } from "./workMessageSearch";

const place = (id: string) => ({ id, hubId: id, label: id });
const hub = (id: string) => ({
	hubId: id, hubLabel: id, sessions: [], reachable: true, personal: true as const, personalSearchV1: true as const,
});
const page = (answer: string, data: object) => ({ result: { answer: { answer, with: data } } });
const found = (body: string, createdAtMs = 1) => page("found", {
	complete: true, hits: [{ id: "m-1", conversation: "same", seq: 1, body, author: "prn-agent", createdAtMs }],
});
const recent = (project: string) => page("recent", { items: [{
	conversation: "same", kind: "dm", with: [{ principal: "prn-agent", kind: "agent", name: "review", project }],
	newest: { seq: 60, atMs: 100, author: "prn-agent", text: "Done" },
}] });
const source = (id: string) => ({
	id, label: id, reachable: true, readAtMs: 100,
	rows: [{
		conversation: "same", kind: "dm" as const, with: [{ principal: "prn-agent", kind: "agent" as const, name: "review", project: "Atlas" }],
		newest: { seq: 60, atMs: 100, author: "prn-agent", text: "Done", files: 0 }, unread: 0, lastReadSeq: 60,
	}],
});
const query = vi.fn<(id: string, query: PersonalQuery) => Promise<PersonalOutcome>>();
let result: WorkMatches;
const show = (next: WorkMatches) => { result = next; };
beforeEach(() => { vi.useFakeTimers(); query.mockReset(); });
afterEach(() => { vi.useRealTimers(); });

it("uses the listed conversation for both authors without asking for recent again", async () => {
	const search = createWorkMessageSearch(query);
	const observe = (said: ReturnType<typeof source>[]) => search.observe([place("Desk")], { Desk: hub("Desk") }, {}, new Map(), said);
	observe([]);
	const desk = source("Desk");
	observe([desk]);
	query.mockResolvedValueOnce(page("found", { complete: true, hits: [
		{ id: "m-1", conversation: "same", seq: 1, body: "Check timeout", author: "person", createdAtMs: 1 },
		{ id: "m-2", conversation: "same", seq: 2, body: "Fixed timeout", author: "prn-agent", createdAtMs: 2 },
	] }));
	search.look({ query: "timeout" }, show);
	await vi.advanceTimersByTimeAsync(300);
	expect(query.mock.calls.map(([, asked]) => asked.read)).toEqual(["search"]);
	expect(result.hits.map(({ message }) => [message.body, message.shownAs])).toEqual([
		["Fixed timeout", "agent"], ["Check timeout", "local"],
	]);
	expect(result.hits[0].talk.source).toBe(desk);
});

it("pages only for missing conversations on the same computer and stops when they are found", async () => {
	const search = createWorkMessageSearch(query);
	const desk = source("Desk");
	const other = source("Other");
	other.rows[0].conversation = "older";
	search.observe([place("Desk")], { Desk: hub("Desk") }, {}, new Map(), [other, desk]);
	query.mockResolvedValueOnce(page("found", { complete: true, hits: [
		{ id: "m-1", conversation: "same", seq: 1, body: "Check timeout", author: "person", createdAtMs: 3 },
		{ id: "m-2", conversation: "older", seq: 2, body: "Fixed timeout", author: "person", createdAtMs: 2 },
	] })).mockResolvedValue(page("recent", {
		items: other.rows, next: { atMs: 100, conversation: "older" },
	}));
	search.look({ query: "timeout" }, show);
	await vi.advanceTimersByTimeAsync(300);
	expect(query.mock.calls.map(([id, asked]) => [id, asked.read])).toEqual([["Desk", "search"], ["Desk", "recent"]]);
	expect(result.hits.map(({ talk, message }) => [talk.source.id, talk.row.conversation, message.shownAs]))
		.toEqual([["Desk", "same", "local"], ["Desk", "older", "local"]]);
	expect(result.missed).toEqual([]);
});

it("keeps same-named agents and matching conversation IDs separate, including past the recent page", async () => {
	const search = createWorkMessageSearch(query);
	const hubs = { Desk: hub("Desk"), Lab: hub("Lab"), Broken: hub("Broken"), Away: { ...hub("Away"), reachable: false } };
	search.observe(Object.keys(hubs).map(place), hubs, {}, new Map());
	query.mockImplementation(async (id, asked) => {
		if (id === "Broken") throw new Error("failed");
		if (asked.read === "recent") return asked.after ? recent(id === "Desk" ? "Atlas" : "Beacon")
			: page("recent", { items: [], next: { atMs: 100, conversation: "newer" } });
		return found("pool timeout", id === "Desk" ? 1 : 2);
	});
	search.look({ query: "pool" }, show);
	search.look({ query: " pool\ttimeout " }, show);
	expect(query).not.toHaveBeenCalled();
	await vi.advanceTimersByTimeAsync(300);
	expect(query.mock.calls.filter(([, asked]) => asked.read === "search")).toHaveLength(3);
	expect(query.mock.calls.some(([id]) => id === "Away")).toBe(false);
	expect(result.hits.map(({ talk }) => [talk.source.id, talk.row.with[0].name, talk.row.with[0].project]))
		.toEqual([["Lab", "review", "Beacon"], ["Desk", "review", "Atlas"]]);
	expect(result.missed.map(({ computer }) => computer).sort()).toEqual(["Away", "Broken"]);
	expect(result.pending).toBe(false);
});

it("treats a workspace that does not yet exist as empty and names only the server that needs an update", async () => {
	const search = createWorkMessageSearch(query);
	const server = JSON.stringify(["Desk", "build"]);
	search.observe([place("Desk"), { id: server, hubId: "Desk", label: "Build" }], { Desk: hub("Desk") }, {}, new Map());
	query.mockResolvedValueOnce({ failed: "remote_unsupported" })
		.mockResolvedValueOnce({ result: { schemaVersion: 1, refused: { reason: "unsupported" } } });
	search.look({ query: "timeout" }, show);
	await vi.advanceTimersByTimeAsync(300);
	expect(result).toEqual({ hits: [], missed: [{ computer: "Build", why: "old" }], pending: false, more: false });
	expect(query).toHaveBeenCalledTimes(2);
});

it("keeps searches beyond 256 UTF-8 bytes local and cancels earlier words", async () => {
	const search = createWorkMessageSearch(query);
	search.observe([place("Desk")], { Desk: hub("Desk") }, {}, new Map());
	const limit = "🔍".repeat(64);
	search.look({ query: "pool" }, show);
	search.look({ query: `${limit}x` }, show);
	await vi.advanceTimersByTimeAsync(300);
	expect(query).not.toHaveBeenCalled();
	expect(result).toEqual({ hits: [], missed: [], pending: false, more: false });
	query.mockResolvedValue(page("found", { complete: true, hits: [] }));
	search.look({ query: limit }, show);
	await vi.advanceTimersByTimeAsync(300);
	expect(query).toHaveBeenCalledWith("Desk", { read: "search", kinds: ["dm"], text: limit, limit: 50 });
});

it.each([
	{ failedStart: { stage: "folder_not_trusted", startFailedAtMs: 1 } },
	{ with: [{ principal: "person", kind: "person" }] },
])("stops paging after finding an excluded conversation without reporting a partial search, %o", async (excluded) => {
	const search = createWorkMessageSearch(query);
	search.observe([place("Desk")], { Desk: hub("Desk") }, {}, new Map());
	const item = {
		conversation: "same", kind: "dm", with: [{ principal: "prn-agent", kind: "agent", name: "review" }],
		newest: { seq: 3, atMs: 10, author: "prn-agent", text: "Done" }, ...excluded,
	};
	query.mockResolvedValueOnce(found("timeout")).mockResolvedValue(page("recent", {
		items: [item], next: { atMs: 10, conversation: "same" },
	}));
	search.look({ query: "timeout" }, show);
	await vi.advanceTimersByTimeAsync(300);
	expect(query).toHaveBeenCalledTimes(2);
	expect(result).toEqual({ hits: [], missed: [], pending: false, more: false });
});

it("searches a shared account once through the pairing that supports it", async () => {
	const search = createWorkMessageSearch(query);
	const holder = { hubId: "old", label: "Desk" };
	search.observe([place("old"), place("new")], {
		old: { ...hub("old"), personalSearchV1: undefined }, new: hub("new"),
	}, {}, new Map([["old", holder], ["new", holder]]));
	query.mockImplementation(async (_, asked) => asked.read === "search" ? found("timeout") : recent("Atlas"));
	search.look({ query: "timeout" }, show);
	await vi.advanceTimersByTimeAsync(300);
	expect(query.mock.calls.map(([id]) => id)).toEqual(["new", "new"]);
	expect(result.hits[0].talk.source.id).toBe("new");
	expect(result.missed).toEqual([]);
});

it("drops a selection and stale list metadata when the same pairing changes account", async () => {
	const search = createWorkMessageSearch(query);
	const desk = source("Desk");
	const observe = (user: string) => search.observe([place("Desk")], {
		Desk: { ...hub("Desk"), account: { user, host_key_fingerprints: ["key"] } },
	}, {}, new Map(), [desk]);
	query.mockImplementation(async (_, asked) => asked.read === "search" ? found("timeout") : recent("Beacon"));
	observe("first");
	search.look({ query: "timeout" }, show);
	await vi.advanceTimersByTimeAsync(300);
	const match = { ...result.hits[0].talk, match: 1 };
	search.select(match);
	expect(search.selected?.row.with[0].project).toBe("Atlas");
	observe("second");
	expect(search.selected).toBeUndefined();
	search.select(match);
	expect(search.selected).toBeUndefined();
	await vi.advanceTimersByTimeAsync(300);
	expect(result.hits[0].talk.row.with[0].project).toBe("Beacon");
});

it("discards late answers on a new query, changed account or removed pairing", async () => {
	const search = createWorkMessageSearch(query);
	const observe = (user: string) => search.observe([place("Desk")], {
		Desk: { ...hub("Desk"), account: { user, host_key_fingerprints: ["key"] } },
	}, {}, new Map());
	const finish: (() => void)[] = [];
	query.mockImplementation(async (_, asked) => asked.read === "search"
		? new Promise((resolve) => finish.push(() => resolve(found(asked.text))))
		: recent("Atlas"));
	observe("first");
	search.look({ query: "private" }, show);
	await vi.advanceTimersByTimeAsync(300);
	search.look({ query: "new" }, show);
	finish[0]();
	await vi.advanceTimersByTimeAsync(300);
	expect(result.hits).toEqual([]);
	observe("second");
	finish[1]();
	await vi.advanceTimersByTimeAsync(300);
	expect(result.hits).toEqual([]);
	finish[2]();
	await vi.advanceTimersByTimeAsync(0);
	expect(result.hits.map(({ message }) => message.body)).toEqual(["new"]);
	search.observe([], {}, {}, new Map());
	expect(result.hits).toEqual([]);
});
