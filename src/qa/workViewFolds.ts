import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { t } from "@/lib/i18n";
import { homeDir, readFile } from "@/lib/ipc";
import { openWorkColumnsForQa } from "@/lib/qa/openWorkColumnsForQa";
import { qaLog } from "@/lib/qa/qaLog";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { getDockview } from "@/lib/workspace/dock/dockRegistry";
import { workListLevel } from "@/lib/work/workListFocus";
import { WORK_VIEW_DEFAULT } from "@/lib/work/workViewState";
import { useWorkViewStore } from "@/lib/work/workViewStore";
import { durableAppStorage, useStore } from "@/store";
import {
	agentFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";
import type { Agent, AgentActivity, Project } from "@/types";

/** Inside the real App in WKWebView: agents bound to sessions the disposable
 * discovery root never had meet the real main-window observer, which asks
 * the real census for a fresh look. With a published generation their exit
 * is proven, and they fold into Ended; without one (an agent imported from
 * provider history) the not-found proves nothing and they read Status
 * unavailable, as on the founder's machine, dated by their transcripts. Live
 * agents carry a presentation lifecycle with no Host binding, and a prompt
 * time when they were asked something; one is starting, so its state stays
 * unknown. Folds are opened by clicking their summaries, as a person does. */

type Seat = "live" | "ended" | "starting" | "unavailable";

interface SeededAgent {
	readonly id: string;
	readonly title: string;
	readonly project: string;
	readonly seat: Seat;
	readonly activity?: AgentActivity;
	/** When it was last asked something, in minutes before the scene; for an
	 * imported agent, its transcript's last time. */
	readonly askedMinutesAgo?: number;
	readonly manager?: string;
	readonly provider?: Agent["provider"];
}

/** A fold a scene opens: its project and the start of its label. */
interface OpenFold {
	readonly project: string;
	readonly labelKey: string;
}

interface Scene {
	readonly name: "empty" | "few" | "many" | "catchtype" | "catchtype-idle";
	readonly projects: readonly string[];
	readonly agents: readonly SeededAgent[];
	readonly open?: readonly OpenFold[];
}

const live = (
	id: string,
	title: string,
	project: string,
	activity: AgentActivity,
	extra: Partial<SeededAgent> = {},
): SeededAgent => ({ id, title, project, seat: "live", activity, ...extra });
const ended = (
	id: string,
	title: string,
	project: string,
	extra: Partial<SeededAgent> = {},
): SeededAgent => ({ id, title, project, seat: "ended", ...extra });
const unavailable = (
	id: string,
	title: string,
	project: string,
	extra: Partial<SeededAgent> = {},
): SeededAgent => ({ id, title, project, seat: "unavailable", ...extra });

const HOUR = 60;

/** The founder's catchtype project on 2026-11-29: one working lead, agents
 * imported from provider history that read Status unavailable, their
 * transcripts hours to days old, a resting agent asked nothing for 16 hours,
 * and agents whose sessions are gone. */
const CATCHTYPE: readonly SeededAgent[] = [
	live("ct-lead", "Lead the Catchtype batch", "catchtype", "working", {
		provider: "claude",
		askedMinutesAgo: 2,
	}),
	...[
		"Read signing brief",
		"Read Catchtype task brief",
		"Read engine grammar brief",
		"Follow grammar brief",
	].map((title, index) =>
		unavailable(`ct-brief-${index}`, title, "catchtype", {
			askedMinutesAgo: (30 + 6 * index) * HOUR,
		}),
	),
	...["video", "biz", "android", "linux-3", "engine-2", "screen-check", "corpus", "hanyeong"].map(
		(title, index) =>
			unavailable(`ct-${title}`, title, "catchtype", {
				provider: "claude",
				askedMinutesAgo: (18 + 3 * index) * HOUR,
			}),
	),
	live("ct-resting", "hanyeong", "catchtype", "waiting", {
		provider: "claude",
		askedMinutesAgo: 16 * HOUR,
	}),
	...["Read iOS UI task brief", "Read iOS UX brief", "engine-loop", "dataset"].map(
		(title, index) => ended(`ct-ended-${index}`, title, "catchtype"),
	),
];

const SCENES: readonly Scene[] = [
	{ name: "empty", projects: [], agents: [] },
	{
		name: "few",
		projects: ["dure", "api"],
		agents: [
			live("few-lead", "Ship the Work view", "dure", "working", {
				provider: "claude",
				askedMinutesAgo: 1,
			}),
			live("few-review", "Review the fold copy", "dure", "waiting", {
				askedMinutesAgo: 3 * HOUR,
			}),
			ended("few-notes", "Write release notes", "dure"),
			live("few-login", "Fix the login redirect", "api", "waiting", {
				askedMinutesAgo: 10,
			}),
			ended("few-migrate", "Migrate the sessions table", "api", {
				provider: "claude",
			}),
		],
	},
	{
		name: "many",
		projects: ["dure", "api", "docs", "website"],
		open: [{ project: "dure", labelKey: "work.list.idle" }],
		agents: [
			live("many-lead", "Lead the Work view batch", "dure", "working", {
				provider: "claude",
				askedMinutesAgo: 3,
			}),
			live("many-search", "Add search to the Work list", "dure", "working", {
				manager: "many-lead",
				askedMinutesAgo: 5,
			}),
			ended("many-fold", "Fold ended agents per project", "dure", {
				manager: "many-lead",
			}),
			live("many-tokens", "Audit the design tokens", "dure", "waiting", {
				provider: "claude",
				askedMinutesAgo: 2 * HOUR,
			}),
			live("many-motion", "Still the reduced-motion marks", "dure", "waiting", {
				askedMinutesAgo: 26 * HOUR,
			}),
			unavailable("many-import", "Read the Windows brief", "dure", {
				askedMinutesAgo: 40 * HOUR,
			}),
			ended("many-gc", "Explain the session GC", "dure", { provider: "claude" }),
			ended("many-zstd", "Read compressed rollouts", "dure"),
			{
				id: "many-starting",
				title: "Profile the attach path",
				project: "dure",
				seat: "starting",
			},
			live("many-rate", "Rate-limit the public endpoints", "api", "waiting", {
				provider: "claude",
				askedMinutesAgo: 20,
			}),
			ended("many-audit", "Audit the token refresh", "api"),
			ended("many-schema", "Generate the client schema", "api", {
				provider: "claude",
			}),
			ended("many-guide", "Rewrite the install guide", "docs"),
			ended("many-lead-docs", "Restructure the reference", "docs", {
				provider: "claude",
			}),
			ended("many-ref-1", "Document the CLI flags", "docs", {
				manager: "many-lead-docs",
			}),
			live("many-hero", "Tune the homepage hero", "website", "waiting", {
				provider: "claude",
				askedMinutesAgo: 4 * HOUR,
			}),
		],
	},
	{ name: "catchtype", projects: ["catchtype"], agents: CATCHTYPE },
	{
		name: "catchtype-idle",
		projects: ["catchtype"],
		agents: CATCHTYPE,
		open: [{ project: "catchtype", labelKey: "work.list.idle" }],
	},
];

const THEMES = ["light", "dark"] as const;

function check(condition: unknown, message: string): asserts condition {
	if (!condition) throw new Error(message);
}

async function waitFor(message: string, ready: () => boolean, timeoutMs = 60_000) {
	const deadline = performance.now() + timeoutMs;
	while (!ready()) {
		check(performance.now() < deadline, message);
		await new Promise((done) => setTimeout(done, 50));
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
		if (!ready()) since = undefined;
		else if (since === undefined) since = now;
		else if (now - since >= 800) return;
		await new Promise((done) => setTimeout(done, 50));
	}
}

function projectId(name: string): string {
	return `qa-work-${name}`;
}

function sessionIdOf(entry: SeededAgent): string {
	return `qa-work-session-${entry.id}`;
}

function binding(entry: SeededAgent): Pick<Agent, "runtimeBinding"> {
	if (entry.seat === "live") return {};
	return {
		// A Host binding to a session this discovery root never had. Only a
		// published generation lets the Host's not-found prove an exit; an
		// imported agent has none.
		runtimeBinding: managedBindingFixture({
			sessionId: sessionIdOf(entry),
			workspaceId: "qa-work-workspace",
			createIdempotencyKey: `qa-work-create-${entry.id}`,
			...(entry.seat !== "unavailable"
				? {
						stopFence: stopFenceFixture({
							terminalEpoch: `qa-work-terminal-${entry.id}`,
						}),
					}
				: {}),
		}),
	};
}

function seed(scene: Scene, home: string) {
	const projects: Project[] = scene.projects.map((name) => ({
		id: projectId(name),
		name,
		path: `${home}/projects/${name}`,
		kind: "local",
		isRepo: false,
	}));
	const agents = scene.agents.map((entry) => {
		const manager = scene.agents.find((other) => other.id === entry.manager);
		return agentFixture({
			id: entry.id,
			name: entry.id,
			displayName: entry.title,
			provider: entry.provider ?? "codex",
			projectId: projectId(entry.project),
			worktreePath: `${home}/projects/${entry.project}`,
			branch: entry.id,
			sessionId: sessionIdOf(entry),
			...binding(entry),
			...(manager ? { runParent: { agentId: manager.id } } : {}),
		});
	});
	const agentActivity: Record<string, AgentActivity> = {};
	for (const entry of scene.agents) {
		if (entry.activity) agentActivity[entry.id] = entry.activity;
		// A spawn this window recorded: the Host's not-found cannot prove an exit.
		if (entry.seat === "starting") agentActivity[entry.id] = "connecting";
	}
	useStore.setState({
		projects,
		agents,
		agentActivity,
		sessionActivity: sessionActivity(scene),
	});
	useWorkViewStore.setState(WORK_VIEW_DEFAULT);
}

/** Each agent's last prompt, dated when the scene was first seeded. */
const askedAt = new Map<string, number>();
function sessionActivity(scene: Scene): Record<string, { text: string; at: number }> {
	const activity: Record<string, { text: string; at: number }> = {};
	for (const entry of scene.agents) {
		if (entry.askedMinutesAgo === undefined) continue;
		const at =
			askedAt.get(entry.id) ?? Date.now() - entry.askedMinutesAgo * 60_000;
		askedAt.set(entry.id, at);
		activity[sessionIdOf(entry)] = { text: entry.title, at };
	}
	return activity;
}

function expectedState(entry: SeededAgent): AgentDisplayState {
	if (entry.seat === "ended") return "exited";
	if (entry.seat === "starting" || entry.seat === "unavailable") return "unknown";
	return entry.activity as AgentDisplayState;
}

function foldSummary(fold: OpenFold): HTMLElement | undefined {
	const list = document.querySelector('[data-slot="work-list"]');
	return Array.from(list?.querySelectorAll("section") ?? [])
		.filter((section) => section.querySelector("h3")?.textContent?.trim() === fold.project)
		.flatMap((section) => Array.from(section.querySelectorAll<HTMLElement>("details > summary")))
		.find((summary) => summary.textContent?.trim().startsWith(`${t(fold.labelKey)} ·`));
}

function facts() {
	const list = document.querySelector('[data-slot="work-list"]');
	// A group's own folds, at its top level; a lead folds its idle and ended
	// agents under its row too.
	const folds = Array.from(list?.querySelectorAll("details") ?? [])
		.filter((fold) => workListLevel(fold) === 0)
		.map((fold) => ({
			label: fold.querySelector("summary")?.textContent?.trim() ?? "",
			open: fold.open,
			section: fold
				.closest("section")
				?.querySelector("h3")
				?.textContent?.trim(),
			rows: Array.from(
				fold.querySelectorAll<HTMLElement>("[data-agent-row-key]"),
			).map((row) => row.dataset.agentRowKey),
		}));
	const rows = Array.from(
		list?.querySelectorAll<HTMLElement>("[data-agent-row-key]") ?? [],
	).map((row) => ({
		key: row.dataset.agentRowKey,
		folded: Boolean(row.closest("details")),
		level: workListLevel(row),
		visible: row.getClientRects().length > 0,
	}));
	return {
		dark: document.documentElement.classList.contains("dark"),
		empty: list?.textContent?.includes(t("work.list.empty")) ?? false,
		folds,
		rows,
		displayStates: useAgentAttention.getState().displayStates,
		agentActivity: useStore.getState().agentActivity,
	};
}

async function run(report: (phase: string, facts?: object) => void) {
	const home = await homeDir();
	check(
		home.includes("/dure-work-view-folds.") && home.endsWith("/home"),
		"Work view QA escaped its disposable HOME",
	);
	await waitFor("The store did not hydrate", () => useStore.persist.hasHydrated());
	await waitFor("The workspace did not mount", () =>
		Boolean(getDockview(useStore.getState().activeSpaceId)),
	);
	useWindowSidebarStore.setState({ open: true });
	openWorkColumnsForQa();
	report("ready");

	for (const scene of SCENES) {
		seed(scene, home);
		await durableAppStorage.flush();
		const seeded = () => {
			const state = useStore.getState();
			const states = useAgentAttention.getState().displayStates;
			return (
				state.agents.length === scene.agents.length &&
				scene.agents.every(
					(entry) =>
						states[entry.id] === expectedState(entry) &&
						(entry.askedMinutesAgo === undefined ||
							state.sessionActivity[sessionIdOf(entry)] !== undefined),
				)
			);
		};
		await settle(`The ${scene.name} scene did not settle`, () => {
			// The app's own projections may drop what the probe seeded.
			if (!seeded()) useStore.setState({ sessionActivity: sessionActivity(scene) });
			return seeded();
		});
		for (const fold of scene.open ?? []) {
			const summary = foldSummary(fold);
			if (summary && !(summary.parentElement as HTMLDetailsElement).open) summary.click();
		}
		for (const theme of THEMES) {
			useStore.getState().setUiPrefs({ theme });
			await durableAppStorage.flush();
			await settle(
				`The ${theme} theme did not hold`,
				() =>
					seeded() &&
					document.documentElement.classList.contains("dark") ===
						(theme === "dark"),
			);
			const phase = `${scene.name}-${theme}`;
			report(phase, facts());
			await waitForFile(
				`${home}/captured-${phase}`,
				`The ${phase} capture was not acknowledged`,
			);
		}
	}
	report("done");
}

/** The client writes a marker once it has captured the window. */
async function waitForFile(path: string, message: string, timeoutMs = 180_000) {
	const deadline = performance.now() + timeoutMs;
	for (;;) {
		try {
			await readFile(path);
			return;
		} catch {
			check(performance.now() < deadline, message);
			await new Promise((done) => setTimeout(done, 100));
		}
	}
}

export async function runWorkViewFoldsProbe() {
	const proof = new URLSearchParams(location.search).get("qaWorkViewFolds");
	if (!import.meta.env.DEV || !proof) return;
	const report = (phase: string, facts: object = {}) =>
		qaLog(`work-view-folds-${phase}`, { proof, ...facts });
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
