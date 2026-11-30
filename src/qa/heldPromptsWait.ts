import { activityLabel } from "@/components/agents/StatusBits";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { t } from "@/lib/i18n";
import { homeDir, readFile } from "@/lib/ipc";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { qaLog } from "@/lib/qa/qaLog";
import {
	hasSessionAgentRuntimeObservation,
	type SessionAgentRuntimeObservation,
} from "@/lib/sessions/runtime/sessionRuntimeStoreSlice";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { useWorkViewStore } from "@/lib/work/workViewStore";
import { durableAppStorage, useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";

/** Inside the real App in WKWebView: agents whose unsent text holds the
 * messages sent to them. Within the Host's grace an agent only counts them;
 * past it the Host waits on the person, and Needs you and the Work view say
 * how many messages the text holds. Stages: none raised yet, one agent
 * whose text held six messages for 18 hours, and many waits at once beside
 * an approval and a question. */
const HOUR = 3_600_000;

type Seat = {
	id: string;
	title: string;
	state: AgentDisplayState;
	/** Messages the agent's unsent text holds, and since how many hours. */
	held?: { count: number; hours: number; raised: boolean };
};

const LEAD: Seat = {
	id: "qa-held-lead",
	title: "Lead: release 0.3",
	state: "working",
};
const STAGES: Record<"empty" | "few" | "many", Seat[]> = {
	empty: [
		LEAD,
		{
			id: "qa-held-docs",
			title: "Docs for the CLI",
			state: "waiting",
			held: { count: 2, hours: 0, raised: false },
		},
		{
			id: "qa-held-auth",
			title: "Fix the auth token refresh",
			state: "working",
		},
	],
	few: [
		LEAD,
		{
			id: "qa-held-docs",
			title: "Docs for the CLI",
			state: "input",
			held: { count: 6, hours: 18, raised: true },
		},
		{
			id: "qa-held-auth",
			title: "Fix the auth token refresh",
			state: "working",
		},
	],
	many: [
		LEAD,
		{
			id: "qa-held-docs",
			title: "Docs for the CLI",
			state: "input",
			held: { count: 624, hours: 18, raised: true },
		},
		{
			id: "qa-held-index",
			title: "Search index rebuild",
			state: "input",
			held: { count: 42, hours: 3, raised: true },
		},
		{
			id: "qa-held-queue",
			title: "Migrate orders to the new queue",
			state: "input",
			held: { count: 6, hours: 1, raised: true },
		},
		{
			id: "qa-held-push",
			title: "Mobile push registration",
			state: "input",
			held: { count: 1, hours: 0.1, raised: true },
		},
		{
			id: "qa-held-approval",
			title: "Payments webhook retries",
			state: "blocked",
		},
		{ id: "qa-held-question", title: "Inventory sync", state: "input" },
		{
			id: "qa-held-auth",
			title: "Fix the auth token refresh",
			state: "working",
		},
	],
};
const ALL_IDS = [
	...new Set(
		Object.values(STAGES).flatMap((seats) => seats.map((seat) => seat.id)),
	),
];

function check(condition: unknown, message: string): asserts condition {
	if (!condition) throw new Error(message);
}

async function waitFor(
	message: string | (() => string),
	ready: () => boolean,
	timeoutMs = 60_000,
) {
	const deadline = performance.now() + timeoutMs;
	while (!ready()) {
		if (performance.now() >= deadline)
			throw new Error(typeof message === "string" ? message : message());
		await new Promise((done) => setTimeout(done, 50));
	}
}

const sessionIdOf = (id: string) => `qa-held-session-${id}`;

/** The Host's report for one seat, as a Host that held its messages
 * publishes it. */
function hostState(seat: Seat, revision: string): HmuxAgentRuntimeState {
	const base = {
		terminalEpoch: `qa-held-terminal-${seat.id}`,
		revision,
		observedThroughOutputSeq: "0",
		source: "provider_event" as const,
		lifecycle: "running" as const,
		activity:
			seat.state === "working" ? ("working" as const) : ("waiting" as const),
	};
	const held = seat.held && {
		heldPrompts: {
			count: seat.held.count,
			sinceUnixMs: Date.now() - seat.held.hours * HOUR,
		},
	};
	if (seat.held?.raised) {
		return {
			...base,
			...held,
			attention: "input_required",
			attentionId: `qa-held-attention-${seat.id}`,
			inputReason: "held_prompts",
		};
	}
	if (seat.state === "blocked" || seat.state === "input") {
		return {
			...base,
			attention:
				seat.state === "blocked" ? "approval_required" : "input_required",
			attentionId: `qa-held-attention-${seat.id}`,
		};
	}
	return { ...base, ...held, attention: "none" };
}

const streams = new Map<string, SessionAgentRuntimeObservation>();

/** Publishes each seat's Host report again whenever a projection drops it,
 * and says whether every one reads as its seat. */
function seedHostStates(seats: readonly Seat[]): boolean {
	const store = useStore.getState();
	let reported = true;
	for (const seat of seats) {
		const sessionId = sessionIdOf(seat.id);
		const current = store.sessionAgentRuntimeState[sessionId];
		const wanted = hostState(seat, "0");
		const observed = hasSessionAgentRuntimeObservation(
			current,
			store.sessionAgentRuntimeObservers[sessionId],
		);
		if (
			observed &&
			current?.activity === wanted.activity &&
			current.attention === wanted.attention &&
			current.inputReason === wanted.inputReason &&
			current.heldPrompts?.count === wanted.heldPrompts?.count
		)
			continue;
		reported = false;
		let stream = streams.get(sessionId);
		if (!stream) {
			stream = store.beginSessionAgentRuntimeObservation(sessionId);
			streams.set(sessionId, stream);
		}
		// A report is taken only when it is newer than the one it replaces.
		const revision =
			current?.terminalEpoch === wanted.terminalEpoch
				? String(BigInt(current.revision) + 1n)
				: "1";
		stream.publish(hostState(seat, revision));
	}
	return reported;
}

function nextUpChip() {
	return document.querySelector<HTMLButtonElement>(
		`button[aria-label^=${JSON.stringify(t("agents.nextUp.open"))}]`,
	);
}

/** The Needs you section of the open Next up list, named by its heading. */
function needsYouRegion() {
	const heading = t("agents.nextUp.needsYou");
	return (
		Array.from(
			document.querySelectorAll<HTMLElement>(
				'[data-slot="next-up-list"] section[aria-labelledby]',
			),
		).find(
			(section) =>
				document
					.getElementById(section.getAttribute("aria-labelledby") ?? "")
					?.textContent?.trim() === heading,
		) ?? null
	);
}

const words = (element: Element | null | undefined) =>
	element?.textContent?.replace(/\s+/g, " ").trim() ?? null;

/** What each seat's row says in Needs you and in the Work view list. */
function rows(seats: readonly Seat[]) {
	const region = needsYouRegion();
	return Object.fromEntries(
		seats.map((seat) => [
			seat.id,
			{
				nextUp: words(
					Array.from(region?.querySelectorAll("button") ?? []).find((button) =>
						button.textContent?.includes(seat.title),
					),
				),
				work: words(
					document.querySelector(
						`[data-slot="work-list"] [data-agent-row-key=${JSON.stringify(seat.id)}]`,
					),
				),
			},
		]),
	);
}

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
			await readFile(`${home}/held-prompts-captured-${phase}`);
			return;
		} catch {
			check(
				performance.now() < deadline,
				`The client did not capture ${phase}`,
			);
			await new Promise((done) => setTimeout(done, 100));
		}
	}
}

async function run(report: (phase: string, facts?: object) => void) {
	const home = await homeDir();
	check(
		home.includes("/dure-held-prompts-wait.") && home.endsWith("/home"),
		"Held prompts QA escaped its disposable HOME",
	);
	await waitFor("The agent registry did not hydrate", () =>
		useStore.persist.hasHydrated(),
	);
	// The seeded waits are the probe's: no desktop notification or Dock badge
	// leaves the disposable app.
	useStore.setState((state) => ({
		notifyPrefs: { ...state.notifyPrefs, enabled: false, appIconBadge: false },
		agents: [
			...state.agents.filter((agent) => !ALL_IDS.includes(agent.id)),
			...ALL_IDS.map((id) => {
				const seat = Object.values(STAGES)
					.flat()
					.find((entry) => entry.id === id) as Seat;
				return agentFixture({
					id,
					name: id,
					displayName: seat.title,
					provider: "claude",
					projectId: "qa-project",
					worktreePath: `/qa/work/${id}`,
					branch: id,
					sessionId: sessionIdOf(id),
					sessionKind: "pty",
					...(id === LEAD.id ? {} : { runParent: { agentId: LEAD.id } }),
				});
			}),
		],
	}));
	await durableAppStorage.flush();
	useWindowSidebarStore.getState().setTab("work");
	useWorkViewStore.getState().setDepth("all");
	useWorkViewStore.getState().setManagedOpen(true);
	useWorkViewStore.getState().select(LEAD.id);

	const phases = [
		["empty", "light"],
		["empty", "dark"],
		["few", "light"],
		["few", "dark"],
		["many", "light"],
		["many", "dark"],
	] as const;
	for (const [stage, theme] of phases) {
		const phase = `${stage}-${theme}`;
		const seats = STAGES[stage];
		const raised = seats.filter((seat) => seat.held?.raised);
		let steady = 0;
		let last = {};
		await waitFor(
			() => `The ${phase} states did not hold: ${JSON.stringify(last)}`,
			() => {
				if (useStore.getState().uiPrefs?.theme !== theme)
					useStore.getState().setUiPrefs({ theme });
				const seeded = seedHostStates(seats);
				const shown =
					document.documentElement.classList.contains("dark") ===
					(theme === "dark");
				const chip = nextUpChip();
				if (
					raised.length > 0 &&
					chip?.getAttribute("aria-expanded") === "false" &&
					!needsYouRegion()
				)
					chip.click();
				const listed =
					raised.length === 0
						? !needsYouRegion()
						: raised.every((seat) =>
								words(needsYouRegion())?.includes(seat.title),
							);
				last = { seeded, shown, listed, chip: chip !== null };
				steady = seeded && shown && listed ? steady + 1 : 0;
				return steady >= 10;
			},
			120_000,
		);
		dismissNotices();
		await new Promise((done) =>
			requestAnimationFrame(() => requestAnimationFrame(done)),
		);
		report(phase, {
			dark: document.documentElement.classList.contains("dark"),
			raised: raised.map((seat) => ({ id: seat.id, count: seat.held?.count })),
			held: seats
				.filter((seat) => seat.held && !seat.held.raised)
				.map((seat) => seat.id),
			copy: Object.fromEntries(
				seats
					.filter((seat) => seat.held)
					.map((seat) => [
						seat.id,
						seat.held?.count === 1
							? t("agents.row.heldPrompts.one")
							: t("agents.row.heldPrompts.other", { n: seat.held?.count ?? 0 }),
					]),
			),
			// A held row says what holds; it does not say the agent waits for input.
			inputWait: activityLabel("input"),
			chip: words(nextUpChip()),
			rows: rows(seats),
		});
		await captured(home, phase);
		// Close Needs you before the next stage changes who waits.
		if (needsYouRegion()) nextUpChip()?.click();
	}
	for (const stream of streams.values()) stream.dispose();
	report("done");
}

export async function runHeldPromptsWaitProbe() {
	const proof = new URLSearchParams(location.search).get("qaHeldPromptsWait");
	if (!import.meta.env.DEV || !proof) return;
	const report = (phase: string, facts: object = {}) =>
		qaLog(`held-prompts-wait-${phase}`, { proof, ...facts });
	try {
		report("started");
		await run(report);
	} catch (error) {
		report("failed", {
			error: error instanceof Error ? error.message : String(error),
		});
	}
}
