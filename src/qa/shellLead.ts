import { agentRelationsOfState } from "@/lib/agents/relations/agentRelationFacts";
import {
	isShellNodeKey,
	pastSessionHolderKey,
	shellNodeKey,
	shellRelationNodeIndexOf,
} from "@/lib/agents/relations/shellRelationNodes";
import { t } from "@/lib/i18n";
import { homeDir, readFile } from "@/lib/ipc";
import { openWorkColumnsForQa } from "@/lib/qa/openWorkColumnsForQa";
import { qaLog } from "@/lib/qa/qaLog";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { findAgentPanel } from "@/lib/workspace/dock/dockPanelParameters";
import {
	getDockview,
	mountedDockviewEntries,
} from "@/lib/workspace/dock/dockRegistry";
import { workListLevel } from "@/lib/work/workListFocus";
import { WORK_VIEW_DEFAULT } from "@/lib/work/workViewState";
import { useWorkViewStore } from "@/lib/work/workViewStore";
import { durableAppStorage, useStore } from "@/store";

/** Inside the real App in WKWebView: the client opens a plain shell pane and
 * types `dure run` into it, as a person would, then loses the shell's Host
 * twice and recovers the dead shell in the same pane with a new Session each
 * time.
 * Nothing here seeds a relation: the probe only waits for the Runs the shell
 * started to arrive through the app's own presentation and to stay under
 * the shell across both replacements, then shows the Spaces list and the
 * Work view in both themes and reports what they draw. */

/** How many times the client replaces the shell pane's Session. */
const REPLACEMENTS = 2;

const THEMES = ["light", "dark"] as const;

function check(condition: unknown, message: string): asserts condition {
	if (!condition) throw new Error(message);
}

async function waitFor(message: string, ready: () => boolean, timeoutMs = 60_000) {
	const deadline = performance.now() + timeoutMs;
	while (!ready()) {
		check(performance.now() < deadline, message);
		await new Promise((done) => setTimeout(done, 100));
	}
}

/** A condition that keeps holding: a durable rehydration or a late effect
 * can still undo what the probe just set. */
async function settle(message: string, ready: () => boolean, timeoutMs = 120_000) {
	const deadline = performance.now() + timeoutMs;
	let since: number | undefined;
	for (;;) {
		const now = performance.now();
		check(now < deadline, message);
		dismissNotices();
		if (!ready()) since = undefined;
		else if (since === undefined) since = now;
		else if (now - since >= 800) return;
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

/** What the last settle saw, for the failure report. */
let lastFacts: unknown;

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

function shellParams(spaceId: string, panelId: string) {
	return getDockview(spaceId)?.getPanel(panelId)?.params;
}

/** The plain shell pane the client opened, once its Hmux Session is bound. */
function shellPane(spaceId: string, panelId: string) {
	const params = shellParams(spaceId, panelId) as
		| { binding?: { sessionId?: string; workspaceId?: string } }
		| undefined;
	const binding = params?.binding;
	return binding?.sessionId && binding.workspaceId
		? { sessionId: binding.sessionId, workspaceId: binding.workspaceId }
		: undefined;
}

interface Started {
	readonly spaceId: string;
	readonly shellPanelId: string;
	readonly agentIds: readonly string[];
}

/** What the relation owner says about the Runs the shell started. */
function relationFacts(started: Started) {
	const state = useStore.getState();
	const relations = agentRelationsOfState(state);
	const shells = shellRelationNodeIndexOf(state);
	return {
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
		shells: shells.nodes.map((node) => ({
			key: node.key,
			session: node.session,
			panes: node.panes.map((pane) => [pane.desktopId, pane.key]),
		})),
		pastSessions: shells.pastSessions.map((past) => ({
			session: past.session,
			holder: pastSessionHolderKey(past.holder),
		})),
	};
}

function spacesFacts(started: Started) {
	const api = getDockview(started.spaceId);
	const workerPanels = Object.fromEntries(
		started.agentIds.map((id) => [id, api && findAgentPanel(api, id)?.id]),
	);
	const rows = Array.from(
		document.querySelectorAll<HTMLElement>("[data-space-key]"),
	).map((row) => ({
		key: row.dataset.spaceKey,
		kind: row.dataset.spaceKind,
		title: row.querySelector('[data-row-line="title"]')?.textContent?.trim(),
		nested: Boolean(row.closest('[data-slot="lead-workers"]')),
	}));
	const folds = Array.from(
		document.querySelectorAll<HTMLElement>('[data-slot="lead-workers"]'),
	).map((fold) => ({
		label: fold.querySelector("summary")?.textContent?.trim(),
		open: fold.querySelector("details")?.open ?? null,
	}));
	return { workerPanels, rows, folds };
}

function workFacts(shellKey: string) {
	const list = document.querySelector('[data-slot="work-list"]');
	const rows = Array.from(
		list?.querySelectorAll<HTMLElement>("[data-agent-row-key]") ?? [],
	).map((row) => {
		const dot = row.querySelector(".agent-status-dot");
		return {
			key: row.dataset.agentRowKey,
			// Needs you, a project group, or a fold within one.
			section: row.closest("section")?.querySelector("h3")?.textContent?.trim(),
			folded: Boolean(row.closest("details")),
			// 0 at its group's top level; a row under an open lead is deeper.
			level: workListLevel(row),
			text: row.textContent?.trim(),
			tone: dot?.getAttribute("data-agent-tone") ?? null,
			fill: dot?.getAttribute("data-agent-fill") ?? null,
		};
	});
	const detail = document.querySelector<HTMLElement>(
		`[aria-label="${t("work.detail.label")}"]`,
	);
	const card = detail?.querySelector("header .agent-status-dot");
	return {
		selected: useWorkViewStore.getState().selected,
		shellKey,
		needsYouHeading: t("agents.nextUp.needsYou"),
		rows,
		detail: {
			text: detail?.querySelector("header")?.textContent?.trim(),
			tone: card?.getAttribute("data-agent-tone") ?? null,
			fill: card?.getAttribute("data-agent-fill") ?? null,
			// The card above is the shell's own row; the rows below it are the
			// agents it manages.
			managed: Array.from(
				detail?.querySelectorAll<HTMLElement>("[data-agent-row-key]") ?? [],
			)
				.map((row) => row.dataset.agentRowKey)
				.filter((key) => key !== shellKey),
		},
	};
}

async function run(report: (phase: string, facts?: object) => void) {
	const home = await homeDir();
	check(
		home.includes("/dure-shell-lead.") && home.endsWith("/home"),
		"Shell lead QA escaped its disposable HOME",
	);
	await waitFor("The store did not hydrate", () => useStore.persist.hasHydrated());
	await waitFor("The workspace did not mount", () =>
		Boolean(getDockview(useStore.getState().activeSpaceId)),
	);
	// The workers' turns are the probe's, not the person's: no desktop
	// notification or Dock badge leaves the disposable app.
	useStore.setState((state) => ({
		notifyPrefs: { ...state.notifyPrefs, enabled: false, appIconBadge: false },
	}));
	// The person already knows Dure: no getting-started guide in new Spaces.
	useStore.getState().setUiPrefs({ onboardingDismissed: true });
	await durableAppStorage.flush();
	useWindowSidebarStore.setState({ open: true });
	useWindowSidebarStore.getState().setTab("spaces");
	report("ready");

	// The client opened the shell pane: report the Session it holds.
	const created = JSON.parse(
		await waitForFile(`${home}/shell-created.json`, "The shell pane was not created"),
	) as { spaceId: string; panelId: string };
	await waitFor(
		"The shell pane never bound its Hmux Session",
		() => Boolean(shellPane(created.spaceId, created.panelId)),
		120_000,
	);
	report("shell", { session: shellPane(created.spaceId, created.panelId) });

	// The client typed `dure run` into it; wait for what the app presents.
	const started = JSON.parse(
		await waitForFile(`${home}/runs-started.json`, "The Runs were not started"),
	) as Started;
	let shellKey = "";
	await settle(
		"The Runs the shell started never nested under it",
		() => {
			const facts = relationFacts(started);
			const managers = Object.values(facts.managers);
			const first = managers[0];
			if (!first || !isShellNodeKey(first)) return false;
			if (!managers.every((manager) => manager === first)) return false;
			// Every worker's pane is open beside the shell, and Spaces nests it.
			const api = getDockview(started.spaceId);
			if (!started.agentIds.every((id) => api && findAgentPanel(api, id))) {
				return false;
			}
			shellKey = first;
			return true;
		},
		300_000,
	);
	report("nested", relationFacts(started));

	// The client replaces the Session behind the shell pane: the pane shows a
	// new Session, and the Runs the shell started stay under it.
	for (let replacement = 1; replacement <= REPLACEMENTS; replacement += 1) {
		const before = shellPane(started.spaceId, started.shellPanelId);
		await waitForFile(
			`${home}/replaced-${replacement}`,
			`Replacement ${replacement} was not requested`,
		);
		await settle(
			`The Runs left the shell after replacement ${replacement}`,
			() => {
				const session = shellPane(started.spaceId, started.shellPanelId);
				if (!session || !before || session.sessionId === before.sessionId) {
					return false;
				}
				const key = shellNodeKey(session);
				const facts = relationFacts(started);
				lastFacts = facts;
				if (
					!Object.values(facts.managers).every((manager) => manager === key)
				) {
					return false;
				}
				shellKey = key;
				return true;
			},
			// A lost Host is noticed on the app's next maintenance pass.
			240_000,
		);
		const params = shellParams(started.spaceId, started.shellPanelId) ?? {};
		report(`replaced-${replacement}`, {
			session: shellPane(started.spaceId, started.shellPanelId),
			// Which recovery ran: the pane-set transaction leaves its handoff.
			runtime: (params.binding as { runtime?: string } | undefined)?.runtime,
			paneSetHandoff: "hmuxStandaloneHandoff" in params,
			// The app's automatic pass observes only a visible window.
			visibility: document.visibilityState,
			...relationFacts(started),
		});
	}

	for (const theme of THEMES) {
		useStore.getState().setUiPrefs({ theme });
		await durableAppStorage.flush();
		const themed = () =>
			document.documentElement.classList.contains("dark") === (theme === "dark");

		useWindowSidebarStore.getState().setTab("spaces");
		await settle(`The ${theme} Spaces list did not settle`, () => {
			const facts = spacesFacts(started);
			lastFacts = facts;
			const { rows, workerPanels } = facts;
			return (
				themed() &&
				Object.values(workerPanels).every((panel) =>
					rows.some((row) => row.key === panel && row.nested),
				)
			);
		});
		await capture(home, report, `spaces-${theme}`, () => ({
			dark: themed() && theme === "dark",
			...spacesFacts(started),
		}));

		useWorkViewStore.setState({ ...WORK_VIEW_DEFAULT, selected: shellKey });
		openWorkColumnsForQa();
		await settle(`The ${theme} Work view did not settle`, () => {
			const facts = workFacts(shellKey);
			lastFacts = facts;
			return (
				themed() &&
				facts.rows.some((row) => row.key === shellKey) &&
				facts.detail.managed.length === started.agentIds.length
			);
		});
		await capture(home, report, `work-${theme}`, () => ({
			dark: themed() && theme === "dark",
			...workFacts(shellKey),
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

export async function runShellLeadProbe() {
	const proof = new URLSearchParams(location.search).get("qaShellLead");
	if (!import.meta.env.DEV || !proof) return;
	const report = (phase: string, facts: object = {}) =>
		qaLog(`shell-lead-${phase}`, { proof, ...facts });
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
