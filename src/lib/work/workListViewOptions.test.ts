import { describe, expect, it } from "vitest";
import { t } from "@/lib/i18n";
import { agentKey, type WorkConversationRow } from "@/lib/work/conversationList";
import {
	DEFAULT_WORK_LIST_VIEW_OPTIONS,
	hasActiveWorkListFilter,
	hasCustomWorkListView,
	projectWorkListView,
	resetWorkListViewOptions,
	sanitizeWorkListViewOptions,
	type WorkListViewOptions,
	workRowConnection,
} from "@/lib/work/workListViewOptions";
import { changeRow, noChoices } from "@/lib/work/workSections";
import { agentFixture } from "@/test/agentFixtures";
import type { Agent } from "@/types";

type TestRow = WorkConversationRow & {
	readonly project?: string;
	readonly label?: string;
	readonly agent?: NonNullable<WorkConversationRow["agent"]> & {
		readonly app?: Agent;
	};
};

function makeAgentRow(
	id: string,
	options: {
		project?: string;
		label?: string;
		profile?: string;
		pinned?: number;
		waits?: boolean;
		unread?: number;
		lead?: string;
		leads?: boolean;
		sshHostId?: string;
	} = {},
): TestRow {
	const profile = options.profile ?? "local";
	return {
		key: `${profile}\n${id}`,
		waits: options.waits ?? false,
		project: options.project,
		label: options.label ?? id,
		agent: {
			id,
			profile,
			managed: options.lead !== undefined,
			...(options.lead ? { lead: `${profile}\n${options.lead}` } : {}),
			leads: options.leads ?? false,
			needsPerson: false,
			session: "live",
			...(options.pinned !== undefined ? { pinned: options.pinned } : {}),
			app: agentFixture({
				id,
				name: options.label ?? id,
				projectId: options.project ?? "proj-1",
				...(options.sshHostId
					? {
							sessionKind: "ssh",
							runtimeBinding: {
								schemaVersion: 1,
								runtime: "hmux_managed_v1",
								source: "ssh",
								hostId: options.sshHostId,
								backendProfileId: options.sshHostId,
								sessionId: `sess-${id}`,
								workspaceId: "ws-ssh",
								createIdempotencyKey: `create-${id}`,
								commandBridgeNonce: `nonce-${id}`,
							},
						}
					: {}),
			}),
		},
		...(options.unread !== undefined
			? {
					atMs: 1_000,
					direct: {
						key: `${profile} dm-${id}`,
						conversation: `dm-${id}`,
						kind: "dm",
						with: [{ principal: `p-${id}`, kind: "agent", agentId: id, name: id }],
						newest: { seq: 1, atMs: 1_000, author: `p-${id}`, text: "hi", files: 0 },
						unread: options.unread,
						lastReadSeq: 1 - options.unread,
						source: { profile },
					},
				}
			: {}),
	};
}

const projectOf = (row: TestRow) =>
	row.project ? { id: `p-${row.project}`, name: row.project } : undefined;
const nameOf = (row: TestRow) => row.label ?? row.key;

describe("workListViewOptions", () => {
	it("shows waiting children immediately under their lead without counting the lead as waiting", () => {
		const lead = makeAgentRow("lead");
		const child = (id: string) => ({
			key: agentKey("local", id), waits: true, startWaits: true,
			child: { agentId: id, name: id, profile: "local", lead: lead.key },
		});
		const rows = [child("login"), child("folder"), lead];
		const view = projectWorkListView({
			list: { rows, every: rows }, choices: noChoices, view: DEFAULT_WORK_LIST_VIEW_OPTIONS,
		});
		expect(view.urgent).toEqual([lead, rows[0], rows[1]]);
		expect([...view.under]).toEqual(["local\nlogin", "local\nfolder"]);
		expect(view.visibleCount).toBe(3);
		expect(lead.waits).toBe(false);
	});

	it("sanitizes damaged or partial persisted view options safely", () => {
		expect(sanitizeWorkListViewOptions(null)).toEqual(
			DEFAULT_WORK_LIST_VIEW_OPTIONS,
		);
		expect(
			sanitizeWorkListViewOptions({
				organizeBy: "invalid",
				sortBy: "name",
				filterBy: "working",
				showSections: { pinned: false, recents: true, groups: "yes" },
				showPreviews: false,
				bandFolded: { projects: true, bogus: true, recents: false },
				customSections: ["  Sprint 1  ", "", "Sprint 1", "QA\x00Bad", "Release"],
			}),
		).toEqual({
			organizeBy: "project",
			sortBy: "name",
			filterBy: "working",
			showSections: { pinned: false, groups: true, recents: true },
			showPreviews: false,
			bandFolded: { projects: true },
			customSections: ["Sprint 1", "Release"],
		});
	});

	it("detects active filters and custom views and preserves custom sections on reset", () => {
		expect(hasActiveWorkListFilter(DEFAULT_WORK_LIST_VIEW_OPTIONS)).toBe(false);
		expect(hasCustomWorkListView(DEFAULT_WORK_LIST_VIEW_OPTIONS)).toBe(false);

		const customized: WorkListViewOptions = {
			...DEFAULT_WORK_LIST_VIEW_OPTIONS,
			organizeBy: "connection",
			filterBy: "unread",
			showPreviews: false,
			customSections: ["Release"],
		};
		expect(hasActiveWorkListFilter(customized)).toBe(true);
		expect(hasCustomWorkListView(customized)).toBe(true);
		expect(resetWorkListViewOptions(customized)).toEqual({
			...DEFAULT_WORK_LIST_VIEW_OPTIONS,
			customSections: ["Release"],
		});
	});

	it("resolves local and SSH connections for Work rows", () => {
		const projects = [
			{ id: "p-local", sshHostId: undefined },
			{ id: "p-remote", sshHostId: "host-build" },
		];
		const sshHosts = [{ id: "host-build", name: "Build Box" }];

		const localRow = makeAgentRow("a1", { project: "p-local" });
		const remoteByProject = makeAgentRow("a2", { project: "p-remote" });
		const remoteByProfile = makeAgentRow("a3", {
			project: "p-local",
			profile: "host-build",
			sshHostId: "host-build",
		});

		expect(workRowConnection(localRow, projects, sshHosts)).toEqual({
			key: "connection:local",
			name: t("common.backend.thisComputer"),
			kind: "local",
		});
		expect(workRowConnection(remoteByProject, projects, sshHosts)).toEqual({
			key: "connection:ssh:host-build",
			name: "Build Box",
			kind: "server",
		});
		expect(workRowConnection(remoteByProfile, projects, sshHosts)).toEqual({
			key: "connection:ssh:host-build",
			name: "Build Box",
			kind: "server",
		});
	});

	it("organizes by connection with This computer first and SSH hosts sorted alphabetically", () => {
		const rows = [
			makeAgentRow("s-zeta", { profile: "zeta", sshHostId: "zeta" }),
			makeAgentRow("local-1"),
			makeAgentRow("s-alpha", { profile: "alpha", sshHostId: "alpha" }),
		];
		const sshHosts = [
			{ id: "zeta", name: "Zeta" },
			{ id: "alpha", name: "Alpha" },
		];
		const projected = projectWorkListView({
			list: { rows, every: rows },
			choices: noChoices,
			view: { ...DEFAULT_WORK_LIST_VIEW_OPTIONS, organizeBy: "connection" },
			connectionOf: (row) => workRowConnection(row, [], sshHosts),
		});

		expect(projected.groupedBand?.key).toBe("connections");
		expect(projected.showGroupedBandHeader).toBe(true);
		expect(
			projected.groupedBand?.groups.map((group) => [
				group.name,
				group.remote,
				group.rows.map((row) => row.agent?.id),
			]),
		).toEqual([
			[t("common.backend.thisComputer"), false, ["local-1"]],
			["Alpha", true, ["s-alpha"]],
			["Zeta", true, ["s-zeta"]],
		]);
	});

	it("organizes in one list into Recents while keeping Pinned above when enabled", () => {
		const rows = [
			makeAgentRow("a", { project: "web", pinned: 0 }),
			makeAgentRow("b", { project: "data" }),
			makeAgentRow("c", { project: "web" }),
		];
		const projected = projectWorkListView({
			list: { rows, every: rows },
			choices: noChoices,
			view: { ...DEFAULT_WORK_LIST_VIEW_OPTIONS, organizeBy: "list" },
			projectOf,
		});

		expect(projected.groupedBand).toBeUndefined();
		expect(projected.pinnedGroup?.rows.map((r) => r.agent?.id)).toEqual(["a"]);
		expect(projected.recentsGroup?.rows.map((r) => r.agent?.id)).toEqual([
			"b",
			"c",
		]);
	});

	it("supports sorting by name and filtering by attention, working, and unread", () => {
		const rows = [
			makeAgentRow("z", { project: "web", label: "Zebra" }),
			makeAgentRow("a", { project: "web", label: "Alpha", unread: 2 }),
			makeAgentRow("m", { project: "web", label: "Middle", waits: true }),
		];
		const byName = projectWorkListView({
			list: { rows, every: rows },
			choices: noChoices,
			view: { ...DEFAULT_WORK_LIST_VIEW_OPTIONS, sortBy: "name" },
			projectOf,
			nameOf,
		});
		expect(
			byName.groupedBand?.groups[0]?.rows.map((row) => row.label),
		).toEqual(["Alpha", "Zebra"]);

		// Pinned rows always keep the user's pin order even when sorting by name (#5685).
		const pinnedRows = [
			makeAgentRow("zeta", { project: "web", label: "Zebra", pinned: 0 }),
			makeAgentRow("alpha", { project: "web", label: "Alpha", pinned: 1 }),
		];
		const pinnedByName = projectWorkListView({
			list: { rows: pinnedRows, every: pinnedRows },
			choices: noChoices,
			view: { ...DEFAULT_WORK_LIST_VIEW_OPTIONS, sortBy: "name" },
			projectOf,
			nameOf,
		});
		expect(pinnedByName.pinnedGroup?.rows.map((row) => row.label)).toEqual([
			"Zebra",
			"Alpha",
		]);

		const workingOnly = projectWorkListView({
			list: { rows, every: rows },
			choices: noChoices,
			view: { ...DEFAULT_WORK_LIST_VIEW_OPTIONS, filterBy: "working" },
			projectOf,
			displayStates: { z: "working", a: "waiting", m: "waiting" },
		});
		expect(workingOnly.totalBeforeFilter).toBe(3);
		expect(workingOnly.visibleCount).toBe(1);
		expect(
			workingOnly.groupedBand?.groups[0]?.rows.map((row) => row.agent?.id),
		).toEqual(["z"]);

		const unreadOnly = projectWorkListView({
			list: { rows, every: rows },
			choices: noChoices,
			view: { ...DEFAULT_WORK_LIST_VIEW_OPTIONS, filterBy: "unread" },
			projectOf,
		});
		expect(unreadOnly.visibleCount).toBe(1);
		expect(
			unreadOnly.groupedBand?.groups[0]?.rows.map((row) => row.agent?.id),
		).toEqual(["a"]);
	});

	it("renders empty custom sections as removable groups and folds Pinned back into projects when Pinned section is hidden", () => {
		const rows = [
			makeAgentRow("p1", { project: "web", pinned: 0 }),
			makeAgentRow("w1", { project: "web" }),
		];
		const choices = changeRow(noChoices, rows[1], {
			operation: "move",
			section: "Release",
		});
		const projected = projectWorkListView({
			list: { rows, every: rows },
			choices,
			view: {
				...DEFAULT_WORK_LIST_VIEW_OPTIONS,
				showSections: { pinned: false, groups: true, recents: true },
				customSections: ["Sprint", "Release"],
			},
			projectOf,
		});

		expect(projected.pinnedGroup).toBeUndefined();
		expect(projected.sectionNames).toEqual(["Release", "Sprint"]);
		expect(
			projected.sectionGroups.map((group) => [
				group.name,
				group.removable ?? false,
				group.rows.map((row) => row.agent?.id),
			]),
		).toEqual([
			["Release", false, ["w1"]],
			["Sprint", true, []],
		]);
		expect(
			projected.groupedBand?.groups[0]?.rows.map((row) => row.agent?.id),
		).toEqual(["p1"]);
		expect(projected.recentsGroup?.rows.map((row) => row.agent?.id)).toEqual([
			"p1",
			"w1",
		]);
	});

	it("moves cleanly finished ended agents into the finished bucket out of active groups", () => {
		const live = makeAgentRow("live-1", { project: "web" });
		const ended = makeAgentRow("ended-1", { project: "web" });
		ended.agent!.session = "ended";
		const endedPinned = makeAgentRow("ended-pinned", {
			project: "web",
			pinned: 0,
		});
		endedPinned.agent!.session = "ended";
		const projected = projectWorkListView({
			list: { rows: [live, ended, endedPinned], every: [live, ended, endedPinned] },
			choices: noChoices,
			view: DEFAULT_WORK_LIST_VIEW_OPTIONS,
			projectOf,
		});

		expect(projected.groupedBand?.groups[0]?.rows.map((r) => r.agent?.id)).toEqual([
			"live-1",
		]);
		expect(projected.pinnedGroup?.rows.map((r) => r.agent?.id)).toEqual([
			"ended-pinned",
		]);
		expect(projected.finished.map((r) => r.agent?.id)).toEqual(["ended-1"]);
	});

	it("keeps DM-less ended unfinished agents and their leads visible in active Work until dismissed", () => {
		const lead = makeAgentRow("lead-ended", { project: "web" });
		lead.agent!.session = "ended";
		lead.direct = undefined;
		const child = makeAgentRow("child-unfinished", { project: "web" });
		child.agent!.session = "ended";
		child.agent!.lead = lead.key;
		child.direct = undefined;
		const clean = makeAgentRow("clean-ended", { project: "web" });
		clean.agent!.session = "ended";
		clean.direct = undefined;

		// None of the DM-less ended rows are in `list.rows` (`leftOut` only).
		const list = { rows: [], every: [lead, child, clean] };
		const withUnfinished = projectWorkListView({
			list,
			choices: noChoices,
			view: DEFAULT_WORK_LIST_VIEW_OPTIONS,
			projectOf,
			finish: {
				nowMs: Date.now(),
				turns: new Map(),
				unfinished: { "local:child-unfinished": true },
			},
		});
		expect(
			withUnfinished.groupedBand?.groups[0]?.rows.map((r) => r.agent?.id),
		).toEqual(["lead-ended", "child-unfinished"]);
		expect(withUnfinished.finished.map((r) => r.agent?.id)).toEqual([
			"clean-ended",
		]);

		// Once dismissed, both child and its ended lead move into Finished.
		const afterDismiss = projectWorkListView({
			list,
			choices: noChoices,
			view: DEFAULT_WORK_LIST_VIEW_OPTIONS,
			projectOf,
			finish: {
				nowMs: Date.now(),
				turns: new Map(),
				unfinished: {},
			},
		});
		expect(afterDismiss.groupedBand).toBeUndefined();
		expect(afterDismiss.finished.map((r) => r.agent?.id)).toEqual([
			"lead-ended",
			"child-unfinished",
			"clean-ended",
		]);
	});
});
