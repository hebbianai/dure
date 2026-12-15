import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { t } from "@/lib/i18n";
import { homeDir, readFile } from "@/lib/ipc";
import { qaLog } from "@/lib/qa/qaLog";
import {
	hasSessionAgentRuntimeObservation,
	type SessionAgentRuntimeObservation,
} from "@/lib/sessions/runtime/sessionRuntimeStoreSlice";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { NO_ROW_PICKS } from "@/lib/ui/rowPicks";
import { getDockview } from "@/lib/workspace/dock/dockRegistry";
import { createHmuxStandaloneTerminalOn } from "@/lib/workspace/dock/standaloneShellTerminal";
import { workListLevel } from "@/lib/work/workListFocus";
import { WORK_VIEW_DEFAULT } from "@/lib/work/workViewState";
import { useWorkViewStore } from "@/lib/work/workViewStore";
import { durableAppStorage, useStore } from "@/store";
import { agentFixture, managedBindingFixture } from "@/test/agentFixtures";
import type { AgentActivity, Project } from "@/types";

/** Inside the real App in WKWebView, the founder's case: a project whose
 * working lead has a dozen agents beside it that nothing nests, resting under
 * Idle, and a second lead with its own team. The probe picks rows the way a
 * person does (Cmd-click, a plain click and a Shift-click), opens a picked
 * row's menu, and moves them all under the lead in one pick. The agents run
 * on the app's local backend, which records each move: the client seeds
 * their backend records once the app is ready. Last, the client moves some
 * again with `dure runs parent`, through that backend, and the backend's
 * change feed brings the moves here. */

const PROJECT = "catchtype";
const LEAD = "qa-picks-lead";
const IOS_LEAD = "qa-picks-ios-lead";

interface SeededAgent {
	readonly id: string;
	readonly title: string;
	readonly activity: AgentActivity;
	readonly askedMinutesAgo: number;
	readonly manager?: string;
	/** Whether the Host reports its activity. The batch has no report, as an
	 * agent imported from provider history: its status is unavailable. */
	readonly reported?: boolean;
}

const HOUR = 60;

const AGENTS: readonly SeededAgent[] = [
	{
		id: LEAD,
		title: "Lead the Catchtype batch",
		activity: "working",
		askedMinutesAgo: 2,
		reported: true,
	},
	{
		id: IOS_LEAD,
		title: "Lead the iOS pass",
		activity: "waiting",
		askedMinutesAgo: 9,
		reported: true,
	},
	...["Read iOS UI task brief", "Read iOS UX brief"].map((title, index) => ({
		id: `qa-picks-ios-${index}`,
		title,
		activity: "waiting" as const,
		askedMinutesAgo: 12 + index,
		manager: IOS_LEAD,
		reported: true,
	})),
	...[
		"Read signing brief",
		"Read Catchtype task brief",
		"Read engine grammar brief",
		"Follow grammar brief",
		"video",
		"biz",
		"android",
		"linux-3",
		"engine-2",
		"screen-check",
		"corpus",
		"hanyeong",
	].map((title, index) => ({
		id: `qa-picks-batch-${index}`,
		title,
		activity: "waiting" as const,
		askedMinutesAgo: (18 + 3 * index) * HOUR,
	})),
];
const BATCH = AGENTS.filter((entry) => entry.id.startsWith("qa-picks-batch-"));

const THEMES = ["light", "dark"] as const;

function check(condition: unknown, message: string): asserts condition {
	if (!condition) throw new Error(message);
}

const frame = () =>
	new Promise((done) =>
		requestAnimationFrame(() => requestAnimationFrame(done)),
	);

async function waitFor(
	message: string,
	ready: () => boolean,
	timeoutMs = 60_000,
) {
	const deadline = performance.now() + timeoutMs;
	while (!ready()) {
		check(performance.now() < deadline, message);
		await new Promise((done) => setTimeout(done, 50));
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
		if (!ready()) since = undefined;
		else if (since === undefined) since = now;
		else if (now - since >= 800) return;
		await new Promise((done) => setTimeout(done, 50));
	}
}

const sessionIdOf = (id: string) => `qa-picks-session-${id}`;

/** Each agent's last prompt, dated when the scene was first seeded. */
const askedAt = new Map<string, number>();
function sessionActivity(): Record<string, { text: string; at: number }> {
	return Object.fromEntries(
		AGENTS.map((entry) => {
			const at =
				askedAt.get(entry.id) ?? Date.now() - entry.askedMinutesAgo * 60_000;
			askedAt.set(entry.id, at);
			return [sessionIdOf(entry.id), { text: entry.title, at }];
		}),
	);
}

function seed(home: string) {
	const projects: Project[] = [
		{
			id: `qa-picks-${PROJECT}`,
			name: PROJECT,
			path: `${home}/projects/${PROJECT}`,
			kind: "local",
			isRepo: false,
		},
	];
	useStore.setState({
		projects,
		agents: AGENTS.map((entry) =>
			agentFixture({
				id: entry.id,
				name: entry.id,
				displayName: entry.title,
				provider: "claude",
				projectId: projects[0].id,
				worktreePath: projects[0].path,
				branch: entry.id,
				sessionId: sessionIdOf(entry.id),
				runtimeBinding: managedBindingFixture({
					sessionId: sessionIdOf(entry.id),
					workspaceId: "qa-picks",
					createIdempotencyKey: `qa-picks-create-${entry.id}`,
				}),
				...(entry.manager ? { runParent: { agentId: entry.manager } } : {}),
			}),
		),
		agentActivity: Object.fromEntries(
			AGENTS.map((entry) => [entry.id, entry.activity]),
		),
		sessionActivity: sessionActivity(),
	});
	useWorkViewStore.setState({ ...WORK_VIEW_DEFAULT, picks: NO_ROW_PICKS });
}

/** The Host streams the probe stands in for, one per reported session, open
 * for the whole run: a report counts only while a stream observes it. */
const hostStreams = new Map<string, SessionAgentRuntimeObservation>();

/** Publishes the Host's report for the agents it reports on, again whenever a
 * projection drops one, and says whether every one is in place. */
function seedHostStates(): boolean {
	const store = useStore.getState();
	let reported = true;
	for (const entry of AGENTS) {
		if (!entry.reported) continue;
		const sessionId = sessionIdOf(entry.id);
		const terminalEpoch = `qa-picks-terminal-${entry.id}`;
		const current = store.sessionAgentRuntimeState[sessionId];
		const observed = hasSessionAgentRuntimeObservation(
			current,
			store.sessionAgentRuntimeObservers[sessionId],
		);
		if (
			observed &&
			current?.lifecycle === "running" &&
			current.activity === entry.activity
		)
			continue;
		reported = false;
		let stream = hostStreams.get(sessionId);
		if (!stream) {
			stream = store.beginSessionAgentRuntimeObservation(sessionId);
			hostStreams.set(sessionId, stream);
		}
		// A report is taken only when it is newer than the one it replaces.
		const revision =
			current?.terminalEpoch === terminalEpoch
				? String(BigInt(current.revision) + 1n)
				: "1";
		stream.publish({
			terminalEpoch,
			revision,
			observedThroughOutputSeq: "0",
			source: "provider_event",
			lifecycle: "running",
			activity: entry.activity === "working" ? "working" : "waiting",
			attention: "none",
		});
	}
	return reported;
}

const seeded = () => {
	const state = useStore.getState();
	return (
		AGENTS.every((entry) =>
			state.agents.some((agent) => agent.id === entry.id),
		) &&
		AGENTS.every(
			(entry) => state.sessionActivity[sessionIdOf(entry.id)] !== undefined,
		)
	);
};

function listRow(key: string): HTMLElement {
	const row = document
		.querySelector('[data-slot="work-list"]')
		?.querySelector<HTMLElement>(`[data-agent-row-key="${CSS.escape(key)}"]`);
	check(row, `No row for ${key} in the Work list`);
	return row;
}

/** A click as a person makes it, with the modifiers held: a press, then
 * focus where a WebKit click puts it (the nearest element with a tabindex,
 * never a button), then the click. Dispatched events move no focus. */
function click(element: HTMLElement, modifiers: MouseEventInit = {}) {
	press(element, 0);
	const focusable = element.closest<HTMLElement>("[tabindex]");
	if (focusable) focusable.focus();
	else (document.activeElement as HTMLElement | null)?.blur();
	element.dispatchEvent(
		new MouseEvent("click", { bubbles: true, cancelable: true, ...modifiers }),
	);
}

/** The pointer press that starts a click: the app reads its input
 * modality from it. */
function press(element: HTMLElement, button: number) {
	element.dispatchEvent(
		new PointerEvent("pointerdown", {
			bubbles: true,
			cancelable: true,
			pointerType: "mouse",
			isPrimary: true,
			button,
		}),
	);
}

/** Esc pressed wherever focus is. */
function pressEscape() {
	(document.activeElement ?? document.body).dispatchEvent(
		new KeyboardEvent("keydown", {
			key: "Escape",
			code: "Escape",
			keyCode: 27,
			bubbles: true,
			cancelable: true,
		}),
	);
}

function rightClick(element: HTMLElement) {
	press(element, 2);
	const box = element.getBoundingClientRect();
	element.dispatchEvent(
		new MouseEvent("contextmenu", {
			bubbles: true,
			cancelable: true,
			button: 2,
			clientX: box.left + box.width * 0.6,
			clientY: box.top + box.height / 2,
		}),
	);
}

function idleSummary(): HTMLElement | undefined {
	return Array.from(
		document.querySelectorAll<HTMLElement>(
			'[data-slot="work-list"] details > summary',
		),
	).find((summary) =>
		summary.textContent?.trim().startsWith(`${t("work.list.idle")} ·`),
	);
}

function menuItem(name: string): HTMLElement | undefined {
	return Array.from(
		document.querySelectorAll<HTMLElement>('[role="menuitem"]'),
	).find((item) => item.textContent?.trim() === name);
}

/** Plain shells beside the agents, each running one titled command, so
 * Spaces lists their rows. A command prints no prompt, so no user or host
 * name reaches a capture. */
const SHELLS = ["api build", "web dev", "db migrate", "logs", "e2e"];
const shellPanels: string[] = [];

async function openShells() {
	const desktopId = useStore.getState().activeSpaceId;
	const dockview = getDockview(desktopId);
	check(dockview, "The active Space has no Dockview");
	for (const title of SHELLS) {
		const session = await createHmuxStandaloneTerminalOn(
			dockview,
			// Outside the disposable root, whose path a row would show.
			"/tmp",
			undefined,
			undefined,
			desktopId,
			{ commandLine: `printf '\\033]0;${title}\\007'; exec sleep 3600` },
		);
		shellPanels.push(session.panelId);
	}
}

/** The shells' Spaces rows in the order drawn. */
function shellRows(): HTMLElement[] {
	return Array.from(
		document.querySelectorAll<HTMLElement>("[data-space-key]"),
	).filter((row) => shellPanels.includes(row.dataset.spaceKey ?? ""));
}

/** What the list and an open menu show: the rows in order with how each
 * reads, and the menus' entries. */
function facts() {
	const list = document.querySelector('[data-slot="work-list"]');
	const rows = Array.from(
		list?.querySelectorAll<HTMLElement>("[data-agent-row-key]") ?? [],
	).map((row) => ({
		key: row.dataset.agentRowKey,
		folded: Boolean(row.closest("details:not([open])")),
		// 0 at its group's top level; a row under an open lead is deeper.
		level: workListLevel(row),
		picked: row.hasAttribute("data-picked"),
		run: row.dataset.picked,
		selected: row.getAttribute("aria-current") === "true",
		background: getComputedStyle(row).backgroundColor,
		managed: row.textContent?.includes(
			t("agents.row.manages", { n: BATCH.length }),
		),
	}));
	const menus = Array.from(
		document.querySelectorAll<HTMLElement>('[role="menu"]'),
	).map((menu) => ({
		label: menu.getAttribute("aria-labelledby")
			? document
					.getElementById(menu.getAttribute("aria-labelledby") ?? "")
					?.textContent?.trim()
			: undefined,
		entries: Array.from(
			menu.querySelectorAll<HTMLElement>(
				'[role="menuitem"], [role="menuitemradio"], [role="separator"]',
			),
		).map((entry) => ({
			role: entry.getAttribute("role"),
			text: entry.textContent?.trim(),
			disabled: entry.getAttribute("aria-disabled") === "true",
			checked: entry.getAttribute("aria-checked"),
		})),
	}));
	const state = useWorkViewStore.getState();
	const store = useStore.getState();
	return {
		spaces: shellRows().map((row) => ({
			key: row.dataset.spaceKey,
			run: row.dataset.spaceSelected,
		})),
		dark: document.documentElement.classList.contains("dark"),
		theme: store.uiPrefs?.theme,
		leadState: useAgentAttention.getState().displayStates[LEAD],
		leadReport: store.sessionAgentRuntimeState[sessionIdOf(LEAD)],
		selected: state.selected,
		picks: [...state.picks.keys],
		rows,
		menus,
		managerChoices: Object.fromEntries(
			useStore
				.getState()
				.agents.filter((agent) => agent.managerChoice)
				.map((agent) => [agent.id, agent.managerChoice]),
		),
	};
}

/** A fresh home raises the first-run tooling notice a minute in; the probe
 * closes it the way a person would, so it covers no capture. */
function dismissNotices() {
	const close = JSON.stringify(t("common.close"));
	for (const button of document.querySelectorAll<HTMLButtonElement>(
		`section > div > button[aria-label=${close}]`,
	)) {
		button.click();
	}
}

/** The client writes a marker once it has done its part: captured the
 * window, or run its commands. */
async function acknowledged(home: string, marker: string) {
	const deadline = performance.now() + 180_000;
	for (;;) {
		dismissNotices();
		try {
			await readFile(`${home}/work-view-picks-${marker}`);
			return;
		} catch {
			check(
				performance.now() < deadline,
				`The client did not acknowledge ${marker}`,
			);
			await new Promise((done) => setTimeout(done, 100));
		}
	}
}

const managerChoiceOf = (agentId: string) =>
	JSON.stringify(
		useStore.getState().agents.find((agent) => agent.id === agentId)
			?.managerChoice,
	);

async function run(report: (phase: string, facts?: object) => void) {
	const home = await homeDir();
	check(
		home.includes("/dure-work-view-picks.") && home.endsWith("/home"),
		"Work view picks QA escaped its disposable HOME",
	);
	await waitFor("The store did not hydrate", () =>
		useStore.persist.hasHydrated(),
	);
	await waitFor("The workspace did not mount", () =>
		Boolean(getDockview(useStore.getState().activeSpaceId)),
	);
	useWindowSidebarStore.setState({ open: true });
	useWindowSidebarStore.getState().setTab("work");
	report("ready");

	const show = async (phase: string, extra: object = {}) => {
		await frame();
		dismissNotices();
		report(phase, { ...facts(), ...extra });
		await acknowledged(home, `captured-${phase}`);
	};

	for (const theme of THEMES) {
		useWindowSidebarStore.getState().setTab("work");
		seed(home);
		useStore.getState().setUiPrefs({ theme });
		await durableAppStorage.flush();
		await settle(`The ${theme} scene did not settle`, () => {
			// The app applies its saved appearance shortly after start.
			if (useStore.getState().uiPrefs?.theme !== theme)
				useStore.getState().setUiPrefs({ theme });
			// The app's own projections may drop what the probe seeded.
			if (!seeded()) useStore.setState({ sessionActivity: sessionActivity() });
			return (
				seedHostStates() &&
				useAgentAttention.getState().displayStates[LEAD] === "working" &&
				seeded() &&
				Boolean(idleSummary()) &&
				document.documentElement.classList.contains("dark") ===
					(theme === "dark")
			);
		});
		useWorkViewStore.getState().select(LEAD);
		const summary = idleSummary();
		check(summary, "The batch did not rest under Idle");
		if (!(summary.parentElement as HTMLDetailsElement).open) summary.click();
		await waitFor("The Idle fold did not open", () =>
			Boolean(
				(idleSummary()?.parentElement as HTMLDetailsElement | null)?.open,
			),
		);
		await show(`none-${theme}`);

		// Two rows picked with Cmd-click; the lead stays selected.
		click(listRow(BATCH[2].id), { metaKey: true });
		click(listRow(BATCH[5].id), { metaKey: true });
		await show(`few-${theme}`);

		// Esc after mouse picks lets them go.
		pressEscape();
		await frame();
		const escapeCleared = useWorkViewStore.getState().picks.keys.size === 0;

		// The first row of the fold clicked, the last Shift-clicked: all of them.
		const fold = idleSummary()?.parentElement;
		check(fold, "The Idle fold closed");
		const order = Array.from(
			fold.querySelectorAll<HTMLElement>("[data-agent-row-key]"),
		);
		click(order[0]);
		click(order[order.length - 1], { shiftKey: true });
		await show(`many-${theme}`, { escapeCleared });

		// A picked row's menu names how many it moves; its submenu offers the leads.
		rightClick(order[Math.floor(order.length / 2)]);
		const under = t("agents.manager.moveManyUnder", { n: BATCH.length });
		await waitFor("The picked row's menu did not open", () =>
			Boolean(menuItem(under)),
		);
		click(menuItem(under) as HTMLElement);
		await waitFor(
			"The Move under submenu did not open",
			() => document.querySelectorAll('[role="menuitemradio"]').length > 0,
		);
		await show(`menu-${theme}`);

		const lead = Array.from(
			document.querySelectorAll<HTMLElement>('[role="menuitemradio"]'),
		).find((item) => item.textContent?.includes("Lead the Catchtype batch"));
		check(lead, "The lead is not offered");
		click(lead);
		await waitFor(
			"The menu did not close",
			() => !document.querySelector('[role="menu"]'),
		);
		await waitFor(
			"The batch did not move under the lead",
			() => !idleSummary() && !useWorkViewStore.getState().picks.keys.size,
		);
		await show(`moved-${theme}`);

		// Spaces picks the same way and draws adjacent picks as one surface.
		if (shellPanels.length === 0) await openShells();
		useWindowSidebarStore.getState().setTab("spaces");
		await waitFor(
			"The shells' Spaces rows did not render",
			() => shellRows().length === SHELLS.length,
		);
		const focus = (row: HTMLElement) => {
			const button = row.querySelector<HTMLElement>("button");
			check(button, `No button on ${row.dataset.spaceKey}`);
			return button;
		};
		const rows = shellRows();
		click(focus(rows[0]));
		click(focus(rows[2]), { shiftKey: true });
		click(focus(rows[4]), { metaKey: true });
		await waitFor("The shells were not picked", () =>
			Boolean(shellRows()[4]?.dataset.spaceSelected),
		);
		await show(`spaces-${theme}`);
		click(focus(shellRows()[0]));
	}

	// The client moves one agent of the batch back to the top level and two
	// under the iOS lead with `dure runs parent`, naming them by title.
	useWindowSidebarStore.getState().setTab("work");
	report("cli-ready");
	await acknowledged(home, "cli-sent");
	await waitFor(
		"The moves dure runs parent made did not reach the Agent records",
		() =>
			managerChoiceOf(BATCH[10].id) === JSON.stringify({ topLevel: true }) &&
			[BATCH[4], BATCH[5]].every(
				(entry) =>
					managerChoiceOf(entry.id) === JSON.stringify({ agentId: IOS_LEAD }),
			),
	);
	await show("cli");
	for (const stream of hostStreams.values()) stream.dispose();
	report("done");
}

export async function runWorkViewPicksProbe() {
	const proof = new URLSearchParams(location.search).get("qaWorkViewPicks");
	if (!import.meta.env.DEV || !proof) return;
	const report = (phase: string, facts: object = {}) =>
		qaLog(`work-view-picks-${phase}`, { proof, ...facts });
	try {
		report("started");
		await run(report);
	} catch (error) {
		report("failed", {
			error: error instanceof Error ? error.message : String(error),
			facts: facts(),
		});
	}
}
