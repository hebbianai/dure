import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { homeDir, readFile } from "@/lib/ipc";
import { qaLog } from "@/lib/qa/qaLog";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { mountedDockviewEntries } from "@/lib/workspace/dock/dockRegistry";
import { durableAppStorage, useStore } from "@/store";
import { check, dismissNotices, waitFor } from "./probeSteps";

/** Inside the real App in WKWebView: the client seeds hundreds of agents
 * with `dure run` (scripts/qa/heavy-agent-seed-smoke.sh). The probe turns
 * off notifications and the Dock badge and dismisses the getting-started
 * guide, as a person who knows Dure has. Once the client says the seed is
 * in, it waits for the app to list every seeded agent in the state its role
 * ends in, reports what the Work and Spaces views draw, brings the first
 * seeded Space and the view the idle windows measure to the front and
 * stops, so nothing of the probe runs while the client measures. */

/** SEED_STARTED_FILE in scripts/qa/lib/heavy-agent-seed-plan.mjs. */
const STARTED_FILE = "heavy-agent-seed-started.json";
type Role = "working" | "waiting" | "stopped";
/** The display state each seeded role ends in (ROLE_DISPLAY_STATE there). */
const SETTLED_STATE: Record<Role, string> = {
	working: "working",
	waiting: "waiting",
	stopped: "exited",
};

interface Started {
	readonly idleView: "spaces" | "work";
	readonly activeSpaceId: string;
	readonly spaces: readonly { key: string; spaceId: string }[];
	readonly agents: readonly { agentId: string; role: Role }[];
}

/** What the last settle saw, for the failure report. */
let lastFacts: unknown;

async function startedSeed(home: string): Promise<Started> {
	for (;;) {
		try {
			// The client renames the whole file into place.
			return JSON.parse((await readFile(`${home}/${STARTED_FILE}`)).content);
		} catch {
			dismissNotices();
			// Seeding takes minutes; one look a second is plenty.
			await new Promise((done) => setTimeout(done, 1_000));
		}
	}
}

/** How many seeded agents of each role the app holds in each display
 * state, and how many panes each seeded Space holds. */
function storeFacts(started: Started) {
	const state = useStore.getState();
	const listed = new Set(state.agents.map((agent) => agent.id));
	const display = useAgentAttention.getState().displayStates;
	const roles: Record<Role, Record<string, number>> = {
		working: {},
		waiting: {},
		stopped: {},
	};
	for (const { agentId, role } of started.agents) {
		const shown = listed.has(agentId)
			? (display[agentId] ?? "unresolved")
			: "unlisted";
		roles[role][shown] = (roles[role][shown] ?? 0) + 1;
	}
	const mounted = new Map(mountedDockviewEntries());
	const spaces: Record<string, number> = {};
	const mountedSpaces: Record<string, number> = {};
	for (const { key, spaceId } of started.spaces) {
		const layout = state.layouts[spaceId] as
			| { panels?: Record<string, unknown> }
			| undefined;
		spaces[key] = Object.keys(layout?.panels ?? {}).length;
		const api = mounted.get(spaceId);
		if (api) mountedSpaces[key] = api.panels.length;
	}
	return {
		listed: started.agents.filter(({ agentId }) => listed.has(agentId)).length,
		agentsInApp: state.agents.length,
		spacesInApp: state.spaces.length,
		roles,
		spaces,
		mountedSpaces,
	};
}

function settled(started: Started, facts: ReturnType<typeof storeFacts>) {
	if (facts.listed !== started.agents.length) return false;
	return (Object.keys(SETTLED_STATE) as Role[]).every((role) => {
		const want = started.agents.filter((agent) => agent.role === role).length;
		return (facts.roles[role][SETTLED_STATE[role]] ?? 0) === want;
	});
}

/** The status marks and rows the window draws now, and how many of them
 * are on screen. */
function drawnFacts() {
	const onScreen = (element: Element) => {
		const box = element.getBoundingClientRect();
		return (
			box.width > 0 &&
			box.height > 0 &&
			box.bottom > 0 &&
			box.right > 0 &&
			box.top < innerHeight &&
			box.left < innerWidth
		);
	};
	const marks = [
		...document.querySelectorAll<HTMLElement>(".agent-status-dot"),
	];
	const breathing = marks.filter(
		(mark) => mark.dataset.agentMotion === "breathe",
	);
	return {
		marks: marks.length,
		marksOnScreen: marks.filter(onScreen).length,
		breathing: breathing.length,
		breathingOnScreen: breathing.filter(onScreen).length,
		workRows: document.querySelectorAll(
			'[data-slot="work-list"] [data-agent-row-key]',
		).length,
		spacesRows: document.querySelectorAll("[data-space-key]").length,
		elements: document.getElementsByTagName("*").length,
	};
}

/** A view's drawing once its marks and rows hold still for a second, or as
 * it stands after half a minute. Working terminals keep redrawing, so the
 * element count is reported but never waited on. */
async function viewFacts(view: "spaces" | "work") {
	useWindowSidebarStore.getState().setTab(view);
	const deadline = performance.now() + 30_000;
	let previous = "";
	let steady = 0;
	let facts = drawnFacts();
	while (steady < 10 && performance.now() < deadline) {
		await new Promise((done) => setTimeout(done, 100));
		dismissNotices();
		facts = drawnFacts();
		const { elements: _redrawn, ...counted } = facts;
		const now = JSON.stringify(counted);
		steady = now === previous ? steady + 1 : 0;
		previous = now;
	}
	return { ...facts, steady: steady >= 10 };
}

async function run(report: (phase: string, facts?: object) => void) {
	const home = await homeDir();
	check(
		home.includes("/dure-heavy-agent-seed.") && home.endsWith("/home"),
		"Heavy agent seed QA escaped its disposable HOME",
	);
	await waitFor(
		"The store did not hydrate",
		() => useStore.persist.hasHydrated(),
		120_000,
	);
	// Hundreds of seeded agents end their turns and exit: none of that is
	// the person's, so no desktop notification or Dock badge leaves the app.
	useStore.setState((state) => ({
		notifyPrefs: { ...state.notifyPrefs, enabled: false, appIconBadge: false },
	}));
	useStore.getState().setUiPrefs({ onboardingDismissed: true });
	await durableAppStorage.flush();
	useWindowSidebarStore.setState({ open: true });
	// A cold dev server reloads the page while it optimizes dependencies; the
	// client waits until the same page load keeps reporting ready.
	report("ready", { load: crypto.randomUUID() });

	const started = await startedSeed(home);
	useStore.getState().setActiveSpace(started.activeSpaceId, "reveal");
	const deadline = performance.now() + 600_000;
	let facts = storeFacts(started);
	while (!settled(started, facts) && performance.now() < deadline) {
		lastFacts = facts;
		dismissNotices();
		await new Promise((done) => setTimeout(done, 1_000));
		facts = storeFacts(started);
	}
	const views = {
		work: await viewFacts("work"),
		spaces: await viewFacts("spaces"),
	};
	// Revealing a Space brings the Spaces deck forward, so the view the idle
	// windows measure is chosen after it.
	useStore.getState().setActiveSpace(started.activeSpaceId, "reveal");
	useWindowSidebarStore.getState().setTab(started.idleView);
	await new Promise((done) => setTimeout(done, 1_000));
	report("counted", {
		settled: settled(started, facts),
		observed: facts,
		views,
		idleView: started.idleView,
		measuredView: useWindowSidebarStore.getState().tab,
		activeSpaceId: useStore.getState().activeSpaceId,
		page: {
			visibility: document.visibilityState,
			focused: document.hasFocus(),
			width: innerWidth,
			height: innerHeight,
		},
	});
}

export async function runHeavyAgentSeedProbe() {
	const proof = new URLSearchParams(location.search).get("qaHeavyAgentSeed");
	if (!import.meta.env.DEV || !proof) return;
	const report = (phase: string, facts: object = {}) =>
		qaLog(`heavy-agent-seed-${phase}`, { proof, ...facts });
	try {
		report("started");
		await run(report);
	} catch (error) {
		report("failed", {
			error: error instanceof Error ? error.message : String(error),
			lastFacts,
		});
	}
}
