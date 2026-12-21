import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
	renderHomeScreen,
	type CensusModel,
	type CensusActions,
} from "./censusView";
import {
	loadHomeViewOptions,
	saveHomeViewOptions,
} from "./homeViewPreferences";
import { t } from "./i18n";
import type { HubProbeSession } from "./ipc";
import { projectHome } from "./homeProjection";
import type { SpacesGrouping } from "@/lib/spaces/spacesViewOptions";
import { renderSessionSwitcher } from "./sessionSwitcher";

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
let actions: CensusActions;
function draw() {
	document.body.replaceChildren(renderHomeScreen(model, actions));
}
/**
 * An item inside one axis's card — the same label can sit in two axes. The
 * card opens from its row when it is not already the open one.
 */
function clickIn(facet: string, label: string) {
	if (!document.querySelector(`.home-menu__card[data-facet="${facet}"]`)) {
		const row = document.querySelector<HTMLButtonElement>(`[data-row="${facet}"]`);
		if (!row) throw new Error(`Missing row ${facet}`);
		row.click();
	}
	const button = [
		...document.querySelectorAll<HTMLButtonElement>(
			`.home-menu__card[data-facet="${facet}"] button`,
		),
	].find((node) => node.textContent === label);
	if (!button) throw new Error(`Missing ${label} in ${facet}`);
	button.click();
}

function click(label: string) {
	const button = [
		...document.querySelectorAll<HTMLButtonElement>("button"),
	].find(
		(node) =>
			node.textContent === label || node.getAttribute("aria-label") === label,
	);
	expect(button, label).toBeDefined();
	button?.click();
}
function titles() {
	return [...document.querySelectorAll(".session-row__title")].map(
		(node) => node.textContent,
	);
}

/** The person chose to see home by Space: the desktop's Spaces as tabs. */
function bySpace() {
	saveHomeViewOptions({ ...loadHomeViewOptions(), groupBy: "space" });
}

function pinSession(id: string, pinned = true) {
	const row = model.hubs[0].sessions.find(session => session.session_id === id)!;
	row.presentation = { ...row.presentation, pinned };
}

it("keeps desktop-pinned panes first only inside their selected Space", () => {
	bySpace();
	pinSession("three");
	draw();
	expect(titles()).toEqual(["one"]);
	expect(document.querySelector(".list__heading")).toBeNull();
	click("Personal");
	expect(titles()).toEqual(["three", "two"]);
	expect(document.querySelector(".list__heading")?.textContent).toContain(t("spaces.pane.pinned"));
	expect(document.querySelector(".session-row__meta")?.textContent).not.toContain("Personal");
	click("Work");
	expect(titles()).toEqual(["one"]);
	click("Personal");
	pinSession("three", false);
	draw();
	expect(titles()).toEqual(["two", "three"]);
	expect(document.querySelector(".list__heading")).toBeNull();
});

it.each<SpacesGrouping>([
	"space", "repository", "environment", "location", "updated", "status",
])("keeps pins first within the selected %s group in Home and the switcher", (groupBy) => {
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
	const options = { ...loadHomeViewOptions(), groupBy };
	const groups = projectHome(model, options, now).groups;
	const selected = groups.find(group => group.rows.some(view => view.row.sessionId === "one"))!;
	expect(selected.rows.map(view => view.row.sessionId)).toEqual(["two", "one"]);
	model = { ...model, desktop: selected.key, viewOptions: options };
	draw();
	const switcher = renderSessionSwitcher(groups, options, "one", undefined, now, noop);
	for (const container of [document, switcher]) {
		expect([...container.querySelectorAll(".session-row__title")].map(row => row.textContent))
			.toEqual(["two", "one"]);
		expect(container.querySelector(".list__heading")?.textContent).toContain(t("spaces.pane.pinned"));
	}
	pinSession("two", false);
	draw();
	expect(titles()).toEqual(["one", "two"]);
	expect(document.querySelector(".list__heading")).toBeNull();
});

it("applies filters before showing pins and preserves ordering within the pinned band", () => {
	bySpace();
	pinSession("one");
	pinSession("three");
	model = {
		...model,
		desktop: "Personal",
		layout: {
			...model.layout,
			placements: { ...model.layout.placements, one: { ...model.layout.placements.one, desktop: "Personal" } },
		},
		viewOptions: { ...loadHomeViewOptions(), orderBy: "updated" },
	};
	draw();
	expect(titles()).toEqual(["one", "three", "two"]);
	expect(projectHome(model, model.viewOptions!, now).groups.find(group => group.key === "Personal")?.rows.map(view => view.row.sessionId)).toEqual(["one", "three", "two"]);
	expect(document.querySelector(".home__empty")).toBeNull();
	model = { ...model, viewOptions: {
		...model.viewOptions!, filters: { ...model.viewOptions!.filters, source: ["provider:codex"] },
	} };
	draw();
	expect(titles()).toEqual(["three", "two"]);
});

it("keeps switcher pins inside their Space and opens their original target", () => {
	bySpace();
	pinSession("three");
	const options = loadHomeViewOptions();
	const open = vi.fn();
	const switcher = renderSessionSwitcher(projectHome(model, options, now).groups, options, "one", undefined, now, open);
	expect([...switcher.querySelectorAll(".session-row__title")].map(row => row.textContent)).toEqual(["one"]);
	switcher.querySelector<HTMLButtonElement>('[data-group="Personal"]')!.click();
	expect([...switcher.querySelectorAll(".session-row__title")].map(row => row.textContent)).toEqual(["three", "two"]);
	switcher.querySelector<HTMLButtonElement>('[data-session-id="three"]')!.click();
	expect(open).toHaveBeenCalledWith(expect.objectContaining({ sessionId: "three" }));
	switcher.querySelector<HTMLButtonElement>('[data-group="Work"]')!.click();
	expect([...switcher.querySelectorAll(".session-row__title")].map(row => row.textContent)).toEqual(["one"]);
	const currentPinned = renderSessionSwitcher(projectHome(model, options, now).groups, options, "three", undefined, now, open);
	expect(currentPinned.querySelector('[role="tab"][aria-selected="true"]')?.textContent).toBe("Personal");
});

it("renders only pinned matches in the switcher and keeps unavailable pins disabled", () => {
	bySpace();
	pinSession("three");
	const defaults = loadHomeViewOptions();
	const options = { ...defaults, filters: { ...defaults.filters, environment: ["ssh"] as const } };
	const projected = projectHome(model, options, now);
	expect(projected.groups).toHaveLength(1);
	expect(projected.groups[0].key).toBe("Personal");
	expect(projected.groups[0].rows).toHaveLength(1);
	const switcher = renderSessionSwitcher(projected.groups, options, "three", undefined, now, vi.fn());
	expect(switcher.querySelector('[data-session-id="three"]')?.getAttribute("aria-current")).toBe("true");
	const row = model.hubs[0].sessions.find(session => session.session_id === "three")!;
	row.ready = false;
	row.lifecycle = "exited";
	model = { ...model, desktop: "Personal" };
	draw();
	expect(document.querySelector<HTMLButtonElement>('[data-session-id="three"]')?.disabled).toBe(true);
});
beforeEach(() => {
	localStorage.clear();
	vi.useFakeTimers();
	vi.setSystemTime(now);
	model = fixture();
	actions = {
		open: noop,
		pair: noop,
		settings: noop,
		refresh: noop,
		hold: noop,
		selectDesktop: (desktop) => {
			model = { ...model, desktop };
			draw();
		},
		viewMenu: (viewMenu) => {
			model = { ...model, viewMenu };
			draw();
		},
		changeView: (viewOptions) => {
			saveHomeViewOptions(viewOptions);
			model = {
				...model,
				viewOptions,
				desktop:
					model.viewOptions?.groupBy === viewOptions.groupBy
						? model.desktop
						: undefined,
			};
			draw();
		},
	};
});
afterEach(() => {
	vi.useRealTimers();
	localStorage.clear();
	document.body.replaceChildren();
});

it("opens by project and changes the chip axis through the menu, persisting the choice", () => {
	const tabs = () => [...document.querySelectorAll(".tab")].map((node) => node.textContent);
	draw();
	// Nothing chosen yet: one tab for each project, as the desktop's Work list groups.
	expect(tabs()).toEqual(["Dure", "Other"]);
	expect(titles()).toEqual(["one", "two"]);
	click("Other");
	expect(titles()).toEqual(["three"]);
	click(t("spaces.pane.viewOptions"));
	clickIn("grouping", t("common.space"));
	expect(loadHomeViewOptions().groupBy).toBe("space");
	// The sheet has no close button: the scrim dismisses it, as it does 추가.
	document.querySelector<HTMLElement>(".home-menu")?.click();
	expect(tabs()).toEqual(["Work", "Personal"]);
	expect(titles()).toEqual(["one"]);
	// The choice stands over the default from then on.
	model = { ...fixture(), viewOptions: loadHomeViewOptions() };
	draw();
	expect(tabs()).toEqual(["Work", "Personal"]);
	expect(titles()).toEqual(["one"]);
});

it("orders by observed activity, draws no Git marks, and lets Show hide branch, details and age", () => {
	model = {
		...model,
		viewOptions: {
			...loadHomeViewOptions(),
			groupBy: "repository",
			orderBy: "updated",
		},
	};
	draw();
	expect(titles()).toEqual(["two", "one"]);
	expect(document.body.textContent).not.toMatch(/W51|↓6/);
	click(t("spaces.pane.viewOptions"));
	for (const key of ["branch", "details", "updated"])
		clickIn("show", t(`spaces.pane.${key}`));
	expect(document.querySelector(".session-row__stats")).toBeNull();
	expect(document.querySelector(".session-row__meta")?.textContent).toBe(
		"Personal",
	);
	clickIn("show", t("common.space"));
	expect(document.querySelector(".session-row__meta")).toBeNull();
});

it("persists Space display across Home and the switcher without changing session targets", () => {
	model = {
		...model,
		viewOptions: {
			...loadHomeViewOptions(),
			groupBy: "repository",
			visibleFields: [],
		},
	};
	draw();
	expect(titles()).toEqual(["one", "two"]);
	expect(
		[...document.querySelectorAll(".session-row__meta")].map(
			(node) => node.textContent,
		),
	).toEqual(["Work", "Personal"]);
	click(t("spaces.pane.viewOptions"));
	clickIn("show", t("common.space"));
	expect(loadHomeViewOptions().showSpaces).toBe(false);
	model = { ...fixture(), viewOptions: loadHomeViewOptions() };
	draw();
	expect(titles()).toEqual(["one", "two"]);
	expect(document.querySelector(".session-row__meta")).toBeNull();

	const options = loadHomeViewOptions();
	const open = vi.fn();
	const groups = projectHome(model, options, now).groups;
	const switcher = renderSessionSwitcher(
		groups,
		options,
		"one",
		undefined,
		now,
		open,
	);
	expect(switcher.querySelector(".session-row__meta")).toBeNull();
	const current = switcher.querySelector<HTMLButtonElement>(
		'[data-session-id="one"]',
	)!;
	expect(current.disabled).toBe(true);
	expect(current.getAttribute("aria-current")).toBe("true");
	current.click();
	expect(open).not.toHaveBeenCalled();
	switcher.querySelector<HTMLButtonElement>('[data-session-id="two"]')!.click();
	expect(open).toHaveBeenCalledExactlyOnceWith(groups[0].rows[1].row);

	click(t("spaces.pane.viewOptions"));
	clickIn("show", t("common.space"));
	const restored = loadHomeViewOptions();
	expect(restored.showSpaces).toBe(true);
	expect(restored.visibleFields).toEqual([]);
	expect(document.querySelector(".session-row__meta")?.textContent).toBe(
		"Work",
	);
	expect(
		renderSessionSwitcher(
			groups,
			restored,
			"one",
			undefined,
			now,
			open,
		).querySelector(".session-row__meta")?.textContent,
	).toBe("Work");
});

it.each<{ groupBy: SpacesGrouping; expected: string[] }>([
	{ groupBy: "space", expected: [t("spaces.pane.environmentLocal")] },
	{ groupBy: "repository", expected: [t("spaces.pane.environmentLocal"), "Work"] },
	{ groupBy: "environment", expected: ["Work"] },
	{ groupBy: "location", expected: ["Work"] },
])(
	"omits $groupBy heading metadata in both Home and the switcher",
	({ groupBy, expected }) => {
		const options = {
			...loadHomeViewOptions(),
			groupBy,
			visibleFields: ["environment", "machine"] as const,
		};
		model = { ...model, viewOptions: options };
		draw();
		const switcher = renderSessionSwitcher(
			projectHome(model, options, now).groups,
			options,
			"one",
			undefined,
			now,
			noop,
		);
		for (const container of [document, switcher]) {
			const fields = [
				...container.querySelectorAll(
					'[data-session-id="one"] .session-row__field',
				),
			].map((node) => node.textContent);
			expect(fields).toEqual(expected);
		}
	},
);

it("keeps a suppressed Show preference when changing grouping and reloading", () => {
	model = {
		...model,
		viewOptions: {
			...loadHomeViewOptions(),
			groupBy: "repository",
			visibleFields: ["environment"],
		},
	};
	draw();
	click(t("spaces.pane.viewOptions"));
	clickIn("grouping", t("spaces.pane.environment"));
	expect(
		[...document.querySelectorAll('[data-facet="show"] [role="menuitemcheckbox"]')].some(
			(node) => node.textContent === t("spaces.pane.environment"),
		),
	).toBe(false);
	expect(loadHomeViewOptions().visibleFields).toEqual(["environment"]);
	clickIn("grouping", t("spaces.pane.groupByRepository"));
	model = {
		...fixture(),
		viewOptions: loadHomeViewOptions(),
		viewMenu: "show",
	};
	draw();
	const environment = [
		...document.querySelectorAll('[data-facet="show"] [role="menuitemcheckbox"]'),
	].find((node) => node.textContent === t("spaces.pane.environment"));
	expect(environment?.getAttribute("aria-checked")).toBe("true");
	expect(document.querySelector(".session-row__meta")?.textContent).toContain(
		t("spaces.pane.environmentLocal"),
	);
});

it("shows a session's age only while it is not working, as the desktop row does", () => {
	bySpace();
	draw();
	// "one" is working: the loader in its lead says now, so no age beside it.
	expect(titles()).toEqual(["one"]);
	expect(document.querySelector(".session-row__updated")).toBeNull();
	click(t("spaces.pane.viewOptions"));
	clickIn("grouping", t("spaces.pane.groupByRepository"));
	document.querySelector<HTMLElement>(".home-menu")?.click();
	// "two" is blocked, waiting: its age shows; "one" still has none.
	expect(titles()).toEqual(["one", "two"]);
	const ages = [...document.querySelectorAll(".session-row")].map(
		(row) => row.querySelector(".session-row__updated") !== null,
	);
	expect(ages).toEqual([false, true]);
});

it("combines filters and resets a no-match view", () => {
	model = {
		...model,
		viewOptions: { ...loadHomeViewOptions(), groupBy: "repository" },
	};
	draw();
	click(t("spaces.pane.viewOptions"));
	clickIn("status", t("agents.status.approvalRequired"));
	expect(titles()).toEqual(["two"]);
	clickIn("source", "claude");
	expect(titles()).toEqual([]);
	expect(document.querySelector(".home__empty")?.textContent).toContain(
		t("home.filtered"),
	);
	click(t("spaces.pane.resetFilters"));
	expect(titles()).toEqual(["one", "two"]);
});

/** #2823: what a filter names can go, as a server's copy does once its
 * repository has one heading. */
it("leads out of filters that hide every session, from the empty home itself", () => {
	const viewOptions = loadHomeViewOptions();
	model = {
		...model,
		viewOptions: {
			...viewOptions,
			groupBy: "repository",
			filters: { ...viewOptions.filters, repository: ["project:gone"] },
		},
	};
	draw();
	expect(titles()).toEqual([]);
	const empty = document.querySelector(".home__empty");
	expect(empty?.textContent).toContain(t("home.filtered"));
	empty?.querySelector("button")?.click();
	expect(titles()).toEqual(["one", "two"]);
	expect(loadHomeViewOptions().filters.repository).toEqual([]);
});

it("heads a repository on several computers once, and its rows name their server", () => {
	const [one, two, three] = model.hubs[0].sessions;
	const server = {
		...three,
		presentation: { ...three.presentation, projectId: "p1", projectName: "Dure" },
	};
	model = {
		...model,
		hubs: [{ ...model.hubs[0], sessions: [one, two, server] }],
		viewOptions: {
			...loadHomeViewOptions(),
			groupBy: "repository",
			visibleFields: [],
			showSpaces: false,
		},
	};
	draw();
	expect(
		[...document.querySelectorAll(".tab")].map((node) => node.textContent),
	).toEqual(["Dure"]);
	expect(
		[...document.querySelectorAll(".session-row")].map(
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
		{ ...loadHomeViewOptions(), groupBy: "environment" },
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
		model = {
			...fixture(),
			...overrides,
			viewOptions: { ...loadHomeViewOptions(), visibleFields: [], showSpaces: false },
		};
		draw();
		return [...document.querySelectorAll(".session-row")].map(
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

it("selects a remaining Space when filters remove the current group's rows", () => {
	bySpace();
	draw();
	click(t("spaces.pane.viewOptions"));
	clickIn("status", t("agents.status.approvalRequired"));
	expect(
		[...document.querySelectorAll(".tab")].map((node) => node.textContent),
	).toEqual(["Personal"]);
	expect(titles()).toEqual(["two"]);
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
		draw();
		return [...document.querySelectorAll(".session-row__text")]
			.find((node) => node.textContent === "the detail")
			?.classList.contains("session-row__text--mono");
	};
	expect(mono("activity")).toBe(false);
	expect(mono("conversation")).toBe(false);
	expect(mono("location")).toBe(true);
	// A computer from before this says nothing of it.
	expect(mono()).toBe(true);
});
