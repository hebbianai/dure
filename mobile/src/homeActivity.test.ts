import { describe, expect, it } from "vitest";
import {
	renderHomeScreen,
	type CensusActions,
	type CensusModel,
} from "./censusView";
import type { HubProbeSession } from "./ipc";
import { t } from "./i18n";
import { projectHome } from "./homeProjection";
import { loadHomeViewOptions } from "./homeViewPreferences";
import { renderSessionSwitcher } from "./sessionSwitcher";

const actions: CensusActions = {
	open: () => {},
	selectDesktop: () => {},
	pair: () => {},
	settings: () => {},
	refresh: () => {},
	hold: () => {},
};
const session: HubProbeSession = {
	session_id: "working-pane",
	session_name: "Implement mobile Home",
	workspace_id: "qa",
	session_class: "standalone",
	lifecycle: "ready",
	provider_id: "codex",
	runner_principal: "qa",
	runner_instance: "i",
	channel_epoch: "e",
	host_instance_id: "h",
	terminal_epoch: "t",
	capabilities: [],
	ready: true,
	box_id: "this-laptop",
	box_label: "QA Mac",
};
function draw(
	displayState?: NonNullable<HubProbeSession["presentation"]>["displayState"],
	reachable = true,
	opening?: string,
	overrides: Partial<HubProbeSession> = {},
) {
	const model: CensusModel = {
		census: [],
		hubs: [
			{
				hubId: "qa",
				hubLabel: "QA Mac",
				reachable,
				sessions: [{ ...session, ...overrides, presentation: { displayState } }],
			},
		],
		layout: {
			desktop_order: ["Dure"],
			placements: {
				[session.session_id]: { desktop: "Dure", project: "Dure", order: 0 },
			},
		},
		failures: [],
		busy: false,
		emptyMessage: "",
		opening,
		// An ended row folds under Ended; these read its mark, so it is open.
		// The fold is named by its group: by Space here, the Space's name.
		viewOptions: { ...loadHomeViewOptions(), groupBy: "space" },
		foldsOpen: ["ended:Dure"],
	};
	return renderHomeScreen(model, actions).querySelector(".session-row__lead")!;
}

const badge = (lead: Element) =>
	lead.querySelector<HTMLElement>(".session-row__badge");
const rowOf = (lead: Element) => lead.closest(".session-row");
const meta = (lead: Element) => rowOf(lead)?.querySelector(".session-row__meta");

type DisplayState = NonNullable<HubProbeSession["presentation"]>["displayState"];

/** Agents of one computer, each by its id, reported state and session. */
type Agents = readonly (readonly [id: string, state: DisplayState, overrides?: Partial<HubProbeSession>])[];

function listing(agents: Agents, reachable = true): CensusModel {
	return {
		census: [],
		hubs: [
			{
				hubId: "qa",
				hubLabel: "QA Mac",
				reachable,
				sessions: agents.map(([id, displayState, overrides]) => ({
					...session,
					session_id: id,
					...overrides,
					presentation: { displayState },
				})),
			},
		],
		layout: {
			desktop_order: ["Dure"],
			placements: Object.fromEntries(
				agents.map(([id], order) => [id, { desktop: "Dure", project: "Dure", order }]),
			),
		},
		failures: [],
		busy: false,
		emptyMessage: "",
		foldsOpen: ["ended:Dure"],
	};
}

/** Home over agents of one computer. */
function home(agents: Agents, reachable = true): HTMLElement {
	return renderHomeScreen(listing(agents, reachable), actions);
}

const notices = (screen: HTMLElement) =>
	[...screen.querySelectorAll(".silent-computer")].map((notice) => notice.textContent);
const silentNotice = t("home.silentComputer", { computer: "QA Mac" });

describe("Home live activity", () => {
	it("shows work as the green breathing badge from catalog updates without an attach action", () => {
		expect(badge(draw("waiting"))).toBeNull();
		const working = draw("working");
		const mark = badge(working);
		expect(mark?.dataset.agentTone).toBe("live");
		expect(mark?.dataset.agentMotion).toBe("breathe");
		expect(mark?.getAttribute("aria-label")).toBe(t("common.working"));
		// The provider's mark keeps the slot; the state rides on its corner.
		expect(working.querySelector(".dure-loader")).toBeNull();
		expect(working.querySelector(".session-row__provider")).not.toBeNull();
		expect(badge(draw("waiting"))).toBeNull();
	});
	it.each([
		["input", "attention", "agents.status.awaitingInput"],
		["blocked", "attention", "agents.status.approvalRequired"],
		["error", "danger", "agents.status.error"],
		["connecting", "neutral", "common.connecting"],
		["exited", "neutral", "common.exited"],
	] as const)(
		"reads the desktop's %s state for the badge, not the lifecycle",
		(state, tone, label) => {
			const mark = badge(draw(state));
			expect(mark?.dataset.agentTone).toBe(tone);
			expect(mark?.dataset.agentMotion).not.toBe("breathe");
			expect(mark?.getAttribute("aria-label")).toBe(t(label));
		},
	);
	it("says Status unavailable on the row when the desktop reports that, naming it once", () => {
		const lead = draw("unknown");
		const mark = badge(lead);
		expect(mark?.dataset.agentTone).toBe("neutral");
		expect(mark?.getAttribute("aria-hidden")).toBe("true");
		expect(meta(lead)?.firstElementChild?.textContent).toBe(t("agents.status.unknown"));
	});
	it("rests a ready shell, which has no state to report", () => {
		const lead = draw(undefined, true, undefined, { provider_id: "local-shell" });
		expect(badge(lead)).toBeNull();
		expect(rowOf(lead)?.textContent).not.toContain(t("agents.status.unknown"));
	});
	it("says nothing more of a state its mark names by colour", () => {
		expect(rowOf(draw("working"))?.textContent).not.toContain(t("common.working"));
	});
	it("marks a session its computer lists as exited with the table's exited mark, whatever was said before", () => {
		const mark = badge(draw("working", true, undefined, { ready: false, lifecycle: "exited" }));
		expect(mark?.dataset.agentFill).toBe("hollow");
		expect(mark?.getAttribute("aria-label")).toBe(t("common.exited"));
	});
	it("shows a session that is not ready yet in its real state", () => {
		const starting = badge(draw(undefined, true, undefined, { ready: false, lifecycle: "starting" }));
		expect(starting?.getAttribute("aria-label")).toBe(t("common.connecting"));
		const reported = badge(draw("working", true, undefined, { ready: false, lifecycle: "restoring" }));
		expect(reported?.getAttribute("aria-label")).toBe(t("common.working"));
	});
	it("stops claiming cached work after the computer goes offline", () => {
		expect(badge(draw("working", false))).toBeNull();
	});
	it.each(["working", "waiting"] as const)(
		"preserves local opening feedback for a %s pane",
		(state) => {
			const lead = draw(state, true, session.session_id);
			expect(lead.querySelectorAll(".dure-loader")).toHaveLength(1);
			// The loader is the slot's one motion while it answers the tap.
			expect(badge(lead)).toBeNull();
			expect(
				lead.querySelector(".dure-loader")?.getAttribute("aria-label"),
			).toBe(t("연결 중…"));
		},
	);
});

describe("A computer that sends no agent's state (#1750)", () => {
	it("is said once above its agents, which keep only the grey mark", () => {
		const screen = home([["one", undefined], ["two", undefined]]);
		expect(notices(screen)).toEqual([silentNotice]);
		const leads = [...screen.querySelectorAll(".session-row__lead")];
		expect(leads).toHaveLength(2);
		for (const lead of leads) {
			const mark = badge(lead);
			expect(mark?.dataset.agentTone).toBe("neutral");
			expect(mark?.getAttribute("aria-label")).toBe(t("agents.status.unknown"));
			expect(rowOf(lead)?.textContent).not.toContain(t("agents.status.unknown"));
		}
	});
	it("is not said for one agent without a state among agents with one: that row says it", () => {
		const screen = home([["one", "working"], ["two", undefined]]);
		expect(notices(screen)).toEqual([]);
		const lone = screen.querySelector('[data-session-id="two"]')!;
		expect(lone.querySelector(".session-row__meta")?.firstElementChild?.textContent).toBe(
			t("agents.status.unknown"),
		);
		expect(badge(lone)?.getAttribute("aria-hidden")).toBe("true");
	});
	it("is not said while the computer does not answer: its rows are out of reach", () => {
		const screen = home([["one", undefined]], false);
		expect(notices(screen)).toEqual([]);
		const lead = screen.querySelector(".session-row__lead")!;
		expect(badge(lead)).toBeNull();
		expect(rowOf(lead)?.textContent).not.toContain(t("agents.status.unknown"));
	});
	it("is not said of an SSH server, whose sessions never carry a state", () => {
		const { box_id: _box, box_label: _label, ...remote } = session;
		const screen = renderHomeScreen(
			{
				census: [{ serverId: "srv-1", serverLabel: "Gate1", reachable: true, session: remote }],
				hubs: [],
				layout: {
					desktop_order: ["Dure"],
					placements: { [session.session_id]: { desktop: "Dure", project: "Dure", order: 0 } },
				},
				failures: [],
				busy: false,
				emptyMessage: "",
			},
			actions,
		);
		expect(screen.querySelectorAll(".session-row")).toHaveLength(1);
		expect(notices(screen)).toEqual([]);
		expect(screen.textContent).not.toContain(t("agents.status.unknown"));
	});
	it("is said beside an ended agent, which says nothing of what the computer sends", () => {
		const screen = home([
			["one", undefined],
			["two", undefined],
			["gone", undefined, { ready: false, lifecycle: "exited" }],
		]);
		expect(notices(screen)).toEqual([silentNotice]);
		expect(screen.textContent).not.toContain(t("agents.status.unknown"));
	});
	it("covers a session the computer's hub lists that opens by SSH", () => {
		const model = listing([["one", undefined], ["two", undefined]]);
		const { box_id: _box, box_label: _label, ...remote } = { ...session, session_id: "two" };
		const screen = renderHomeScreen(
			{ ...model, census: [{ serverId: "srv-1", serverLabel: "Gate1", reachable: true, session: remote }] },
			actions,
		);
		expect(notices(screen)).toEqual([silentNotice]);
		const bySsh = screen.querySelector('[data-session-id="two"]')!;
		expect(badge(bySsh)?.getAttribute("aria-label")).toBe(t("agents.status.unknown"));
	});
	it("is said above the same rows in the session switcher", () => {
		const projected = projectHome(listing([["one", undefined], ["two", undefined]]), loadHomeViewOptions(), Date.now());
		const panel = renderSessionSwitcher(projected.groups, loadHomeViewOptions(), "one", undefined, Date.now(), () => {});
		const list = panel.querySelector(".session-switcher__list")!;
		expect(list.firstElementChild?.matches("li.silent-computer")).toBe(true);
		expect(notices(panel)).toEqual([silentNotice]);
	});
});
