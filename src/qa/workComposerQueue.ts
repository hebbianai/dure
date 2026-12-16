import { runCanonicalAddAgentPresenting } from "@/lib/agents/addAgentCanonicalRun";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { setNativeAgentView } from "@/lib/agents/chatHandoverRuntime";
import { hmuxSessionMetadataKey } from "@/lib/hmux/identity/hmuxSessionMetadata";
import { t } from "@/lib/i18n";
import { homeDir } from "@/lib/ipc";
import { createDureAgentRuntimeClient } from "@/lib/ipc/dureAgentRuntime";
import { readFile } from "@/lib/ipc/files";
import { qaLog } from "@/lib/qa/qaLog";
import {
	type AttachmentsFixture,
	runAttachments,
} from "@/qa/workComposerAttachments";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { useWorkViewStore } from "@/lib/work/workViewStore";
import { getDockview } from "@/lib/workspace/dock/dockRegistry";
import { agentIdFromPaneParameters } from "@/lib/workspace/layout/agentPaneParameters";
import { paneActionPending } from "@/lib/workspace/pane/paneActionRegistry";
import { durableAppStorage, useStore } from "@/store";

/** What work-composer-queue-home-setup.mjs wrote. */
interface Fixture {
	project: string;
	working: {
		prompt: string;
		/** Sent one after the other during the one turn. */
		queued: readonly string[];
		answer: string;
	};
	approval: { prompt: string; typed: string };
	failure: { prompt: string; retry: string; answer: string };
	attachments: AttachmentsFixture;
	background: {
		prompt: string;
		started: string;
		followUp: string;
		followUpAnswer: string;
		second: string;
		secondAnswer: string;
	};
	/** A scenario that runs on its own part (`SCENARIOS`). */
	scenario?: keyof typeof SCENARIOS;
}

type Report = (phase: string, facts?: object) => void;
type Step = (facts: object) => Promise<void>;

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
	const composer = conversation?.querySelector<HTMLFormElement>('form[data-slot="chat-composer"]');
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
		status:
			composer?.querySelector<HTMLElement>('[role="status"]')?.textContent,
	};
}

/** The agent's pane in its Space, showing the Conversation view. */
function paneConversation() {
	const label = JSON.stringify(t("agents.nativeChat.conversation"));
	for (const section of document.querySelectorAll<HTMLElement>(
		`section[aria-label=${label}]`,
	)) {
		if (!section.closest('[data-slot="work-conversation"]')) {
			return { section, ...composerParts(section) };
		}
	}
	return undefined;
}

/** The composer's rehost offer while it waits on a Host from before the
 * update: the strip's text and its one button. */
function composerParts(root: HTMLElement) {
	const composer = root.querySelector<HTMLFormElement>('form[data-slot="chat-composer"]');
	const actions = new Set([
		t("workspace.rehost.action"),
		t("workspace.rehost.progress"),
	]);
	return {
		text: composer?.textContent ?? "",
		send: composer?.querySelector<HTMLButtonElement>('button[type="submit"]'),
		rehost: [...(composer?.querySelectorAll("button") ?? [])].find((button) =>
			actions.has(button.textContent ?? ""),
		),
		alert: composer?.querySelector('[role="alert"]')?.textContent ?? null,
	};
}

const WHILE_WORKING = "agent_prompt_while_working_v1";

/** Stands in for a Host started before the update, as every agent running
 * when the app updated has (#923): the capabilities the session advertises
 * lack the prompt while working until the returned release puts back what
 * the Host advertised. Only the presentation reads them from here; the
 * Host's own admission is its own. */
function asHostFromBeforeTheUpdate(key: string): () => void {
	const advertised = [
		...(useStore.getState().hmuxSessionMetadata[key]?.capabilities ?? []),
	];
	const trim = () => {
		const summary = useStore.getState().hmuxSessionMetadata[key];
		if (summary?.capabilities.includes(WHILE_WORKING)) {
			useStore.getState().setHmuxSessionMetadata({
				...summary,
				capabilities: summary.capabilities.filter(
					(capability) => capability !== WHILE_WORKING,
				),
			});
		}
	};
	trim();
	const unsubscribe = useStore.subscribe(trim);
	return () => {
		unsubscribe();
		const summary = useStore.getState().hmuxSessionMetadata[key];
		if (summary) {
			useStore
				.getState()
				.setHmuxSessionMetadata({ ...summary, capabilities: advertised });
		}
	};
}

/** The Work detail's conversation shows each of `texts`, in this order. */
function inOrder(agentId: string, texts: readonly string[]) {
	const { transcript } = column(agentId);
	let from = 0;
	return texts.every((text) => {
		const at = transcript.indexOf(text, from);
		from = at + text.length;
		return at >= 0;
	});
}

function runtimeOf(agentId: string) {
	const state = useStore.getState();
	const agent = state.agents.find((candidate) => candidate.id === agentId);
	return agent ? state.sessionAgentRuntimeState[agent.sessionId] : undefined;
}

const working = (agentId: string) => runtimeOf(agentId)?.activity === "working";

/** Whether the Work list's Needs you section lists the scenario's one agent
 * as awaiting input. Its row is titled by the conversation, not the name. */
function inNeedsYou() {
	const heading = t("agents.nextUp.needsYou");
	const section = [...document.querySelectorAll("section")].find(
		(candidate) =>
			candidate.querySelector(":scope > h3")?.textContent === heading,
	);
	return Boolean(
		section?.querySelector("li") &&
			section.textContent?.includes(t("agents.status.awaitingInput")),
	);
}

/** What the agent's row, header, Needs you and composer say about it. */
function personWait(agentId: string) {
	const runtime = runtimeOf(agentId);
	return {
		attention: runtime?.attention ?? null,
		program: runtime?.programStatus ?? null,
		display: useAgentAttention.getState().displayStates[agentId] ?? null,
		needsYou: inNeedsYou(),
		awaitingInputShown: (document.body.textContent ?? "").includes(
			t("agents.status.awaitingInput"),
		),
		status: column(agentId).status ?? null,
	};
}

/** A dialog Claude Code draws during a turn and reports only through its own
 * status: with auto mode on and its classifier out of reach, a command opens
 * "Auto mode can't check actions…". The Host raises it as the agent's wait
 * for the person once its grace is up, every view reads that wait, and it
 * ends when the person answers the dialog in the terminal (#882). */
async function runTerminalDialog(agentId: string, step: Step) {
	await waitFor(
		"The program's dialog did not become the agent's wait for the person",
		() =>
			runtimeOf(agentId)?.attention === "input_required" &&
			runtimeOf(agentId)?.programStatus?.state === "blocked" &&
			useAgentAttention.getState().displayStates[agentId] === "input" &&
			inNeedsYou() &&
			column(agentId).status === t("agents.nativeChat.reason.attention"),
		240_000,
		() => ({ ...describe(agentId), wait: personWait(agentId) }),
	);
	const episodes = () => useAgentAttention.getState().episodes[agentId] ?? 0;
	const dialogEpisodes = episodes();
	await captureBoth(step, "dialog", () => personWait(agentId));
	// What the app saw after the answer, change by change, for a failure.
	const timeline: object[] = [];
	const note = () => {
		const runtime = runtimeOf(agentId);
		const attention = useAgentAttention.getState();
		const entry = {
			revision: runtime?.revision ?? null,
			activity: runtime?.activity ?? null,
			attention: runtime?.attention ?? null,
			inputReason: runtime?.inputReason ?? null,
			display: attention.displayStates[agentId] ?? null,
			episodes: episodes(),
			kind: attention.episodeKinds[agentId] ?? null,
		};
		const last = JSON.stringify(timeline[timeline.length - 1]);
		if (JSON.stringify(entry) !== last) timeline.push(entry);
	};
	const stopStore = useStore.subscribe(note);
	const stopAttention = useAgentAttention.subscribe(note);
	note();
	await step({ answer: "dialog-default" });
	// Claude asks to approve the command next, with no rest between. That
	// prompt is another dialog: the provider's approval raises its own
	// episode, announced as one, instead of joining the dialog's wait.
	await waitFor(
		"The approval after the dialog did not raise its own episode",
		() =>
			runtimeOf(agentId)?.attention === "approval_required" &&
			useAgentAttention.getState().episodeKinds[agentId] === "approval" &&
			episodes() > dialogEpisodes,
		120_000,
		() => ({ dialogEpisodes, timeline, wait: personWait(agentId) }),
	);
	stopStore();
	stopAttention();
	await captureBoth(step, "answered", () => ({
		...personWait(agentId),
		episode: useAgentAttention.getState().episodeKinds[agentId] ?? null,
		newEpisode: episodes() > dialogEpisodes,
	}));
	await step({ done: true });
}

/** A turn that ended on an API error is over: Claude Code is back at its
 * prompt, so the Work detail's composer stays open, and the message the
 * person sends from it continues the conversation (#1035). */
async function runTurnFailure(agentId: string, step: Step, fixture: Fixture) {
	const facts = () => ({
		attention: runtimeOf(agentId)?.attention ?? null,
		display: useAgentAttention.getState().displayStates[agentId] ?? null,
		status: column(agentId).status ?? null,
		sendDisabled: column(agentId).send?.disabled ?? null,
		answered: column(agentId).transcript.includes(fixture.failure.answer),
	});
	await waitFor(
		"The failed turn did not become the agent's error",
		() =>
			runtimeOf(agentId)?.attention === "error" &&
			useAgentAttention.getState().displayStates[agentId] === "error" &&
			Boolean(column(agentId).input),
		300_000,
		() => describe(agentId),
	);
	const submit = type(agentId, fixture.failure.retry, "click");
	await waitFor(
		"The composer did not offer Send after the failed turn",
		() => column(agentId).send?.disabled === false && !column(agentId).status,
		30_000,
		() => describe(agentId),
	);
	await captureBoth(step, "failed", facts);
	submit();
	await waitFor(
		"The message sent after the failed turn was not answered",
		() =>
			!working(agentId) &&
			runtimeOf(agentId)?.attention === "none" &&
			facts().answered,
		180_000,
		() => describe(agentId),
	);
	await captureBoth(step, "retried", facts);
	await step({ done: true });
}

/** A turn that ends with a command it started still running keeps the agent
 * working, often for hours, while its provider sits at its own prompt. The
 * Host takes a message there as a new prompt, so the Work detail's composer
 * stays open whatever Claude Code reports about that work: right after the
 * turn that started it, and after a later turn, when Claude Code reports
 * itself done as a lead does while it waits on work it started (#1203). */
async function runBackgroundWork(
	agentId: string,
	step: Step,
	fixture: Fixture,
) {
	const { background } = fixture;
	const queuedCaption = t("agents.chat.queuedInput");
	let queuedAfterSend = false;
	const facts = () => {
		const runtime = runtimeOf(agentId);
		return {
			activity: runtime?.activity ?? null,
			backgroundWork: runtime?.backgroundWork === true,
			program: runtime?.programStatus?.state ?? null,
			display: useAgentAttention.getState().displayStates[agentId] ?? null,
			status: column(agentId).status ?? null,
			sendDisabled: column(agentId).send?.disabled ?? null,
			queuedAfterSend,
			answered:
				column(agentId).transcript.includes(background.followUpAnswer) &&
				column(agentId).transcript.includes(background.secondAnswer),
		};
	};
	const phases = [
		{
			name: "started",
			after: background.started,
			send: background.followUp,
			answer: background.followUpAnswer,
		},
		{
			name: "later",
			after: background.followUpAnswer,
			send: background.second,
			answer: background.secondAnswer,
		},
	];
	for (const phase of phases) {
		await waitFor(
			`The ${phase.name} turn did not end with its command still running`,
			() =>
				runtimeOf(agentId)?.activity === "working" &&
				runtimeOf(agentId)?.backgroundWork === true &&
				column(agentId).transcript.includes(phase.after) &&
				Boolean(column(agentId).input),
			240_000,
			() => describe(agentId),
		);
		const submit = type(agentId, phase.send, "click");
		// What the composer makes of this state, once it has rendered it.
		await new Promise((done) => setTimeout(done, 1_000));
		queuedAfterSend = false;
		await captureBoth(step, phase.name, facts);
		check(
			column(agentId).send?.disabled === false && !column(agentId).status,
			`The composer stayed closed during background work (${phase.name}): ${JSON.stringify(facts())}`,
		);
		submit();
		await waitFor(
			`The message sent during background work was not shown (${phase.name})`,
			() => column(agentId).transcript.includes(phase.send),
			30_000,
			() => describe(agentId),
		);
		queuedAfterSend = column(agentId).transcript.includes(queuedCaption);
		await waitFor(
			`The message sent during background work was not answered (${phase.name})`,
			() => column(agentId).transcript.includes(phase.answer),
			180_000,
			() => describe(agentId),
		);
	}
	await waitFor(
		"The last turn did not end with its command still running",
		() =>
			runtimeOf(agentId)?.backgroundWork === true &&
			column(agentId).send !== undefined &&
			!column(agentId).status,
		120_000,
		() => describe(agentId),
	);
	await captureBoth(step, "answered", facts);
	await step({ done: true });
}

/** The scenarios that run on their own once the agent starts: the brief it
 * starts with, and their part. */
const SCENARIOS = {
	"terminal-dialog": {
		brief: (fixture: Fixture) => fixture.approval.prompt,
		run: runTerminalDialog,
	},
	"turn-failure": {
		brief: (fixture: Fixture) => fixture.failure.prompt,
		run: runTurnFailure,
	},
	attachments: {
		brief: (fixture: Fixture) => fixture.attachments.prompt,
		run: (agentId: string, step: Step, fixture: Fixture) =>
			runAttachments(agentId, step, fixture.attachments, {
				column,
				waitFor,
				runtimeOf,
				working,
				describe,
				type,
				captureBoth,
			}),
	},
	"background-work": {
		brief: (fixture: Fixture) => fixture.background.prompt,
		run: runBackgroundWork,
	},
} satisfies Record<
	string,
	{
		brief: (fixture: Fixture) => string;
		run: (agentId: string, step: Step, fixture: Fixture) => Promise<void>;
	}
>;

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
async function captureBoth(step: Step, phase: string, facts: () => object) {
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
 * way the Add Agent dialog starts one, first stands for one whose Host
 * started before the update, so its pane and the Work detail say why Send
 * waits and offer the pane's rehost; it then takes three messages from the
 * Work detail during one turn and shows where it took them up; its next turn asks
 * to run a command, which the Work detail offers on its approval card while
 * typed text waits in the composer. */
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
	await waitFor("The workspace did not mount", () =>
		Boolean(getDockview(useStore.getState().activeSpaceId)),
	);
	// The person already knows Dure: no getting-started guide beside the
	// agent's pane.
	useStore.getState().setUiPrefs({ onboardingDismissed: true });
	await durableAppStorage.flush();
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
	// as it does for every agent a person starts, with its pane in the Space.
	const scenario = fixture.scenario ? SCENARIOS[fixture.scenario] : undefined;
	const presented = await runCanonicalAddAgentPresenting(
		{
			project,
			agentName: "release-walkthrough",
			actionId: crypto.randomUUID(),
			provider: "claude",
			accountId: null,
			useWorktree: false,
			setupCommand: null,
			interactionPreference: "native_cli",
			prompt: scenario?.brief(fixture) ?? fixture.working.prompt,
		},
		{ spaceId: useStore.getState().activeSpaceId, windowLabel: "main" },
	);
	check(presented?.disposition === "pane", "The agent's pane did not open");
	const id = presented.run.agentId;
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
	if (scenario) {
		await scenario.run(id, step, fixture);
		return;
	}
	const queuedCaption = t("agents.chat.queuedInput");

	// Working, with the composer open for a message. The stand-in API holds
	// the turn's second step until the messages are queued and captured.
	await waitFor(
		"The turn did not start in the Work detail",
		() => working(id) && Boolean(column(id).input),
		180_000,
		() => describe(id),
	);
	const submitFirst = type(id, fixture.working.queued[0], "click");

	// The same turn on a Host started before the update: Send waits, and the
	// composer says why and offers the pane's rehost, in the Work detail and
	// in the pane's Conversation view.
	const metadataKey = hmuxSessionMetadataKey(
		binding.workspaceId,
		binding.sessionId,
	);
	await waitFor(
		"The agent's Host did not advertise the prompt while working",
		() =>
			useStore
				.getState()
				.hmuxSessionMetadata[metadataKey]?.capabilities.includes(
					WHILE_WORKING,
				) === true,
		60_000,
		() => describe(id),
	);
	const hostRestored = asHostFromBeforeTheUpdate(metadataKey);
	const hostOutdated = t("agents.nativeChat.reason.hostOutdated");
	const offered = (parts: ReturnType<typeof composerParts> | undefined) =>
		Boolean(
			parts?.text.includes(hostOutdated) &&
				parts.text.includes(t("agents.nativeChat.rehost.interrupts")) &&
				parts.rehost &&
				parts.send?.disabled === true,
		);
	const workParts = () =>
		column(id).conversation
			? composerParts(column(id).conversation as HTMLElement)
			: undefined;
	// The pane first: showing it sizes the agent's terminal to the pane, as
	// it always does, and the Work detail never changes that size after.
	setNativeAgentView(id, "conversation");
	useWindowSidebarStore.getState().setTab("spaces");
	await waitFor(
		"The pane's Conversation view did not offer the rehost",
		() => offered(paneConversation()),
		60_000,
		() => ({ ...describe(id), pane: paneConversation()?.text ?? null }),
	);
	await captureBoth(step, "host-outdated-pane", () => ({
		working: working(id),
	}));
	useWindowSidebarStore.getState().setTab("work");
	await waitFor(
		"The Work detail did not offer the rehost",
		() => offered(workParts()),
		30_000,
		() => describe(id),
	);
	await captureBoth(step, "host-outdated", () => ({
		working: working(id),
		sendEnabled: column(id).send?.disabled === false,
		draft: column(id).input?.value,
	}));
	// The real rehost, through the agent's pane: this Host already runs the
	// current build, so the transaction replaces nothing and the turn runs on.
	const paneId = getDockview(useStore.getState().activeSpaceId)?.panels.find(
		(panel) => agentIdFromPaneParameters(panel.params) === id,
	)?.id;
	check(paneId, "The agent has no pane in the active Space");
	workParts()?.rehost?.click();
	const rehostStarted = paneActionPending(paneId, "rehost");
	const rehostAt = performance.now();
	await waitFor(
		"The rehost did not settle",
		() => !paneActionPending(paneId, "rehost"),
		60_000,
		() => describe(id),
	);
	const rehostMs = Math.round(performance.now() - rehostAt);
	// The strip renders a failure after the promise settles.
	await new Promise((done) => setTimeout(done, 500));
	check(!workParts()?.alert, `The rehost failed: ${workParts()?.alert}`);
	const afterRehost = useStore
		.getState()
		.agents.find((candidate) => candidate.id === id)?.runtimeBinding;
	check(
		afterRehost?.runtime === "hmux_managed_v1" &&
			afterRehost.sessionId === binding.sessionId &&
			working(id),
		`A same-build rehost replaced the agent: ${JSON.stringify(describe(id))}`,
	);
	check(rehostStarted, "The rehost button did not start the pane's rehost");
	const rehost = {
		started: rehostStarted,
		ms: rehostMs,
		turnRanOn: working(id),
	};
	// Once the Host takes a message while the agent works, Send opens.
	hostRestored();
	await waitFor(
		"Send did not open while the agent works",
		() => column(id).send?.disabled === false,
		10_000,
		() => describe(id),
	);
	await captureBoth(step, "working", () => ({
		sendEnabled: column(id).send?.disabled === false,
		working: working(id),
		rehost,
	}));

	// Each queues at the end of the conversation, below the ones before it;
	// the composer is just the field, open for the next.
	const refusal = () =>
		column(id).composer?.querySelector('[role="alert"]')?.textContent;
	for (const [index, text] of fixture.working.queued.entries()) {
		if (index === 0) submitFirst();
		else {
			const submit = type(id, text, "click");
			await waitFor(
				`Send did not open for queued message ${index + 1}`,
				() => column(id).send?.disabled === false,
				10_000,
				() => describe(id),
			);
			submit();
		}
		await waitFor(
			`Message ${index + 1} did not queue`,
			() =>
				Boolean(refusal()) ||
				(column(id).transcript.split(queuedCaption).length === index + 2 &&
					inOrder(id, fixture.working.queued.slice(0, index + 1))),
			30_000,
			() => describe(id),
		);
		if (refusal()) {
			throw new Error(
				`The send was refused: ${JSON.stringify(await refusalFacts(id))}`,
			);
		}
		check(working(id), "The turn ended before the messages queued");
		check(
			column(id).input?.value === "" && !column(id).status,
			`The composer kept the queued message: ${JSON.stringify(describe(id))}`,
		);
		// A person takes longer than this to type the next one.
		await new Promise((done) => setTimeout(done, 1_000));
	}
	await captureBoth(step, "queued", () => ({ working: working(id) }));
	await step({ release: "working-turn" });

	// The agent took them up at its next step and answered them.
	const answer = fixture.working.answer.split("`").join("");
	await waitFor(
		"The agent did not take up the queued messages",
		() =>
			!working(id) &&
			inOrder(id, [...fixture.working.queued, answer]) &&
			!column(id).transcript.includes(queuedCaption),
		180_000,
		() => describe(id),
	);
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
	// Enter never reaches the provider's dialog.
	type(id, fixture.approval.prompt, "click")();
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
			column(id).status === t("agents.nativeChat.reason.request"),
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
