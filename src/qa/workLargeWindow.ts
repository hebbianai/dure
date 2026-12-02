import { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import { t } from "@/lib/i18n";
import { homeDir, readFile } from "@/lib/ipc";
import { webviewStorageOptions } from "@/lib/ipc/core";
import { qaLog } from "@/lib/qa/qaLog";
import {
	useWindowSidebarStore,
	windowMainView,
} from "@/lib/sidebar/windowSidebarStore";
import { WORK_VIEW_DEFAULT } from "@/lib/work/workViewState";
import { useWorkViewStore } from "@/lib/work/workViewStore";
import { findAgentPanel } from "@/lib/workspace/dock/dockPanelParameters";
import {
	getDockview,
	mountedDockviewEntries,
} from "@/lib/workspace/dock/dockRegistry";
import {
	type AgentSessionSource,
	agentSessionSourceIsOpen,
	rememberAgentSessionSource,
} from "@/lib/workspace/window/agentSessionWindowSource";
import { waitForSecondaryWindowCreation } from "@/lib/workspace/window/secondaryWindowOperation";
import { SECONDARY_WINDOW_LABEL_PREFIX } from "@/lib/workspace/window/windowLabel";
import { windowRoleUrl } from "@/lib/workspace/window/windowRole";
import { GLASS_WINDOW_NATIVE_OPTIONS } from "@/lib/workspace/window/windows";
import { durableAppStorage, useStore } from "@/store";

/** Inside the real App in WKWebView (#1197): the client starts one lead with
 * `dure run` into a Space other than the one shown. The probe shows the
 * lead in the Work view, opens its large window by pressing the Work card's
 * button, closes it as a person does, and reports where the main window is
 * after each step: the main view, the active Space and the Work view's
 * selection. It does the same from the Spaces deck, on the
 * lead's own Space and on another one. Every window stays off-screen and
 * unfocusable. */

const THEMES = ["light", "dark"] as const;

function check(condition: unknown, message: string): asserts condition {
	if (!condition) throw new Error(message);
}

/** What the last wait saw, for the failure report. */
let lastFacts: unknown;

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
	readonly agentId: string;
}

/** Where the main window is: what its main area shows, the active Space and
 * the Work view's selection, with the large window's hold on the pane. */
function windowFacts(started: Started, source: AgentSessionSource) {
	const api = getDockview(started.spaceId);
	return {
		view: windowMainView(),
		activeSpaceId: useStore.getState().activeSpaceId,
		selected: useWorkViewStore.getState().selected,
		largeWindowHoldsPane: agentSessionSourceIsOpen(started.agentId, source),
		proxyShown:
			document.querySelector("[data-agent-session-window-proxy]") !== null,
		leadSpaceActivePanel: api?.activePanel?.id ?? null,
		focusInTerminal: Boolean(
			document.activeElement?.closest("[data-terminal-surface-id]"),
		),
	};
}

/** Where every large window in this probe opens: off-screen, unfocusable,
 * and smaller than the main window, so the client still finds the main
 * window by size. */
const OFF_SCREEN_FRAME = {
	width: 900,
	height: 600,
	x: -4000,
	y: -2000,
	visible: true,
	focus: false,
	focusable: false,
} as const;

interface TauriInvokeHost {
	invoke: (command: string, args?: unknown, ...rest: unknown[]) => unknown;
}

/** Presses the Work card's own Open large window button, as a person does.
 * The window it creates is the product's (openAgentSessionWindow: its URL,
 * remembered source and reveal); only the frame the button sends is moved
 * off-screen and made unfocusable at the Tauri bridge. */
async function openFromCard(started: Started, label: string) {
	const host = (window as { __TAURI_INTERNALS__?: TauriInvokeHost })
		.__TAURI_INTERNALS__;
	check(host, "The app has no Tauri bridge");
	const invoke = host.invoke;
	host.invoke = (command, args, ...rest) => {
		const options = (args as { options?: { label?: unknown } } | undefined)
			?.options;
		return invoke.call(
			host,
			command,
			command === "plugin:webview|create_webview_window" &&
				options?.label === label
				? { ...(args as object), options: { ...options, ...OFF_SCREEN_FRAME } }
				: args,
			...rest,
		);
	};
	try {
		const button = document.querySelector<HTMLButtonElement>(
			`[data-work-column="${CSS.escape(started.agentId)}"] header button[aria-label="${t("work.detail.openLargeWindow")}"]`,
		);
		check(button, "The Work card has no Open large window button");
		button.click();
		const deadline = performance.now() + 60_000;
		for (;;) {
			const opened = await WebviewWindow.getByLabel(label);
			if (opened) return opened;
			check(performance.now() < deadline, "The card's button opened no window");
			await new Promise((done) => setTimeout(done, 100));
		}
	} finally {
		host.invoke = invoke;
	}
}

/** The lead's large window for its pane, the way the pane toolbar and the
 * Work card open it (the same URL and remembered source), in the off-screen
 * frame. */
async function openDirectly(
	started: Started,
	source: AgentSessionSource,
	label: string,
) {
	rememberAgentSessionSource(started.agentId, source);
	const opened = new WebviewWindow(label, {
		...(await webviewStorageOptions()),
		url: windowRoleUrl({
			kind: "sessionWindow",
			agentId: started.agentId,
			source,
		}),
		title: "Dure",
		titleBarStyle: "overlay",
		hiddenTitle: true,
		dragDropEnabled: false,
		...GLASS_WINDOW_NATIVE_OPTIONS,
		...OFF_SCREEN_FRAME,
	});
	return waitForSecondaryWindowCreation(opened, () =>
		WebviewWindow.getByLabel(label),
	);
}

/** Opens the lead's large window from the Work card or directly; it is open
 * once the pane hands its view over. */
async function openLargeWindow(
	started: Started,
	source: AgentSessionSource,
	from: "card" | "direct",
) {
	const label = `${SECONDARY_WINDOW_LABEL_PREFIX}session-${started.agentId}`;
	const large =
		from === "card"
			? await openFromCard(started, label)
			: await openDirectly(started, source, label);
	await settle("The large window never took the pane's view", () => {
		const facts = windowFacts(started, source);
		lastFacts = facts;
		return facts.largeWindowHoldsPane && facts.proxyShown;
	});
	return {
		async close() {
			await large.close();
			const deadline = performance.now() + 30_000;
			while (await WebviewWindow.getByLabel(label)) {
				check(performance.now() < deadline, "The large window did not close");
				await new Promise((done) => setTimeout(done, 100));
			}
			// The pane takes its view back, and a return that never confirms
			// fails open within 4 s: report after both.
			await settle(
				"The pane never took its view back",
				() => {
					const facts = windowFacts(started, source);
					lastFacts = facts;
					return !facts.largeWindowHoldsPane && !facts.proxyShown;
				},
				30_000,
				5_000,
			);
		},
	};
}

async function holdTheme(theme: (typeof THEMES)[number]) {
	useStore.getState().setUiPrefs({ theme });
	await durableAppStorage.flush();
	await settle(`The ${theme} theme did not hold`, () => {
		if (useStore.getState().uiPrefs?.theme !== theme) {
			useStore.getState().setUiPrefs({ theme });
		}
		return (
			document.documentElement.classList.contains("dark") === (theme === "dark")
		);
	});
}

async function run(report: (phase: string, facts?: object) => void) {
	const home = await homeDir();
	check(
		home.includes("/dure-work-large-window.") && home.endsWith("/home"),
		"Work large window QA escaped its disposable HOME",
	);
	await settle("The store did not hydrate", () =>
		useStore.persist.hasHydrated(),
	);
	await settle("The workspace did not mount", () =>
		Boolean(getDockview(useStore.getState().activeSpaceId)),
	);
	const shownSpaceId = useStore.getState().activeSpaceId;
	// The lead's turns are the probe's, not the person's: no desktop
	// notification or Dock badge leaves the disposable app.
	useStore.setState((state) => ({
		notifyPrefs: { ...state.notifyPrefs, enabled: false, appIconBadge: false },
	}));
	useStore.getState().setUiPrefs({ onboardingDismissed: true });
	await durableAppStorage.flush();
	useWindowSidebarStore.setState({ open: true });
	report("ready", { shownSpaceId });

	const started = JSON.parse(
		await waitForFile(`${home}/run-started.json`, "The lead was not started"),
	) as Started;
	check(
		started.spaceId !== shownSpaceId,
		"The lead must live in another Space",
	);
	await settle("The lead's pane never opened", () => {
		const api = getDockview(started.spaceId);
		return Boolean(api && findAgentPanel(api, started.agentId));
	});
	const api = getDockview(started.spaceId);
	const panel = api && findAgentPanel(api, started.agentId);
	check(panel, "The lead has no pane");
	const source: AgentSessionSource = {
		windowLabel: "main",
		paneOwnerId: `${started.spaceId}:${panel.id}`,
	};
	const facts = () => ({
		...windowFacts(started, source),
		shownSpaceId,
		leadSpaceId: started.spaceId,
		leadPanelId: panel.id,
	});

	for (const theme of THEMES) {
		// Each theme starts from the same place: the Work view in front of
		// the Space that was shown, the lead selected.
		useStore.getState().setActiveSpace(shownSpaceId, "mount");
		useWindowSidebarStore.getState().setTab("work");
		useWorkViewStore.setState({
			...WORK_VIEW_DEFAULT,
			selected: started.agentId,
		});
		await holdTheme(theme);
		await settle(`The ${theme} Work view did not settle`, () => {
			const current = facts();
			lastFacts = current;
			return (
				current.view === "work" &&
				current.selected === started.agentId &&
				document.querySelector(
					`[data-work-column="${CSS.escape(started.agentId)}"]`,
				) !== null
			);
		});
		await capture(home, report, `work-${theme}`, facts);

		const large = await openLargeWindow(started, source, "card");
		await capture(home, report, `opened-${theme}`, () => ({
			...facts(),
			openedFrom: "card",
		}));
		await large.close();
		await capture(home, report, `closed-${theme}`, facts);
	}

	// From the Spaces deck: on the lead's own Space the pane gets its focus
	// back; on another Space the window stays there.
	for (const [phase, spaceId] of [
		["lead-space", started.spaceId],
		["other-space", shownSpaceId],
	] as const) {
		useStore.getState().setActiveSpace(spaceId, "reveal");
		await settle(`The ${phase} Space was not shown`, () => {
			const current = facts();
			lastFacts = current;
			return current.view === "spaces" && current.activeSpaceId === spaceId;
		});
		// Nothing holds keyboard focus before the large window opens.
		(document.activeElement as HTMLElement | null)?.blur();
		const large = await openLargeWindow(started, source, "direct");
		await large.close();
		report(phase, facts());
	}
	report("done");
}

/** Report a phase and wait for the client to capture the main window. */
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

export async function runWorkLargeWindowProbe() {
	const proof = new URLSearchParams(location.search).get("qaWorkLargeWindow");
	if (!import.meta.env.DEV || !proof) return;
	const report = (phase: string, facts: object = {}) =>
		qaLog(`work-large-window-${phase}`, { proof, ...facts });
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
