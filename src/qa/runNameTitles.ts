import { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import { agentTitle } from "@/lib/agents/agentTitle";
import { t } from "@/lib/i18n";
import { homeDir, readFile } from "@/lib/ipc";
import { webviewStorageOptions } from "@/lib/ipc/core";
import { qaLog } from "@/lib/qa/qaLog";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { findAgentPanel } from "@/lib/workspace/dock/dockPanelParameters";
import {
	getDockview,
	mountedDockviewEntries,
} from "@/lib/workspace/dock/dockRegistry";
import { waitForSecondaryWindowCreation } from "@/lib/workspace/window/secondaryWindowOperation";
import { SECONDARY_WINDOW_LABEL_PREFIX } from "@/lib/workspace/window/windowLabel";
import { WORK_VIEW_DEFAULT } from "@/lib/work/workViewState";
import { useWorkViewStore } from "@/lib/work/workViewStore";
import { durableAppStorage, useStore } from "@/store";

/** Inside the real App in WKWebView: the client starts two leads with
 * `dure run --name` and one Run without a name, all top-level in one
 * project. Nothing here seeds a title or the name fact: the probe waits for
 * the app to read each Run's fact from the backend, then reports the titles
 * the pane headers, the Work rows, the Spaces rows and the large window
 * draw, and shows the Work view, the Spaces list and a lead's large window
 * in both themes. */

const THEMES = ["light", "dark"] as const;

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

/** A condition that keeps holding: a durable rehydration or a late effect
 * can still undo what the probe just set. */
async function settle(
	message: string,
	ready: () => boolean,
	timeoutMs = 120_000,
) {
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

interface Started {
	readonly spaceId: string;
	/** Agent ids by the name the client gave, or `made-up` for the Run it
	 * started without one. */
	readonly agentIds: Readonly<Record<string, string>>;
}

/** Every surface's title for each Run the client started. */
function titleFacts(started: Started) {
	const state = useStore.getState();
	const api = getDockview(started.spaceId);
	const workRows = Array.from(
		document.querySelectorAll<HTMLElement>(
			'[data-slot="work-list"] [data-agent-row-key]',
		),
	);
	const spacesRows = Array.from(
		document.querySelectorAll<HTMLElement>("[data-space-key]"),
	);
	return Object.fromEntries(
		Object.entries(started.agentIds).map(([given, id]) => {
			const agent = state.agents.find((candidate) => candidate.id === id);
			const panel = api && findAgentPanel(api, id);
			const workRow = workRows.find((row) => row.dataset.agentRowKey === id);
			const spacesRow = spacesRows.find(
				(row) => panel && row.dataset.spaceKey === panel.id,
			);
			return [
				given,
				{
					id,
					name: agent?.name ?? null,
					nameSupplied: agent?.nameSupplied ?? null,
					worktreePath: agent?.worktreePath ?? null,
					pane: panel?.title ?? null,
					// The row's title line (AgentRow); muted lines are its meta.
					work:
						workRow
							?.querySelector("span.truncate.text-foreground")
							?.textContent?.trim() ?? null,
					workText: workRow?.textContent?.trim() ?? null,
					spaces:
						spacesRow
							?.querySelector('[data-row-line="title"]')
							?.textContent?.trim() ?? null,
					largeWindow: agent ? agentTitle(agent, state) : null,
				},
			];
		}),
	);
}

type Facts = ReturnType<typeof titleFacts>;

/** The leads read as their names everywhere; the Run with a made-up name
 * reads as what it runs or its folder. */
function titled(facts: Facts, surface: "pane" | "work" | "spaces") {
	return Object.entries(facts).every(([given, entry]) =>
		given === "made-up"
			? entry.nameSupplied === false &&
				entry.name !== null &&
				entry[surface] !== null &&
				entry[surface] !== entry.name
			: entry.nameSupplied === true &&
				entry[surface] === given &&
				entry.largeWindow === given,
	);
}

async function run(report: (phase: string, facts?: object) => void) {
	const home = await homeDir();
	check(
		home.includes("/dure-run-name-titles.") && home.endsWith("/home"),
		"Run name titles QA escaped its disposable HOME",
	);
	await waitFor("The store did not hydrate", () =>
		useStore.persist.hasHydrated(),
	);
	await waitFor("The workspace did not mount", () =>
		Boolean(getDockview(useStore.getState().activeSpaceId)),
	);
	// The Runs' turns are the probe's, not the person's: no desktop
	// notification or Dock badge leaves the disposable app.
	useStore.setState((state) => ({
		notifyPrefs: { ...state.notifyPrefs, enabled: false, appIconBadge: false },
	}));
	useStore.getState().setUiPrefs({ onboardingDismissed: true });
	await durableAppStorage.flush();
	useWindowSidebarStore.setState({ open: true });
	report("ready");

	const started = JSON.parse(
		await waitForFile(`${home}/runs-started.json`, "The Runs were not started"),
	) as Started;
	useWindowSidebarStore.getState().setTab("work");
	useWorkViewStore.setState({
		...WORK_VIEW_DEFAULT,
		selected: started.agentIds["lead-auth"],
	});
	await settle(
		"The Runs never read as their names",
		() => {
			const facts = titleFacts(started);
			lastFacts = facts;
			return titled(facts, "pane") && titled(facts, "work");
		},
		300_000,
	);
	report("titled", { titles: titleFacts(started) });

	let large: WebviewWindow | undefined;
	for (const theme of THEMES) {
		useStore.getState().setUiPrefs({ theme });
		await durableAppStorage.flush();
		const themed = () =>
			document.documentElement.classList.contains("dark") ===
			(theme === "dark");

		useWindowSidebarStore.getState().setTab("work");
		useWorkViewStore.setState({
			...WORK_VIEW_DEFAULT,
			selected: started.agentIds["lead-auth"],
		});
		await settle(`The ${theme} Work view did not settle`, () => {
			const facts = titleFacts(started);
			lastFacts = facts;
			return themed() && titled(facts, "work");
		});
		await capture(home, report, `work-${theme}`, () => ({
			dark: themed() && theme === "dark",
			titles: titleFacts(started),
		}));

		useWindowSidebarStore.getState().setTab("spaces");
		await settle(`The ${theme} Spaces list did not settle`, () => {
			const facts = titleFacts(started);
			lastFacts = facts;
			return themed() && titled(facts, "spaces");
		});
		await capture(home, report, `spaces-${theme}`, () => ({
			dark: themed() && theme === "dark",
			titles: titleFacts(started),
		}));

		// The large window a person opens from the Work view, off-screen
		// and unfocusable, larger than the main window so the client finds
		// it by size. Its theme follows the app's.
		if (!large) {
			const id = started.agentIds["lead-auth"];
			const label = `${SECONDARY_WINDOW_LABEL_PREFIX}session-${id}`;
			const opened = new WebviewWindow(label, {
				...(await webviewStorageOptions()),
				url: `index.html?sessionWindow=${encodeURIComponent(id)}&sourceWindow=main`,
				width: 1440,
				height: 900,
				x: -4000,
				y: -2000,
				visible: true,
				focus: false,
				focusable: false,
			});
			large = await waitForSecondaryWindowCreation(opened, () =>
				WebviewWindow.getByLabel(label),
			);
		}
		// The window paints its heading from the synced store.
		await new Promise((done) => setTimeout(done, 4_000));
		await capture(home, report, `large-${theme}`, () => ({
			dark: theme === "dark",
			titles: titleFacts(started),
		}));
	}
	await large?.close();
	report("done", { titles: titleFacts(started) });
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

export async function runRunNameTitlesProbe() {
	const proof = new URLSearchParams(location.search).get("qaRunNameTitles");
	if (!import.meta.env.DEV || !proof) return;
	const report = (phase: string, facts: object = {}) =>
		qaLog(`run-name-titles-${phase}`, { proof, ...facts });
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
