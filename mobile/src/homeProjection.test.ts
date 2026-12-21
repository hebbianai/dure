import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { CensusModel } from "./censusView";
import { t } from "./i18n";
import type { HubProbeSession } from "./ipc";
import { homeRows, projectHome } from "./homeProjection";
import type { SpacesGrouping, SpacesViewOptions } from "@/lib/spaces/spacesViewOptions";
import { renderSessionSwitcher, SWITCHER_VIEW_OPTIONS } from "./sessionSwitcher";

const now = 1_700_000_000_000;
function session(
	id: string,
	activityAt: number,
	provider: "claude" | "codex",
	hostId?: string,
): HubProbeSession {
	return {
		session_id: id,
		session_name: id,
		workspace_id: "qa",
		session_class: "standalone",
		lifecycle: "ready",
		provider_id: provider,
		runner_principal: "qa",
		runner_instance: "i",
		channel_epoch: "e",
		host_instance_id: "h",
		terminal_epoch: "t",
		capabilities: [],
		ready: true,
		box_id: hostId ?? "this-laptop",
		box_label: hostId ?? "QA Mac",
		presentation: {
			activityAt,
			provider,
			kind: "agent",
			hostId,
			hostLabel: hostId ?? "QA Mac",
			projectId: id === "three" ? "p2" : "p1",
			projectName: id === "three" ? "Other" : "Dure",
			cwd: `/repo/${id}`,
			detail: `Detail ${id}`,
			displayState: id === "two" ? "blocked" : "working",
			// An older desktop still sends the Git marks the rows lost (#2906).
			...{ git: { worktree: 51, committed: 2, ahead: 0, behind: 6 } },
		},
	};
}
function fixture(): CensusModel {
	return {
		census: [],
		hubs: [
			{
				hubId: "qa",
				hubLabel: "QA Mac",
				reachable: true,
				sessions: [
					session("one", now - 180_000, "claude"),
					session("two", now - 60_000, "codex"),
					session("three", now - 3600_000, "codex", "remote"),
				],
			},
		],
		failures: [],
		busy: false,
		emptyMessage: "",
		layout: {
			placements: {
				one: {
					desktop: "Work",
					project: "Dure",
					order: 0,
					branch: "feature/one",
				},
				two: {
					desktop: "Personal",
					project: "Dure",
					order: 0,
					branch: "feature/two",
				},
				three: { desktop: "Personal", project: "Other", order: 1 },
			},
			desktop_order: ["Work", "Personal"],
		},
	};
}
let model: CensusModel;
const noop = () => {};

/** The session switcher over `model`'s groups, as a terminal opens it on
 * `current`. */
function switcher(
	options: SpacesViewOptions = SWITCHER_VIEW_OPTIONS,
	current = "one",
	open: (row: unknown) => void = noop,
) {
	return renderSessionSwitcher(projectHome(model, options, now).groups, options, current, undefined, now, open);
}
function titlesIn(container: ParentNode) {
	return [...container.querySelectorAll(".session-row__title")].map(
		(node) => node.textContent,
	);
}

function pinSession(id: string, pinned = true) {
	const row = model.hubs[0].sessions.find(session => session.session_id === id)!;
	row.presentation = { ...row.presentation, pinned };
}

beforeEach(() => {
	localStorage.clear();
	vi.useFakeTimers();
	vi.setSystemTime(now);
	model = fixture();
});
afterEach(() => {
	vi.useRealTimers();
	localStorage.clear();
	document.body.replaceChildren();
});

it.each<SpacesGrouping>([
	"space", "repository", "environment", "location", "updated", "status",
])("keeps pins first within the selected %s group in the switcher", (groupBy) => {
	const [one, two, three] = model.hubs[0].sessions;
	two.presentation = { ...one.presentation, pinned: true };
	three.presentation = {
		...three.presentation,
		activityAt: now - 7 * 24 * 60 * 60_000,
		displayState: "error",
		pinned: true,
	};
	model = {
		...model,
		layout: {
			...model.layout,
			placements: {
				...model.layout.placements,
				two: { ...model.layout.placements.one, order: 1 },
			},
		},
	};
	const options = { ...SWITCHER_VIEW_OPTIONS, groupBy };
	const groups = projectHome(model, options, now).groups;
	const selected = groups.find(group => group.rows.some(view => view.row.sessionId === "one"))!;
	expect(selected.rows.map(view => view.row.sessionId)).toEqual(["two", "one"]);
	const panel = renderSessionSwitcher(groups, options, "one", undefined, now, noop);
	expect(titlesIn(panel)).toEqual(["two", "one"]);
	expect(panel.querySelector(".list__heading")?.textContent).toContain(t("spaces.pane.pinned"));
	pinSession("two", false);
	const unpinned = switcher(options);
	expect(titlesIn(unpinned)).toEqual(["one", "two"]);
	expect(unpinned.querySelector(".list__heading")).toBeNull();
});

it("applies filters before showing pins and preserves ordering within the pinned band", () => {
	pinSession("one");
	pinSession("three");
	model = {
		...model,
		layout: {
			...model.layout,
			placements: { ...model.layout.placements, one: { ...model.layout.placements.one, desktop: "Personal" } },
		},
	};
	const options: SpacesViewOptions = { ...SWITCHER_VIEW_OPTIONS, orderBy: "updated" };
	const personal = (with_: SpacesViewOptions) =>
		projectHome(model, with_, now).groups.find(group => group.key === "Personal")?.rows.map(view => view.row.sessionId);
	expect(personal(options)).toEqual(["one", "three", "two"]);
	expect(personal({ ...options, filters: { ...options.filters, source: ["provider:codex"] } })).toEqual(["three", "two"]);
});

it("keeps switcher pins inside their Space and opens their original target", () => {
	pinSession("three");
	const options = SWITCHER_VIEW_OPTIONS;
	const open = vi.fn();
	const panel = switcher(options, "one", open);
	expect(titlesIn(panel)).toEqual(["one"]);
	panel.querySelector<HTMLButtonElement>('[data-group="Personal"]')!.click();
	expect(titlesIn(panel)).toEqual(["three", "two"]);
	panel.querySelector<HTMLButtonElement>('[data-session-id="three"]')!.click();
	expect(open).toHaveBeenCalledWith(expect.objectContaining({ sessionId: "three" }));
	panel.querySelector<HTMLButtonElement>('[data-group="Work"]')!.click();
	expect(titlesIn(panel)).toEqual(["one"]);
	const currentPinned = switcher(options, "three", open);
	expect(currentPinned.querySelector('[role="tab"][aria-selected="true"]')?.textContent).toBe("Personal");
});

it("renders only pinned matches in the switcher and keeps unavailable pins disabled", () => {
	pinSession("three");
	const defaults = SWITCHER_VIEW_OPTIONS;
	const options = { ...defaults, filters: { ...defaults.filters, environment: ["ssh"] as const } };
	const projected = projectHome(model, options, now);
	expect(projected.groups).toHaveLength(1);
	expect(projected.groups[0].key).toBe("Personal");
	expect(projected.groups[0].rows).toHaveLength(1);
	const panel = renderSessionSwitcher(projected.groups, options, "three", undefined, now, vi.fn());
	expect(panel.querySelector('[data-session-id="three"]')?.getAttribute("aria-current")).toBe("true");
	const row = model.hubs[0].sessions.find(session => session.session_id === "three")!;
	row.ready = false;
	row.lifecycle = "exited";
	const unavailable = switcher(options, "one");
	expect(unavailable.querySelector<HTMLButtonElement>('[data-session-id="three"]')?.disabled).toBe(true);
});

it("orders by observed activity and draws no Git marks", () => {
	const options: SpacesViewOptions = { ...SWITCHER_VIEW_OPTIONS, groupBy: "repository", orderBy: "updated" };
	expect(projectHome(model, options, now).groups[0].rows.map(view => view.row.sessionId)).toEqual(["two", "one"]);
	const panel = switcher(options);
	expect(titlesIn(panel)).toEqual(["two", "one"]);
	expect(panel.textContent).not.toMatch(/W51|↓6/);
});

it("draws the display it is given in the switcher without changing session targets", () => {
	const options: SpacesViewOptions = {
		...SWITCHER_VIEW_OPTIONS,
		groupBy: "repository",
		visibleFields: [],
		showSpaces: false,
	};
	const open = vi.fn();
	const groups = projectHome(model, options, now).groups;
	const panel = renderSessionSwitcher(groups, options, "one", undefined, now, open);
	expect(titlesIn(panel)).toEqual(["one", "two"]);
	expect(panel.querySelector(".session-row__meta")).toBeNull();
	const current = panel.querySelector<HTMLButtonElement>('[data-session-id="one"]')!;
	expect(current.disabled).toBe(true);
	expect(current.getAttribute("aria-current")).toBe("true");
	current.click();
	expect(open).not.toHaveBeenCalled();
	panel.querySelector<HTMLButtonElement>('[data-session-id="two"]')!.click();
	expect(open).toHaveBeenCalledExactlyOnceWith(groups[0].rows[1].row);

	const shown = { ...options, showSpaces: true };
	expect(
		[...renderSessionSwitcher(groups, shown, "one", undefined, now, open).querySelectorAll(".session-row__meta")].map(
			(node) => node.textContent,
		),
	).toEqual(["Work", "Personal"]);
});

it.each<{ groupBy: SpacesGrouping; expected: string[] }>([
	{ groupBy: "space", expected: [t("spaces.pane.environmentLocal")] },
	{ groupBy: "repository", expected: [t("spaces.pane.environmentLocal"), "Work"] },
	{ groupBy: "environment", expected: ["Work"] },
	{ groupBy: "location", expected: ["Work"] },
])(
	"omits $groupBy heading metadata in the switcher",
	({ groupBy, expected }) => {
		const options = {
			...SWITCHER_VIEW_OPTIONS,
			groupBy,
			visibleFields: ["environment", "machine"] as const,
		};
		const fields = [
			...switcher(options).querySelectorAll('[data-session-id="one"] .session-row__field'),
		].map((node) => node.textContent);
		expect(fields).toEqual(expected);
	},
);

it("shows a session's age only while it is not working, as the desktop row does", () => {
	const panel = switcher({ ...SWITCHER_VIEW_OPTIONS, groupBy: "repository" });
	// "one" is working: the mark in its lead says now, so no age beside it;
	// "two" is blocked, waiting: its age shows.
	expect(titlesIn(panel)).toEqual(["one", "two"]);
	expect(
		[...panel.querySelectorAll(".session-row")].map(
			(row) => row.querySelector(".session-row__updated") !== null,
		),
	).toEqual([false, true]);
});

it("heads a repository on several computers once, and its rows name their server", () => {
	const [one, two, three] = model.hubs[0].sessions;
	const server = {
		...three,
		presentation: { ...three.presentation, projectId: "p1", projectName: "Dure" },
	};
	model = { ...model, hubs: [{ ...model.hubs[0], sessions: [one, two, server] }] };
	const panel = switcher({
		...SWITCHER_VIEW_OPTIONS,
		groupBy: "repository",
		visibleFields: [],
		showSpaces: false,
	});
	expect([...panel.querySelectorAll(".tab")].map((node) => node.textContent)).toEqual(["Dure"]);
	expect(
		[...panel.querySelectorAll(".session-row")].map(
			(row) => row.querySelector(".session-row__meta")?.textContent,
		),
	).toEqual([undefined, undefined, t("agents.row.runsOn", { location: "remote" })]);
});

it("uses the hub presentation when the preferred attach route is direct SSH", () => {
	const original = model.hubs[0].sessions[2];
	model = {
		...model,
		census: [
			{
				serverId: "ssh",
				serverLabel: "Remote",
				reachable: true,
				session: { ...original, session_name: "slug" },
			},
		],
	};
	const groups = projectHome(
		model,
		{ ...SWITCHER_VIEW_OPTIONS, groupBy: "environment" },
		now,
	).groups;
	const row = groups.find((group) =>
		group.rows.some((value) => value.row.sessionId === "three"),
	)?.rows[0];
	expect(row?.row.source.kind).toBe("ssh");
	expect(row?.activityAt).toBe(now - 3600_000);
	expect(row?.detail).toBe("Detail three");
});

/** #2823: a row says which server it is on; the computer itself is none. */
it("names no server on a computer's own row that came by SSH, and keeps a server's name while its computer is away", () => {
	const hub = model.hubs[0];
	const [one, , three] = hub.sessions;
	const words = (overrides: Partial<CensusModel>) => {
		model = { ...fixture(), ...overrides };
		const panel = switcher({ ...SWITCHER_VIEW_OPTIONS, groupBy: "repository", visibleFields: [], showSpaces: false });
		return [...panel.querySelectorAll(".session-row")].map(
			(row) => row.querySelector(".session-row__meta")?.textContent,
		);
	};
	const here = { ...one, presentation: { ...one.presentation, hostLabel: "Local" } };
	const bySsh = { serverId: "ssh", serverLabel: "My Mac", reachable: true, session: here };
	expect(words({ hubs: [{ ...hub, sessions: [here] }], census: [bySsh] })).toEqual([undefined]);

	// A chat-owned agent's row is the computer's, wherever the agent runs.
	const chat = { ...three, session_id: "one", box_id: "this-laptop", box_label: "QA Mac", agent_chat: true };
	const named = [t("agents.row.runsOn", { location: "remote" })];
	expect(words({ hubs: [{ ...hub, sessions: [chat] }] })).toEqual(named);
	expect(words({ hubs: [{ ...hub, reachable: false, sessions: [chat] }] })).toEqual(named);
});

it("keeps only the Spaces with rows a filter leaves", () => {
	const defaults = SWITCHER_VIEW_OPTIONS;
	const groups = projectHome(model, { ...defaults, filters: { ...defaults.filters, status: ["blocked"] } }, now).groups;
	expect(groups.map((group) => group.key)).toEqual(["Personal"]);
	expect(groups[0].rows.map((view) => view.row.sessionId)).toEqual(["two"]);
});

it("sets a message in the UI font and a path in mono, as the computer says which it is", () => {
	const mono = (detailSource?: string) => {
		const hub = fixture().hubs[0];
		const [session] = hub.sessions;
		model = {
			...fixture(),
			hubs: [
				{
					...hub,
					sessions: [
						{
							...session,
							presentation: {
								...session.presentation,
								detail: "the detail",
								...(detailSource ? { detailSource } : {}),
							},
						},
					],
				},
			],
		} as typeof model;
		return [...switcher().querySelectorAll(".session-row__text")]
			.find((node) => node.textContent === "the detail")
			?.classList.contains("session-row__text--mono");
	};
	expect(mono("activity")).toBe(false);
	expect(mono("conversation")).toBe(false);
	expect(mono("location")).toBe(true);
	// A computer from before this says nothing of it.
	expect(mono()).toBe(true);
});

/** #3089: the Work list lists every row, whatever Space a computer's sidebar
 * seats it in; the Spaces home hid one it seated nowhere. */
it("keeps a row no Space seats when every row is asked for", () => {
	model = {
		...model,
		hubs: [{ ...model.hubs[0], sessions: [...model.hubs[0].sessions, session("four", now - 1_000, "claude")] }],
	};
	const seated = homeRows(model, now);
	expect(seated.rows.map((view) => view.row.sessionId)).not.toContain("four");
	expect(seated.hidden).toBe(1);
	const every = homeRows(model, now, true);
	expect(every.rows.map((view) => view.row.sessionId).sort()).toEqual(["four", "one", "three", "two"]);
	expect(every.hidden).toBe(0);
	// With no Space laid out, every row is listed either way.
	const unplaced = { ...model, layout: { placements: {}, desktop_order: [] } };
	expect(homeRows(unplaced, now).rows).toHaveLength(4);
	expect(homeRows(unplaced, now, true).rows).toHaveLength(4);
});
