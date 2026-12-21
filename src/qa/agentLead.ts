import { managedBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { agentRelationsOfState } from "@/lib/agents/relations/agentRelationFacts";
import { subscribeHmuxControlPlaneCensus } from "@/lib/hmux/identity/hmuxControlPlaneCensusFeed";
import { t } from "@/lib/i18n";
import { type HmuxControlPlaneCensus, homeDir, readFile } from "@/lib/ipc";
import { readAgentManagerLinks } from "@/lib/ipc/dureAgentManager";
import { DURABLE_STORE_REHYDRATED_EVENT } from "@/lib/persistence/durableStoreRehydration";
import { openWorkColumnsForQa } from "@/lib/qa/openWorkColumnsForQa";
import { qaLog } from "@/lib/qa/qaLog";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { workListLevel } from "@/lib/work/workListFocus";
import { WORK_VIEW_DEFAULT } from "@/lib/work/workViewState";
import { useWorkViewStore } from "@/lib/work/workViewStore";
import {
	getDockview,
	mountedDockviewEntries,
} from "@/lib/workspace/dock/dockRegistry";
import { DURABLE_APP_STORE_NAME, durableAppStorage, useStore } from "@/store";
import type { Agent } from "@/types";

/** Inside the real App in WKWebView (#1054): the client starts a lead Agent
 * on a recorded conversation and rehosts it once through the backend. It then
 * starts workers whose Runs record one of the lead's Sessions as their
 * parent, and rehosts the lead twice more. The workers must stay under the
 * lead throughout.
 * The probe then drops the workers' Run parents from the Agent list, and the
 * sync must record the parents it holds again. It then saves the list without
 * them, the way Agents presented before the client kept parents never had
 * one, and reloads the window. The new app session's sync must bring them
 * back under the lead from the backend's Run registry; at `stage=before`
 * nothing does, and they stay at the top level. Captures show the Work view
 * in both themes. */

const THEMES = ["light", "dark"] as const;
/** Rehosts after the workers started: their parent Session is replaced
 * twice. */
const LATER_REHOSTS = [2, 3] as const;

function check(condition: unknown, message: string): asserts condition {
	if (!condition) throw new Error(message);
}

async function waitFor(
	message: string,
	ready: () => boolean,
	timeoutMs = 60_000,
) {
	const deadline = performance.now() + timeoutMs;
	while (!ready()) {
		check(performance.now() < deadline, message);
		await new Promise((done) => setTimeout(done, 100));
	}
}

/** What the last settle saw, for the failure report. */
let lastFacts: unknown;

/** A condition that keeps holding: a durable rehydration or a late effect
 * can still undo what the probe just set. */
async function settle(
	message: string,
	ready: () => boolean,
	timeoutMs = 120_000,
	holdMs = 800,
) {
	const deadline = performance.now() + timeoutMs;
	let since: number | undefined;
	for (;;) {
		const now = performance.now();
		check(now < deadline, message);
		dismissNotices();
		if (!ready()) since = undefined;
		else if (since === undefined) since = now;
		else if (now - since >= holdMs) return;
		await new Promise((done) => setTimeout(done, 50));
	}
}

/** A fresh home raises a first-run notice and the getting-started guide,
 * which would cover the captures. */
function dismissNotices() {
	for (const button of document.querySelectorAll<HTMLButtonElement>(
		`section > div > button[aria-label="${t("common.close")}"]`,
	)) {
		button.click();
	}
	for (const [, api] of mountedDockviewEntries()) {
		for (const panel of api.panels) {
			if (panel.api.component === "onboarding") panel.api.close();
		}
	}
}

async function readText(path: string): Promise<string | undefined> {
	try {
		return (await readFile(path)).content;
	} catch {
		return undefined;
	}
}

async function waitForFile(path: string, message: string, timeoutMs = 600_000) {
	const deadline = performance.now() + timeoutMs;
	for (;;) {
		const text = await readText(path);
		if (text !== undefined) return text;
		check(performance.now() < deadline, message);
		dismissNotices();
		await new Promise((done) => setTimeout(done, 200));
	}
}

/** The latest Hmux census this window saw, and the runtime warnings it
 * logged, for a failure report. */
let latestCensus: HmuxControlPlaneCensus | undefined;
const runtimeWarnings: string[] = [];

function watchRuntime() {
	subscribeHmuxControlPlaneCensus((census) => {
		latestCensus = census;
	});
	const warn = console.warn.bind(console);
	console.warn = (...args: unknown[]) => {
		runtimeWarnings.push(
			args
				.map((value) =>
					value instanceof Error ? value.message : String(value),
				)
				.join(" ")
				.slice(0, 600),
		);
		if (runtimeWarnings.length > 12) runtimeWarnings.shift();
		warn(...args);
	};
	traceRunParents();
}

/** Each change of an Agent's Run parent in this window, with the code that
 * wrote it, and each durable rehydration, since the probe started: shows
 * whether the sync recorded a parent and what replaced it. */
const runParentTrace: object[] = [];
/** The Agents with a Run parent when the store finished hydrating: what the
 * saved Agent list held. */
let hydratedWithParent: string[] | undefined;

/** The writer of a store update: the frames above the store's own. */
function writerFrames(): string[] {
	return (new Error().stack ?? "")
		.split("\n")
		.slice(2)
		.map((frame) =>
			frame.replace(/https?:\/\/[^/]+\//, "").replace(/\?[^:]*/, ""),
		)
		.filter((frame) => frame && !frame.includes("node_modules"))
		.slice(0, 8);
}

function traceRunParents() {
	const started = performance.now();
	const at = () => Math.round(performance.now() - started);
	const push = (entry: object) => {
		runParentTrace.push({ at: at(), ...entry });
		if (runParentTrace.length > 60) runParentTrace.shift();
	};
	const parents = (agents: readonly Agent[]) =>
		new Map(agents.map((agent) => [agent.id, agent.runParent]));
	const withParent = (agents: readonly Agent[]) =>
		agents.filter((agent) => agent.runParent).map((agent) => agent.id);
	let previous = parents(useStore.getState().agents);
	const hydrated = () => {
		hydratedWithParent ??= withParent(useStore.getState().agents);
	};
	if (useStore.persist.hasHydrated()) hydrated();
	push({
		event: "start",
		hydrated: useStore.persist.hasHydrated(),
		withParent: withParent(useStore.getState().agents),
		agents: previous.size,
	});
	useStore.persist.onFinishHydration(() => {
		hydrated();
		push({ event: "hydrated", withParent: hydratedWithParent });
	});
	window.addEventListener(DURABLE_STORE_REHYDRATED_EVENT, () =>
		push({ event: "rehydrated" }),
	);
	useStore.subscribe((state, before) => {
		if (state.agents === before.agents) return;
		const next = parents(state.agents);
		const writer = writerFrames();
		for (const [id, parent] of next) {
			if (parent === previous.get(id)) continue;
			push({ event: "runParent", id, set: Boolean(parent), writer });
		}
		previous = next;
	});
}

/** What this window knows about the lead's runtime: when it does not follow
 * a rehost, these name the check that held it back. */
function leadRuntime(leadAgentId: string) {
	const state = useStore.getState();
	const agent = state.agents.find((candidate) => candidate.id === leadAgentId);
	const workspaceId = agent?.runtimeBinding?.workspaceId;
	return {
		sessionId: agent?.sessionId ?? null,
		interactionProfile: agent?.interactionProfile ?? null,
		activity: state.agentActivity[leadAgentId] ?? null,
		runtimeState: agent
			? (state.sessionAgentRuntimeState[agent.sessionId]?.lifecycle ?? null)
			: null,
		census: latestCensus?.sessions
			.filter((session) => session.workspaceId === workspaceId)
			.map((session) => ({
				sessionId: session.sessionId,
				lifecycle: session.lifecycle,
				health: session.health ?? null,
				sessionClass: session.sessionClass ?? null,
				hostProcessAlive: session.hostProcessAlive ?? null,
			})),
		warnings: [...runtimeWarnings],
	};
}

function leadSession(leadAgentId: string) {
	const binding = useStore
		.getState()
		.agents.find((agent) => agent.id === leadAgentId)?.runtimeBinding;
	return binding?.sessionId && binding.workspaceId
		? { sessionId: binding.sessionId, workspaceId: binding.workspaceId }
		: undefined;
}

interface Started {
	readonly leadAgentId: string;
	readonly agentIds: readonly string[];
}

/** What the relation owner says about the workers the lead started. */
function relationFacts(started: Started) {
	const state = useStore.getState();
	const relations = agentRelationsOfState(state);
	return {
		leadSession: leadSession(started.leadAgentId),
		lead: leadRuntime(started.leadAgentId),
		managers: Object.fromEntries(
			started.agentIds.map((id) => [id, relations.managerOf(id) ?? null]),
		),
		sources: Object.fromEntries(
			started.agentIds.map((id) => [
				id,
				relations.managersOf(id).map((edge) => edge.source),
			]),
		),
		runParents: Object.fromEntries(
			started.agentIds.map((id) => [
				id,
				state.agents.find((agent) => agent.id === id)?.runParent ?? null,
			]),
		),
	};
}

function nestedUnderLead(started: Started) {
	const facts = relationFacts(started);
	lastFacts = facts;
	return Object.values(facts.managers).every(
		(manager) => manager === started.leadAgentId,
	);
}

/** What the workers' backend answers the Run parent sync now: the backend
 * each one is asked on, and its answer or failure. */
async function backendRunParents(started: Started) {
	const profiles = Object.fromEntries(
		started.agentIds.map((id) => {
			const agent = useStore.getState().agents.find((each) => each.id === id);
			return [id, agent ? (managedBackendProfileId(agent) ?? null) : "absent"];
		}),
	);
	const profile = Object.values(profiles).find(
		(value): value is string => typeof value === "string" && value !== "absent",
	);
	if (!profile) return { profiles };
	try {
		const read = await readAgentManagerLinks(
			{ profileId: profile },
			started.agentIds,
		);
		return {
			profiles,
			parents: Object.fromEntries(
				[...read.links].map(([id, { runParent }]) => [id, runParent]),
			),
			unread: [...read.unread],
		};
	} catch (error) {
		const code = (error as { code?: unknown })?.code;
		return {
			profiles,
			error: {
				code,
				message: error instanceof Error ? error.message : String(error),
			},
		};
	}
}

function atTopLevel(started: Started) {
	const facts = relationFacts(started);
	lastFacts = facts;
	return Object.values(facts.managers).every((manager) => manager === null);
}

function workFacts(leadAgentId: string) {
	const list = document.querySelector('[data-slot="work-list"]');
	const rows = Array.from(
		list?.querySelectorAll<HTMLElement>("[data-agent-row-key]") ?? [],
	).map((row) => ({
		key: row.dataset.agentRowKey,
		// Needs you, a project group, or a fold within one.
		section: row.closest("section")?.querySelector("h3")?.textContent?.trim(),
		folded: Boolean(row.closest("details")),
		// 0 at its group's top level; a row under an open lead is deeper.
		level: workListLevel(row),
		text: row.textContent?.trim(),
	}));
	const detail = document.querySelector<HTMLElement>(
		`[aria-label="${t("work.detail.label")}"]`,
	);
	return {
		selected: useWorkViewStore.getState().selected,
		needsYouHeading: t("agents.nextUp.needsYou"),
		rows,
		detail: {
			text: detail?.querySelector("header")?.textContent?.trim(),
			// The card above is the lead's own row; the rows below it are the
			// agents it manages.
			managed: Array.from(
				detail?.querySelectorAll<HTMLElement>("[data-agent-row-key]") ?? [],
			)
				.map((row) => row.dataset.agentRowKey)
				.filter((key) => key !== leadAgentId),
		},
	};
}

async function prepare(report: (phase: string, facts?: object) => void) {
	await waitFor("The store did not hydrate", () =>
		useStore.persist.hasHydrated(),
	);
	await waitFor("The workspace did not mount", () =>
		Boolean(getDockview(useStore.getState().activeSpaceId)),
	);
	// The agents' turns are the probe's, not the person's: no desktop
	// notification or Dock badge leaves the disposable app.
	useStore.setState((state) => ({
		notifyPrefs: { ...state.notifyPrefs, enabled: false, appIconBadge: false },
	}));
	// The person already knows Dure: no getting-started guide in new Spaces.
	useStore.getState().setUiPrefs({ onboardingDismissed: true });
	await durableAppStorage.flush();
	// A cold dev server reloads the page while it optimizes dependencies; the
	// client waits until the same page load keeps reporting ready.
	report("ready", { load: crypto.randomUUID() });
}

/** How long the workers must stay under the lead after a rehost: the
 * window re-reads the lead's runtime while its old Session ends. */
const REHOST_HOLD_MS = 10_000;

/** The client rehosts the lead through the backend. The workers must stay
 * under the lead the backend recorded throughout. Whether this window moves
 * the lead's own binding to the new Session is #1097's, so the window's lead
 * Session is reported, not required. */
async function rehosted(
	home: string,
	step: number,
	started: Started,
	report: (phase: string, facts?: object) => void,
) {
	await waitForFile(`${home}/rehosted-${step}`, `Rehost ${step} was not run`);
	await settle(
		`The workers left the lead after rehost ${step}`,
		() => nestedUnderLead(started),
		240_000,
		REHOST_HOLD_MS,
	);
	report(`rehosted-${step}`, relationFacts(started));
}

async function startAndReplace(
	home: string,
	stage: string | null,
	report: (phase: string, facts?: object) => void,
) {
	const lead = JSON.parse(
		await waitForFile(`${home}/lead-started.json`, "The lead was not started"),
	) as { leadAgentId: string };
	const leadOnly: Started = { leadAgentId: lead.leadAgentId, agentIds: [] };
	await waitFor(
		"The lead never bound its Hmux Session",
		() => Boolean(leadSession(lead.leadAgentId)),
		180_000,
	);
	report("lead", { session: leadSession(lead.leadAgentId) });
	await rehosted(home, 1, leadOnly, report);

	const started = JSON.parse(
		await waitForFile(
			`${home}/runs-started.json`,
			"The workers were not started",
		),
	) as Started;
	await settle(
		"The workers never nested under the lead",
		() => nestedUnderLead(started),
		300_000,
	);
	report("nested", relationFacts(started));
	for (const step of LATER_REHOSTS) await rehosted(home, step, started, report);

	const workers = new Set(started.agentIds);
	const withoutParents = (agents: readonly Agent[]): Agent[] =>
		agents.map((agent) => {
			if (!workers.has(agent.id)) return agent;
			const { runParent: _forgotten, ...rest } = agent;
			return rest;
		});
	// A write of the Agent list that drops the workers' Run parents: the sync
	// records again the answers it holds, without asking the backend.
	await waitForFile(`${home}/forget`, "Forgetting was not requested");
	useStore.setState((state) => ({ agents: withoutParents(state.agents) }));
	if (stage === "before") {
		await settle("The workers did not leave the lead", () =>
			atTopLevel(started),
		);
	} else {
		await settle(
			"The sync did not record the dropped Run parents again",
			() =>
				nestedUnderLead(started) &&
				started.agentIds.every(
					(id) =>
						useStore.getState().agents.find((agent) => agent.id === id)
							?.runParent,
				),
		);
	}
	report("forgotten", { ...relationFacts(started), trace: runParentTrace });
	await waitForFile(`${home}/reload`, "The reload was not requested");
	// Agents saved before the client kept parents: the saved list has none,
	// so the next app session must ask the backend for them.
	await durableAppStorage.flush();
	await durableAppStorage.transact(DURABLE_APP_STORE_NAME, (current) => {
		check(current, "The app state was never saved");
		return {
			value: {
				...current,
				state: {
					...current.state,
					agents: withoutParents(current.state.agents),
				},
			},
			result: undefined,
		};
	});
	const saved = await durableAppStorage.read(
		DURABLE_APP_STORE_NAME,
		(value) =>
			(value?.state.agents ?? []).filter(
				(agent) => workers.has(agent.id) && agent.runParent,
			).length,
	);
	check(saved === 0, "The saved Agent list kept the workers' Run parents");
	location.reload();
}

async function afterReload(
	home: string,
	stage: string | null,
	report: (phase: string, facts?: object) => void,
) {
	const started = JSON.parse(
		await waitForFile(
			`${home}/runs-started.json`,
			"The workers were not started",
		),
	) as Started;
	if (stage === "before") {
		// Long enough for a sync that would run at startup to have answered.
		await new Promise((done) => setTimeout(done, 30_000));
		await settle("The workers did not stay at the top level", () =>
			atTopLevel(started),
		);
		report("roots", relationFacts(started));
	} else {
		// What the saved Agent list gave the workers when this window loaded.
		const saved = (hydratedWithParent ?? []).filter((id) =>
			started.agentIds.includes(id),
		);
		check(
			saved.length === 0,
			`The saved Agent list still gave workers a Run parent: ${saved.join(", ")}`,
		);
		try {
			await settle(
				"The Run parent sync did not bring the workers back under the lead",
				() => nestedUnderLead(started),
				180_000,
			);
		} catch (error) {
			lastFacts = {
				...relationFacts(started),
				backend: await backendRunParents(started),
				trace: runParentTrace,
			};
			throw error;
		}
		report("restored", {
			...relationFacts(started),
			backend: await backendRunParents(started),
			trace: runParentTrace,
		});
	}

	for (const theme of THEMES) {
		useStore.getState().setUiPrefs({ theme });
		await durableAppStorage.flush();
		const themed = () =>
			document.documentElement.classList.contains("dark") ===
			(theme === "dark");
		useWorkViewStore.setState({
			...WORK_VIEW_DEFAULT,
			selected: started.leadAgentId,
		});
		useWindowSidebarStore.setState({ open: true });
		openWorkColumnsForQa();
		await settle(`The ${theme} Work view did not settle`, () => {
			const facts = workFacts(started.leadAgentId);
			lastFacts = facts;
			return (
				themed() &&
				facts.rows.some((row) => row.key === started.leadAgentId) &&
				facts.detail.managed.length ===
					(stage === "before" ? 0 : started.agentIds.length)
			);
		});
		await capture(home, report, `work-${theme}`, () => ({
			dark: themed() && theme === "dark",
			...workFacts(started.leadAgentId),
		}));
	}
	report("done", relationFacts(started));
}

/** Report a phase and wait for the client to capture the window. */
async function capture(
	home: string,
	report: (phase: string, facts?: object) => void,
	phase: string,
	facts: () => object,
) {
	dismissNotices();
	report(phase, facts());
	await waitForFile(
		`${home}/captured-${phase}`,
		`The ${phase} capture was not acknowledged`,
		180_000,
	);
}

async function run(
	stage: string | null,
	report: (phase: string, facts?: object) => void,
) {
	const home = await homeDir();
	check(
		home.includes("/dure-agent-lead.") && home.endsWith("/home"),
		"Agent lead QA escaped its disposable HOME",
	);
	watchRuntime();
	await prepare(report);
	// The client's markers are empty files: one that exists was written.
	if ((await readText(`${home}/reload`)) !== undefined) {
		await afterReload(home, stage, report);
	} else await startAndReplace(home, stage, report);
}

export async function runAgentLeadProbe() {
	const params = new URLSearchParams(location.search);
	const proof = params.get("qaAgentLead");
	if (!import.meta.env.DEV || !proof) return;
	const report = (phase: string, facts: object = {}) =>
		qaLog(`agent-lead-${phase}`, { proof, ...facts });
	try {
		report("started");
		await run(params.get("stage"), report);
	} catch (error) {
		report("failed", {
			error: error instanceof Error ? error.message : String(error),
			lastFacts,
		});
	}
}
