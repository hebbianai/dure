import { addAgent } from "@/lib/agents/agentRegistration";
import { t } from "@/lib/i18n";
import { homeDir } from "@/lib/ipc";
import { readFile } from "@/lib/ipc/files";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { qaLog } from "@/lib/qa/qaLog";
import { beginManagedRuntimeEnsure } from "@/lib/sessions/launch/managedRuntimeEnsure";
import {
	sendHmuxAgentCommandInput,
	sendHmuxInitialAgentPrompt,
} from "@/lib/sessions/managed/managedAgentInput";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { agentKey } from "@/lib/work/conversationList";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { openAgentPanel } from "@/lib/workspace/dock";
import { waitForDesktopDockview } from "@/lib/workspace/dock/dockRegistry";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** What work-view-live-home-setup.mjs wrote: the project the agent works in
 * and the turns the stand-in API answers, step by step. */
interface Fixture {
	project: string;
	turns: { prompt: string; steps: { text: string }[] }[];
}

/** One look at the Work detail while a turn runs: how many of the turn's
 * steps it shows, and whether the Host still reports the agent working. */
interface Sample {
	at: number;
	working: boolean;
	steps: number;
}

function check(condition: unknown, message: string): asserts condition {
	if (!condition) throw new Error(message);
}

async function waitFor(
	message: string,
	ready: () => boolean,
	timeoutMs = 30_000,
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

/** A fresh home raises the first-run tooling notice; the probe closes it the
 * way a person would, so it covers no capture. */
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
			await readFile(`${home}/${name}`);
			return;
		} catch {
			check(performance.now() < deadline, `No ${name}`);
			await new Promise((done) => setTimeout(done, 100));
		}
	}
}

/** The window shows `theme` and keeps it for half a second: the app may
 * still apply its saved appearance just after it starts. */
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

function conversationOf(agentId: string): HTMLElement | null {
	return (
		document
			.querySelector<HTMLElement>(`[data-work-agent="${CSS.escape(agentId)}"]`)
			?.querySelector<HTMLElement>('[data-slot="work-conversation"]') ?? null
	);
}

function working(agentId: string): boolean {
	const state = useStore.getState();
	const agent = state.agents.find((candidate) => candidate.id === agentId);
	return (
		!!agent &&
		state.sessionAgentRuntimeState[agent.sessionId]?.activity === "working"
	);
}

/** The newest of the turn's steps the conversation shows; a virtualized row
 * scrolled away above it no longer has its text in the document. */
function stepsShown(agentId: string, steps: readonly { text: string }[]) {
	const text = conversationOf(agentId)?.textContent ?? "";
	for (let index = steps.length - 1; index >= 0; index -= 1) {
		// A step's inline code renders without its backticks.
		const shown = steps[index]?.text.split("`").join("");
		if (shown && text.includes(shown)) return index + 1;
	}
	return 0;
}

function describeAgent(agentId: string) {
	const state = useStore.getState();
	const agent = state.agents.find((candidate) => candidate.id === agentId);
	return {
		runtime: agent ? state.sessionAgentRuntimeState[agent.sessionId] : null,
		binding: agent?.runtimeBinding?.runtime,
		conversation: conversationOf(agentId)?.textContent?.slice(-600) ?? null,
	};
}

/** Sends the next prompt into the agent's terminal at its idle prompt, as
 * `dure send` does. */
async function sendAtIdlePrompt(agentId: string, prompt: string) {
	await waitFor(
		"The agent did not return to its idle prompt",
		() => !working(agentId),
		60_000,
		() => describeAgent(agentId),
	);
	const agent = useStore
		.getState()
		.agents.find((candidate) => candidate.id === agentId);
	check(agent, "The agent went away");
	await sendHmuxAgentCommandInput(agent, prompt, true);
}

/** One turn as the Work detail shows it: from the prompt while the Host
 * reports the agent working until its last step shows after it ended. */
async function followTurn(
	agentId: string,
	turn: Fixture["turns"][number],
	theme: "light" | "dark",
	report: (phase: string, facts?: object) => void,
) {
	await waitFor(
		`The ${theme} turn did not start in the Work detail`,
		() =>
			working(agentId) &&
			Boolean(conversationOf(agentId)?.textContent?.includes(turn.prompt)),
		180_000,
		() => describeAgent(agentId),
	);
	report(`${theme}-working`);
	const timeline: Sample[] = [];
	const sample = () => {
		const next = {
			at: Date.now(),
			working: working(agentId),
			steps: stepsShown(agentId, turn.steps),
		};
		const last = timeline[timeline.length - 1];
		if (!last || last.working !== next.working || last.steps !== next.steps) {
			timeline.push(next);
		}
		return next;
	};
	await waitFor(
		`The ${theme} turn did not finish in the Work detail`,
		() => {
			const now = sample();
			return !now.working && now.steps === turn.steps.length;
		},
		180_000,
		() => ({ ...describeAgent(agentId), timeline }),
	);
	report(`${theme}-ended`, {
		timeline,
		dark: document.documentElement.classList.contains("dark"),
		agents: useStore
			.getState()
			.agents.map(({ id, name, displayName, sessionId }) => ({
				id,
				name,
				displayName,
				sessionId,
			})),
	});
}

/** Registers a Claude Code agent in the project root, starts its Host session
 * with the first prompt and opens its pane in the active Space. */
async function startAgent(
	projectId: string,
	name: string,
	prompt: string,
): Promise<Agent> {
	const agent = await addAgent({
		projectId,
		name,
		provider: "claude",
		useWorktree: false,
	});
	const runtime = beginManagedRuntimeEnsure(agent, {
		columns: 120,
		rows: 30,
		initialPrompt: prompt,
	});
	check(runtime, "The agent has no Host session to start");
	const { agent: started, initialPromptAccepted } = await runtime.receipt;
	const spaceId = useStore.getState().activeSpaceId;
	await waitForDesktopDockview(spaceId);
	check(openAgentPanel(spaceId, started), `Space ${spaceId} is not mounted`);
	if (!initialPromptAccepted) await sendHmuxInitialAgentPrompt(started, prompt);
	return started;
}

/** Inside the real App in WKWebView: a real Claude Code agent works through
 * two multi-step turns while the Work detail shows it; the client captures
 * frames as each step arrives. */
async function run(report: (phase: string, facts?: object) => void) {
	const home = await homeDir();
	check(
		home.includes("/dure-work-view-live.") && home.endsWith("/home"),
		"Work view live QA escaped its disposable HOME",
	);
	const fixture = JSON.parse(
		(await readFile(`${home}/work-view-live-fixture.json`)).content,
	) as Fixture;
	const [first, second] = fixture.turns;
	check(first && second, "The fixture has no two turns");
	await waitFor("The agent registry did not hydrate", () =>
		useStore.persist.hasHydrated(),
	);
	useStore.setState({
		projects: [
			{
				id: "qa-live-project",
				name: "release-tools",
				path: fixture.project,
				kind: "local",
				isRepo: false,
			},
		],
	});
	await marker(home, "work-view-live-api-ready");
	await holdTheme("light");
	const agent = await startAgent(
		"qa-live-project",
		"release-walkthrough",
		first.prompt,
	);
	useWindowSidebarStore.getState().setTab("work");
	useWorkConversationStore
		.getState()
		.select(agentKey(LOCAL_BACKEND_PROFILE, agent.id));
	await followTurn(agent.id, first, "light", report);
	await marker(home, "work-view-live-captured-light");

	await holdTheme("dark");
	await sendAtIdlePrompt(agent.id, second.prompt);
	await followTurn(agent.id, second, "dark", report);
	await marker(home, "work-view-live-captured-dark");
	report("done");
}

export async function runWorkViewLiveProbe() {
	const proof = new URLSearchParams(location.search).get("qaWorkViewLive");
	if (!import.meta.env.DEV || !proof) return;
	const report = (phase: string, facts: object = {}) =>
		qaLog(`work-view-live-${phase}`, { proof, ...facts });
	try {
		report("started");
		await run(report);
	} catch (error) {
		report("failed", {
			error: error instanceof Error ? error.message : String(error),
		});
	}
}
