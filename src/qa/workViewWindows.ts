import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { t } from "@/lib/i18n";
import { homeDir, type HmuxAgentRuntimeState } from "@/lib/ipc";
import { readFile } from "@/lib/ipc/files";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { openWorkForQa } from "@/lib/qa/openWorkForQa";
import { qaLog } from "@/lib/qa/qaLog";
import { hasSessionAgentRuntimeObservation } from "@/lib/sessions/runtime/sessionRuntimeStoreSlice";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { agentKey } from "@/lib/work/conversationList";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { isMainWindow } from "@/lib/workspace/window/windows";
import { durableAppStorage, useStore } from "@/store";
import type { Agent } from "@/types";

/** What work-view-windows-home-setup.mjs wrote. */
interface Fixture {
	agents: Agent[];
	live: string;
	ended: string[];
	liveState: HmuxAgentRuntimeState;
	lines: Record<string, string>;
}

const PHASES = [
	"ended-light",
	"ended-dark",
	"live-light",
	"live-dark",
] as const;

function check(condition: unknown, message: string): asserts condition {
	if (!condition) throw new Error(message);
}

async function waitFor(
	message: string,
	ready: () => boolean,
	timeoutMs = 60_000,
	describe: () => object = () => ({}),
) {
	const deadline = performance.now() + timeoutMs;
	while (!ready()) {
		if (performance.now() >= deadline) {
			throw new Error(`${message}: ${JSON.stringify(describe())}`);
		}
		dismissNotices();
		await new Promise((done) => setTimeout(done, 50));
	}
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

async function marker(home: string, name: string, timeoutMs = 180_000) {
	const deadline = performance.now() + timeoutMs;
	for (;;) {
		dismissNotices();
		try {
			await readFile(`${home}/work-view-windows-${name}`);
			return;
		} catch {
			check(performance.now() < deadline, `No ${name} marker`);
			await new Promise((done) => setTimeout(done, 100));
		}
	}
}

async function fixture(): Promise<{ home: string; fixture: Fixture }> {
	const home = await homeDir();
	check(
		home.includes("/dure-work-view-windows.") && home.endsWith("/home"),
		"Work view windows QA escaped its disposable HOME",
	);
	const content = (await readFile(`${home}/work-view-windows-fixture.json`))
		.content;
	await waitFor("The store did not hydrate", () =>
		useStore.persist.hasHydrated(),
	);
	return { home, fixture: JSON.parse(content) as Fixture };
}

function displayStates(agents: readonly Agent[]) {
	const states = useAgentAttention.getState().displayStates;
	return Object.fromEntries(agents.map(({ id }) => [id, states[id] ?? null]));
}

/** The main window: the agents, and the observation its semantic stream
 * would hold for the live one. The ended ones meet the real observer, whose
 * not-found the real census confirms. */
async function runMain(report: (phase: string, facts?: object) => void) {
	const { fixture: seeded } = await fixture();
	const live = seeded.agents.find(({ id }) => id === seeded.live);
	check(live, "The fixture has no live agent");
	// Held before the agent exists, so the observer's first not-found already
	// meets a live observation and retries instead of recording an exit.
	let observation = useStore
		.getState()
		.beginSessionAgentRuntimeObservation(live.sessionId);
	observation.publish(seeded.liveState);
	useStore.setState((state) => ({
		agents: [
			...state.agents.filter(
				(agent) => !seeded.agents.some(({ id }) => id === agent.id),
			),
			...seeded.agents,
		],
	}));
	await durableAppStorage.flush();
	const observed = () =>
		hasSessionAgentRuntimeObservation(
			useStore.getState().sessionAgentRuntimeState[live.sessionId],
			useStore.getState().sessionAgentRuntimeObservers[live.sessionId],
		) === true;
	await waitFor(
		"The main window did not read its agents",
		() => {
			if (!observed()) {
				observation.dispose();
				observation = useStore
					.getState()
					.beginSessionAgentRuntimeObservation(live.sessionId);
				observation.publish(seeded.liveState);
			}
			const states = displayStates(seeded.agents);
			return (
				states[seeded.live] === "working" &&
				seeded.ended.every((id) => states[id] === "exited")
			);
		},
		180_000,
		() => displayStates(seeded.agents),
	);
	report("main-ready", { displayStates: displayStates(seeded.agents) });
}

function column(agentId: string): HTMLElement | null {
	return document.querySelector<HTMLElement>(
		`[data-work-agent="${CSS.escape(agentId)}"]`,
	);
}

function conversationText(agentId: string): string {
	return (
		column(agentId)?.querySelector('[data-slot="work-conversation"]')
			?.textContent ?? ""
	);
}

/** What the desktop window shows for `agentId`: its state, the detail's
 * conversation or the empty state in its place, and the state labels of the
 * rows in the Work list. */
function detailFacts(seeded: Fixture, agentId: string) {
	const text = column(agentId)?.textContent ?? "";
	return {
		dark: document.documentElement.classList.contains("dark"),
		displayStates: displayStates(seeded.agents),
		agentActivity: useStore.getState().agentActivity,
		observed: Object.fromEntries(
			seeded.agents.map(({ id, sessionId }) => [
				id,
				hasSessionAgentRuntimeObservation(
					useStore.getState().sessionAgentRuntimeState[sessionId],
					useStore.getState().sessionAgentRuntimeObservers[sessionId],
				) ?? null,
			]),
		),
		conversationShown: conversationText(agentId).includes(
			seeded.lines[agentId] ?? "\u0000",
		),
		// Before the observer handoff, the detail had only its fallback.
		noConversation: Boolean(column(agentId)?.querySelector(
			'[data-slot="work-terminal"], [data-slot="work-no-conversation"]',
		)),
		statusUnavailable: text.includes(t("agents.status.unknown")),
	};
}

async function holdTheme(theme: "light" | "dark") {
	let steady = 0;
	await waitFor(`The ${theme} theme did not hold`, () => {
		if (useStore.getState().uiPrefs?.theme !== theme) {
			useStore.getState().setUiPrefs({ theme });
		}
		const shown =
			document.documentElement.classList.contains("dark") ===
			(theme === "dark");
		steady = shown ? steady + 1 : 0;
		return steady >= 10;
	});
}

/** Two frames, so a change has painted before it is captured. */
const painted = () =>
	new Promise((done) =>
		requestAnimationFrame(() => requestAnimationFrame(done)),
	);

/** The desktop window: it observes nothing itself. After the change it reads
 * the main window's facts and shows both conversations; before it, it reads
 * Status unavailable and shows the empty state. */
async function runDesktop(
	report: (phase: string, facts?: object) => void,
	before: boolean,
) {
	const { home, fixture: seeded } = await fixture();
	await waitFor(
		"The desktop window did not receive the agents",
		() =>
			seeded.agents.every(({ id }) =>
				useStore.getState().agents.some((agent) => agent.id === id),
			),
		180_000,
	);
	useWindowSidebarStore.setState({ open: true });
	openWorkForQa();
	report("desktop-ready");
	await marker(home, "main-ready");
	const read = (agentId: string) => {
		const facts = detailFacts(seeded, agentId);
		return before
			? facts.noConversation
			: facts.conversationShown &&
					facts.displayStates[seeded.live] === "working" &&
					seeded.ended.every((id) => facts.displayStates[id] === "exited");
	};
	for (const phase of PHASES) {
		const agentId = phase.startsWith("live") ? seeded.live : seeded.ended[0];
		check(agentId, "The fixture has no ended agent");
		useWorkConversationStore
			.getState()
			.select(agentKey(LOCAL_BACKEND_PROFILE, agentId));
		await holdTheme(phase.endsWith("dark") ? "dark" : "light");
		await waitFor(
			`The ${phase} detail did not settle`,
			() => read(agentId),
			120_000,
			() => detailFacts(seeded, agentId),
		);
		// Before the change, nothing should arrive later either: wait past the
		// main window's repeats before the capture.
		if (before) await new Promise((done) => setTimeout(done, 12_000));
		dismissNotices();
		await painted();
		report(phase, detailFacts(seeded, agentId));
		await marker(home, `captured-${phase}`);
	}
	report("done");
}

export async function runWorkViewWindowsProbe() {
	const params = new URLSearchParams(location.search);
	const proof = params.get("qaWorkViewWindows");
	if (!import.meta.env.DEV || !proof) return;
	const before = params.get("stage") === "before";
	const report = (phase: string, facts: object = {}) =>
		qaLog(`work-view-windows-${phase}`, { proof, ...facts });
	try {
		report(isMainWindow() ? "main-started" : "desktop-started");
		if (isMainWindow()) await runMain(report);
		else await runDesktop(report, before);
	} catch (error) {
		report("failed", {
			window: isMainWindow() ? "main" : "desktop",
			error: error instanceof Error ? error.message : String(error),
		});
	}
}
