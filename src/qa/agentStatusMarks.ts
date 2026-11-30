import type { SignedOutSwitch } from "@/lib/agents/accountRecoveryContract";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { t } from "@/lib/i18n";
import { homeDir } from "@/lib/ipc";
import { readFile } from "@/lib/ipc/files";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { qaLog } from "@/lib/qa/qaLog";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { useWorkViewStore } from "@/lib/work/workViewStore";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** A lead and the agents it manages, one per display state the status mark
 * draws, the working ones several so a Space reads like a busy one; and a
 * second lead whose whole team is at work, so its summary shows work. */
const LEAD = "qa-status-lead";
/** An agent whose account's sign-in expired; its Work detail shows the way out. */
const SIGNED_OUT = "qa-status-signed-out";
/** Workers on one login whose sign-in expired, which account recovery is
 * moving to another account: nobody is called for them. */
const MOVING = ["qa-status-moving-api", "qa-status-moving-web", "qa-status-moving-docs"];
const TEAM_LEAD = "qa-status-team";
const AGENTS: [
	id: string,
	title: string,
	state: AgentDisplayState,
	manager?: string,
][] = [
	[LEAD, "Lead: release 0.3 checks", "working"],
	["qa-status-auth", "Fix the auth token refresh", "working", LEAD],
	["qa-status-index", "Search index rebuild", "working", LEAD],
	["qa-status-queue", "Migrate orders to the new queue", "working", LEAD],
	["qa-status-approval", "Payments webhook retries", "blocked", LEAD],
	["qa-status-input", "Docs for the CLI", "input", LEAD],
	["qa-status-error", "Inventory sync", "error", LEAD],
	["qa-status-done", "Update the changelog", "waiting", LEAD],
	["qa-status-idle", "Analytics events", "waiting", LEAD],
	["qa-status-starting", "Mobile push registration", "connecting", LEAD],
	["qa-status-exited", "Rate limiter", "exited", LEAD],
	[SIGNED_OUT, "Reconcile versions through v0.2.73", "signedOut", LEAD],
	[MOVING[0], "API client retries", "signedOut", LEAD],
	[MOVING[1], "Web settings page", "signedOut", LEAD],
	[MOVING[2], "Docs search", "signedOut", LEAD],
	[TEAM_LEAD, "Lead: migrate the queue", "waiting"],
	["qa-status-team-orders", "Move the orders consumer", "working", TEAM_LEAD],
	["qa-status-team-emails", "Move the emails consumer", "working", TEAM_LEAD],
	["qa-status-team-billing", "Move the billing consumer", "working", TEAM_LEAD],
];

/** The Host triple each state resolves from (resolveAgentState). */
const HOST: Record<
	Exclude<AgentDisplayState, "unknown">,
	Pick<HmuxAgentRuntimeState, "lifecycle" | "activity" | "attention" | "startupGate">
> = {
	working: { lifecycle: "running", activity: "working", attention: "none" },
	waiting: { lifecycle: "running", activity: "waiting", attention: "none" },
	input: { lifecycle: "running", activity: "waiting", attention: "input_required" },
	blocked: {
		lifecycle: "running",
		activity: "waiting",
		attention: "approval_required",
	},
	signedOut: {
		lifecycle: "running",
		activity: "waiting",
		attention: "input_required",
		startupGate: "login",
	},
	error: { lifecycle: "running", activity: "waiting", attention: "error" },
	connecting: { lifecycle: "starting", activity: "waiting", attention: "none" },
	exited: { lifecycle: "exited", activity: "waiting", attention: "none" },
};

function check(condition: unknown, message: string): asserts condition {
	if (!condition) throw new Error(message);
}

async function waitFor(message: string, ready: () => boolean, timeoutMs = 30_000) {
	const deadline = performance.now() + timeoutMs;
	while (!ready()) {
		check(performance.now() < deadline, message);
		await new Promise((done) => setTimeout(done, 50));
	}
}

function agent(
	id: string,
	title: string,
	index: number,
	manager: string | undefined,
): Agent {
	return {
		id,
		name: id,
		displayName: title,
		provider: index % 2 ? "claude" : "codex",
		projectId: "qa-project",
		worktreePath: `/qa/work/${id}`,
		branch: id,
		sessionId: `qa-session-${id}`,
		sessionKind: "pty",
		...(manager ? { runParent: { agentId: manager } } : {}),
	} as Agent;
}

/** What the agents' backend recovery reports: its attempts are moving the
 * MOVING agents' sign-outs in their terminals, each having taken the episode
 * its Host shows, so they read as moving however long the probe runs. The
 * window's recovery runtime publishes the disposable backend's own facts
 * over it, so the probe writes it again whenever they replace it. */
function seedRecovery(): boolean {
	const attention = useAgentAttention.getState();
	if (MOVING.every((id) => attention.signedOutSwitches[id])) return true;
	const signedOutSwitches: Record<string, SignedOutSwitch> = {};
	for (const agentId of MOVING) {
		signedOutSwitches[agentId] = {
			agentId,
			terminalEpoch: `qa-terminal-${agentId}`,
			movingAttentionId: `qa-attention-${agentId}`,
		};
	}
	attention.setRecoveryFacts({
		waits: attention.recoveryWaits,
		signedOutSwitches,
		unknown: {},
	});
	return false;
}

/** Writes each agent's Host state and reports whether all of them read as
 * the state they stand for. */
function seedStates(): boolean {
	const store = useStore.getState();
	const shown = store.agents;
	for (const [id, , state] of AGENTS) {
		const sessionId = `qa-session-${id}`;
		const host = HOST[state as keyof typeof HOST];
		const current = store.sessionAgentRuntimeState[sessionId];
		if (
			current?.lifecycle === host.lifecycle &&
			current.activity === host.activity &&
			current.attention === host.attention &&
			current.startupGate === host.startupGate
		)
			continue;
		store.setSessionAgentRuntimeState(sessionId, {
			terminalEpoch: `qa-terminal-${id}`,
			revision: "1",
			observedThroughOutputSeq: "0",
			source: "provider_event",
			...(host.attention === "none" ? {} : { attentionId: `qa-attention-${id}` }),
			...host,
		});
	}
	return seedRecovery() && AGENTS.every(([id]) => shown.some((entry) => entry.id === id));
}

/** What the selected agent's Work detail says above its conversation: its
 * row's words and the actions it offers. */
function detail(agentId: string) {
	const title = AGENTS.find(([id]) => id === agentId)?.[1];
	const section = title
		? document.querySelector(`section[aria-label=${JSON.stringify(title)}]`)
		: null;
	const header = section?.querySelector("header");
	return {
		text: header?.textContent?.replace(/\s+/g, " ").trim() ?? null,
		actions: Array.from(header?.querySelectorAll("button") ?? [], (button) =>
			(button.getAttribute("aria-label") ?? button.getAttribute("title") ?? button.textContent ?? "").trim(),
		),
		// The quiet line in the composer's place, while it is signed out.
		held:
			section
				?.querySelector('[data-slot="work-signed-out"]')
				?.textContent?.trim() ?? null,
		heldExpected: t("agents.status.signedOutGuidance"),
		accountLabel: t("common.paneAccount"),
	};
}

/** A list row on screen, by its agent: the row, not the detail's card. */
function listRow(agentId: string) {
	return document.querySelector<HTMLElement>(
		`[data-agent-row-key=${JSON.stringify(agentId)}]:not([data-variant="card"])`,
	);
}

/** What each agent's list row says, by agent. */
function rowWords(agentIds: readonly string[]) {
	return Object.fromEntries(
		agentIds.map((id) => [
			id,
			listRow(id)?.textContent?.replace(/\s+/g, " ").trim() ?? null,
		]),
	);
}

/** Every mark on screen: its row, the state it stands for, and how it is
 * drawn — the colour, and whether its ring breathes. */
function marks() {
	return Array.from(
		document.querySelectorAll<HTMLElement>(".agent-status-dot[data-agent-tone]"),
		(dot) => {
			const style = getComputedStyle(dot);
			const ring = getComputedStyle(dot, "::after");
			return {
				label: dot.getAttribute("aria-label"),
				// A summary's mark: still, and named by the words beside it.
				summary: dot.getAttribute("aria-hidden") === "true",
				breathDelay: dot.style.getPropertyValue("--agent-status-breath-delay"),
				row:
					dot.closest("[data-agent-row-key]")?.getAttribute("data-agent-row-key") ??
					null,
				tone: dot.dataset.agentTone,
				fill: dot.dataset.agentFill,
				motion: dot.dataset.agentMotion,
				background: style.backgroundColor,
				border: style.borderTopColor,
				ring: ring.animationName,
				ringState: ring.animationPlayState,
				pulse: style.animationName,
			};
		},
	);
}

function tokens() {
	const style = getComputedStyle(document.documentElement);
	return Object.fromEntries(
		[
			"--status-run",
			"--status-blocked",
			"--status-error",
			"--muted-foreground",
			"--agent-status-rest",
		].map(
			(name) => [name, style.getPropertyValue(name).trim()],
		),
	);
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

async function captured(home: string, phase: string) {
	const deadline = performance.now() + 180_000;
	for (;;) {
		dismissNotices();
		try {
			await readFile(`${home}/agent-status-captured-${phase}`);
			return;
		} catch {
			check(performance.now() < deadline, `The client did not capture ${phase}`);
			await new Promise((done) => setTimeout(done, 100));
		}
	}
}

/** Inside the real App in WKWebView: a lead and the agents it manages in
 * every display state, in the Work view's list and detail, in light and dark
 * stills and in frames of the working dots' breath. */
async function run(report: (phase: string, facts?: object) => void) {
	const home = await homeDir();
	check(
		home.includes("/dure-agent-status-marks.") && home.endsWith("/home"),
		"Agent status QA escaped its disposable HOME",
	);
	await waitFor("The agent registry did not hydrate", () =>
		useStore.persist.hasHydrated(),
	);
	// The seeded attention is the probe's, not the person's: no desktop
	// notification or Dock badge leaves the disposable app.
	useStore.setState((state) => ({
		notifyPrefs: { ...state.notifyPrefs, enabled: false, appIconBadge: false },
		agents: [
			...state.agents.filter((entry) => !AGENTS.some(([id]) => id === entry.id)),
			...AGENTS.map(([id, title, , manager], index) =>
				agent(id, title, index, manager),
			),
		],
	}));
	const keepRecovery = useAgentAttention.subscribe(() => seedRecovery());
	// Every agent on screen at once: the list expanded under its lead.
	useWorkViewStore.getState().setDepth("all");
	useWorkViewStore.getState().setManagedOpen(true);

	const phases: [string, "light" | "dark", string][] = [
		["work-light", "light", LEAD],
		["work-dark", "dark", LEAD],
		["team-light", "light", TEAM_LEAD],
		["team-dark", "dark", TEAM_LEAD],
		["motion-dark", "dark", LEAD],
		["motion-light", "light", LEAD],
		["signed-out-light", "light", SIGNED_OUT],
		["signed-out-dark", "dark", SIGNED_OUT],
		["recovery-moving-light", "light", MOVING[0]],
		["recovery-moving-dark", "dark", MOVING[0]],
	];
	useWindowSidebarStore.getState().setTab("work");
	for (const [phase, theme, selected] of phases) {
		useWorkViewStore.getState().select(selected);
		// The states and the theme hold for half a second: the app may still
		// apply its saved appearance, or a projection may write over a seed.
		let steady = 0;
		await waitFor(
			`The ${phase} states did not hold`,
			() => {
				if (useStore.getState().uiPrefs?.theme !== theme)
					useStore.getState().setUiPrefs({ theme });
				const seeded = seedStates();
				const shown =
					document.documentElement.classList.contains("dark") === (theme === "dark");
				const working = document.querySelectorAll(
					'.agent-status-dot[data-agent-motion="breathe"]',
				).length;
				steady = seeded && shown && working > 0 ? steady + 1 : 0;
				return steady >= 10;
			},
			60_000,
		);
		dismissNotices();
		// The moving rows sit at the end of the lead's list: bring them into
		// the capture beside the one selected.
		if (phase.startsWith("recovery-moving")) {
			listRow(selected)?.scrollIntoView({ block: "center" });
		}
		await new Promise((done) =>
			requestAnimationFrame(() => requestAnimationFrame(done)),
		);
		report(phase, {
			dark: document.documentElement.classList.contains("dark"),
			reducedMotion: matchMedia("(prefers-reduced-motion: reduce)").matches,
			tokens: tokens(),
			marks: marks(),
			signedOutLabel: t("agents.status.signedOut"),
			connectingLabel: t("common.connecting"),
			switchingLabel: t("agents.row.switchingAccount"),
			moving: MOVING,
			signedOutAgent: SIGNED_OUT,
			rows: rowWords([...MOVING, SIGNED_OUT]),
			detail: detail(selected),
		});
		await captured(home, phase);
	}
	keepRecovery();
	report("done");
}

export async function runAgentStatusMarksProbe() {
	const proof = new URLSearchParams(location.search).get("qaAgentStatusMarks");
	if (!import.meta.env.DEV || !proof) return;
	const report = (phase: string, facts: object = {}) =>
		qaLog(`agent-status-marks-${phase}`, { proof, ...facts });
	try {
		report("started");
		await run(report);
	} catch (error) {
		report("failed", {
			error: error instanceof Error ? error.message : String(error),
		});
	}
}
