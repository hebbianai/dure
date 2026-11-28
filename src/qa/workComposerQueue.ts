import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { runCanonicalAddAgentInBackground } from "@/lib/agents/addAgentCanonicalRun";
import { createDureAgentRuntimeClient } from "@/lib/ipc/dureAgentRuntime";
import { t } from "@/lib/i18n";
import { homeDir } from "@/lib/ipc";
import { readFile } from "@/lib/ipc/files";
import { qaLog } from "@/lib/qa/qaLog";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { useWorkViewStore } from "@/lib/work/workViewStore";
import { useStore } from "@/store";

/** What work-composer-queue-home-setup.mjs wrote. */
interface Fixture {
	project: string;
	working: {
		prompt: string;
		queued: string;
		answer: string;
	};
	approval: { prompt: string; typed: string };
}

type Report = (phase: string, facts?: object) => void;

function check(condition: unknown, message: string): asserts condition {
	if (!condition) throw new Error(message);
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

/** The Work detail's conversation of one agent and its composer. */
function column(agentId: string) {
	const conversation = document
		.querySelector<HTMLElement>(`[data-work-column="${CSS.escape(agentId)}"]`)
		?.querySelector<HTMLElement>('[data-slot="work-conversation"]');
	const composer = conversation?.querySelector<HTMLFormElement>("form");
	const transcript = conversation?.textContent?.replace(
		composer?.textContent ?? "",
		"",
	);
	return {
		conversation,
		composer,
		transcript: transcript ?? "",
		input: composer?.querySelector<HTMLTextAreaElement>(
			`textarea[aria-label=${JSON.stringify(t("agents.chat.composerLabel"))}]`,
		),
		// The app moves a control's `title` into its own tooltip once it
		// mounts; the composer has one submit button.
		send: composer?.querySelector<HTMLButtonElement>('button[type="submit"]'),
		status: composer?.querySelector<HTMLElement>('[role="status"]')
			?.textContent,
	};
}

function runtimeOf(agentId: string) {
	const state = useStore.getState();
	const agent = state.agents.find((candidate) => candidate.id === agentId);
	return agent ? state.sessionAgentRuntimeState[agent.sessionId] : undefined;
}

const working = (agentId: string) => runtimeOf(agentId)?.activity === "working";

function describe(agentId: string) {
	const { transcript, composer, status, send } = column(agentId);
	const state = useStore.getState();
	return {
		runtime: runtimeOf(agentId),
		display: useAgentAttention.getState().displayStates[agentId] ?? null,
		activity: state.agentActivity[agentId] ?? null,
		draftMove: state.chatDraftMoves[agentId] ?? null,
		drafts: state.chatDrafts[agentId] ?? null,
		send: send ? { disabled: send.disabled, html: send.outerHTML } : null,
		transcript: transcript.slice(-600),
		composer: composer?.textContent?.slice(-300) ?? null,
		status: status ?? null,
	};
}

/** What the backend's agent runtime projection says about the agent over
 * the next half minute, beside the Host's terminal generation, when a send
 * was refused. */
async function refusalFacts(agentId: string) {
	const samples: object[] = [];
	const client = createDureAgentRuntimeClient({ profileId: "local" });
	for (let index = 0; index < 10; index += 1) {
		try {
			const projection = await client.inspect(agentId);
			samples.push({
				at: Date.now(),
				state: projection.state,
				interactionProfile:
					"interactionProfile" in projection
						? projection.interactionProfile
						: null,
				selectionRevision:
					"selectionRevision" in projection
						? projection.selectionRevision
						: null,
				stopFenceEpoch:
					"stopFence" in projection ? projection.stopFence.terminalEpoch : null,
				hostEpoch: runtimeOf(agentId)?.terminalEpoch ?? null,
			});
		} catch (error) {
			samples.push({ at: Date.now(), error: String(error) });
		}
		await new Promise((done) => setTimeout(done, 3_000));
	}
	return { ...describe(agentId), samples };
}

/** Types into the composer as a person would, through React's own input
 * event, and submits with Enter. */
function type(agentId: string, text: string, submit: "click" | "enter") {
	const { input, send } = column(agentId);
	check(input && send, "The Work detail has no composer");
	const setValue = Object.getOwnPropertyDescriptor(
		HTMLTextAreaElement.prototype,
		"value",
	)?.set;
	setValue?.call(input, text);
	input.dispatchEvent(new Event("input", { bubbles: true }));
	return () => {
		if (submit === "click") column(agentId).send?.click();
		else {
			input.dispatchEvent(
				new KeyboardEvent("keydown", { key: "Enter", bubbles: true }),
			);
		}
	};
}

/** The client acts on each numbered step in order (a capture, or answering
 * a dialog in the terminal as a person would) and leaves a marker. */
function stepper(home: string, report: Report) {
	let next = 0;
	return async (facts: object) => {
		next += 1;
		report(`step-${next}`, facts);
		await marker(home, `work-composer-queue-step-${next}`);
	};
}

/** Holds one state for a light and a dark capture. */
async function captureBoth(
	step: (facts: object) => Promise<void>,
	phase: string,
	facts: () => object,
) {
	for (const theme of ["light", "dark"] as const) {
		await holdTheme(theme);
		await step({
			capture: phase,
			theme,
			dark: document.documentElement.classList.contains("dark"),
			...facts(),
		});
	}
}

/** Inside the real App in WKWebView: a real Claude Code agent, started the
 * way the Add Agent dialog starts one, takes a message from the Work detail
 * while it works and shows where it took it up; its next turn asks to run a
 * command, which the Work detail offers on its approval card while typed
 * text waits in the composer. */
async function run(report: Report) {
	const home = await homeDir();
	check(
		home.includes("/dure-work-composer-queue.") && home.endsWith("/home"),
		"Work composer queue QA escaped its disposable HOME",
	);
	const fixture = JSON.parse(
		(await readFile(`${home}/work-composer-queue-fixture.json`)).content,
	) as Fixture;
	await waitFor("The agent registry did not hydrate", () =>
		useStore.persist.hasHydrated(),
	);
	const project = {
		id: "qa-composer-project",
		name: "release-tools",
		path: fixture.project,
		kind: "local",
		isRepo: false,
	} as const;
	useStore.setState({ projects: [project] });
	await marker(home, "work-composer-queue-api-ready");
	await holdTheme("light");
	// The Add Agent dialog's own Run, so the backend owns the agent's runtime
	// as it does for every agent a person starts.
	const run = await runCanonicalAddAgentInBackground({
		project,
		agentName: "release-walkthrough",
		actionId: crypto.randomUUID(),
		provider: "claude",
		accountId: null,
		useWorktree: false,
		setupCommand: null,
		interactionPreference: "native_cli",
		prompt: fixture.working.prompt,
	});
	const id = run.agentId;
	await waitFor("The agent did not appear", () =>
		useStore.getState().agents.some((candidate) => candidate.id === id),
	);
	useWindowSidebarStore.getState().setTab("work");
	useWorkViewStore.getState().select(id);
	const binding = useStore
		.getState()
		.agents.find((candidate) => candidate.id === id)?.runtimeBinding;
	check(
		binding?.runtime === "hmux_managed_v1" && binding.stopFence,
		"The agent is not managed",
	);
	report("started", {
		session: {
			sessionId: binding.sessionId,
			workspaceId: binding.workspaceId,
			generation: binding.stopFence,
		},
	});
	const step = stepper(home, report);
	const queuedCaption = t("agents.chat.queuedInput");

	// Working, with the composer open for a message. The stand-in API holds
	// the turn's second step until the message is queued and captured.
	await waitFor(
		"The turn did not start in the Work detail",
		() => working(id) && Boolean(column(id).input),
		180_000,
		() => describe(id),
	);
	const submitQueued = type(id, fixture.working.queued, "click");
	await waitFor(
		"Send did not open while the agent works",
		() => column(id).send?.disabled === false,
		10_000,
		() => describe(id),
	);
	await captureBoth(step, "working", () => ({
		sendEnabled: column(id).send?.disabled === false,
		working: working(id),
	}));

	// Queued at the end of the conversation; the composer is just the field.
	submitQueued();
	const refusal = () =>
		column(id).composer?.querySelector('[role="alert"]')?.textContent;
	await waitFor(
		"The message did not queue",
		() =>
			Boolean(refusal()) ||
			(column(id).transcript.includes(queuedCaption) &&
				column(id).transcript.includes(fixture.working.queued)),
		30_000,
		() => describe(id),
	);
	if (refusal()) {
		throw new Error(
			`The send was refused: ${JSON.stringify(await refusalFacts(id))}`,
		);
	}
	check(working(id), "The turn ended before the message queued");
	check(
		!column(id).composer?.textContent?.includes(fixture.working.queued) &&
			column(id).send?.disabled === true &&
			!column(id).status,
		`The composer kept the queued message: ${JSON.stringify(describe(id))}`,
	);
	await captureBoth(step, "queued", () => ({ working: working(id) }));
	await step({ release: "working-turn" });

	// The agent took it up at its next step and answered it. Claude Code may
	// then ask, in its terminal, about its own permission mode: nothing is
	// typed into that dialog, and the person answers it there.
	const answer = fixture.working.answer.split("`").join("");
	await waitFor(
		"The agent did not take up the queued message",
		() =>
			!working(id) &&
			column(id).transcript.includes(fixture.working.queued) &&
			column(id).transcript.includes(answer) &&
			!column(id).transcript.includes(queuedCaption),
		180_000,
		() => describe(id),
	);
	const attention = t("agents.nativeChat.reason.attention");
	const dialog = await waitFor(
		"",
		() => column(id).status === attention,
		8_000,
	).then(
		() => true,
		() => false,
	);
	if (dialog) {
		await captureBoth(step, "dialog", () => ({
			status: column(id).status,
			program: runtimeOf(id)?.programStatus ?? null,
		}));
		await step({ answer: "keep-manual-mode" });
	}
	await waitFor(
		"The composer did not open after the turn",
		() => !column(id).status && Boolean(column(id).input),
		60_000,
		() => describe(id),
	);
	await captureBoth(step, "taken-up", () => ({
		status: column(id).status ?? null,
	}));

	// A command to approve: the card offers the answer, and text typed with
	// Enter never reaches the provider's dialog. A person who just answered
	// a dialog in the terminal goes on there (the Host still holds that Enter
	// as unread input, #880); otherwise the composer sends the next turn.
	if (dialog) await step({ typeInTerminal: fixture.approval.prompt });
	else type(id, fixture.approval.prompt, "click")();
	const title = t("agents.nativeChat.approval.title", { tool: "Bash" });
	await waitFor(
		"The approval card did not show",
		() => Boolean(column(id).conversation?.textContent?.includes(title)),
		180_000,
		() => describe(id),
	);
	type(id, fixture.approval.typed, "enter")();
	await new Promise((done) => setTimeout(done, 500));
	check(
		column(id).send?.disabled === true &&
			column(id).status === t("agents.nativeChat.reason.approval"),
		`The composer stayed open during the approval: ${JSON.stringify(describe(id))}`,
	);
	await captureBoth(step, "approval", () => ({
		status: column(id).status,
		draft: column(id).input?.value,
	}));
	await step({ done: true });
}

export async function runWorkComposerQueueProbe() {
	const proof = new URLSearchParams(location.search).get("qaWorkComposerQueue");
	if (!import.meta.env.DEV || !proof) return;
	const report: Report = (phase, facts = {}) =>
		qaLog(`work-composer-queue-${phase}`, { proof, ...facts });
	try {
		await run(report);
	} catch (error) {
		report("failed", {
			error: error instanceof Error ? error.message : String(error),
		});
	}
}
