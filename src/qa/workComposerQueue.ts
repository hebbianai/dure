import { spawnAgent } from "@/lib/cli/cliServer";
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
	approval: { prompt: string; typed: string; after: string };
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
		send: composer?.querySelector<HTMLButtonElement>(
			`button[type="submit"][title=${JSON.stringify(t("agents.chat.send"))}]`,
		),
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
	const { transcript, composer, status } = column(agentId);
	return {
		runtime: runtimeOf(agentId),
		transcript: transcript.slice(-600),
		composer: composer?.textContent?.slice(-300) ?? null,
		status,
	};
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

/** Holds one state for a light and a dark capture. */
async function captureBoth(
	home: string,
	phase: string,
	report: Report,
	facts: () => object,
) {
	for (const theme of ["light", "dark"] as const) {
		await holdTheme(theme);
		report(`${phase}-${theme}`, {
			dark: document.documentElement.classList.contains("dark"),
			...facts(),
		});
		await marker(home, `work-composer-queue-captured-${phase}-${theme}`);
	}
}

/** Inside the real App in WKWebView: a real Claude Code agent, started the
 * way `dure runs` starts one, takes a message from the Work detail while it
 * works, then asks to run a command, which the Work detail answers from its
 * approval card while typed text waits in the composer. */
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
	useStore.setState({
		projects: [
			{
				id: "qa-composer-project",
				name: "release-tools",
				path: fixture.project,
				kind: "local",
				isRepo: false,
			},
		],
	});
	await marker(home, "work-composer-queue-api-ready");
	await holdTheme("light");
	const agent = await spawnAgent({
		project: "qa-composer-project",
		provider: "claude",
		name: "release-walkthrough",
		prompt: fixture.working.prompt,
		useWorktree: false,
	});
	useWindowSidebarStore.getState().setTab("work");
	useWorkViewStore.getState().select(agent.id);
	const id = agent.id;
	const binding = useStore
		.getState()
		.agents.find((candidate) => candidate.id === id)?.runtimeBinding;
	check(binding?.runtime === "hmux_managed_v1", "The agent is not managed");
	report("started", {
		session: { sessionId: binding.sessionId, workspaceId: binding.workspaceId },
	});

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
	await captureBoth(home, "working", report, () => ({
		sendEnabled: column(id).send?.disabled === false,
		working: working(id),
	}));

	// Queued in the composer while the turn goes on.
	submitQueued();
	const queuedReason = t("agents.nativeChat.reason.queued");
	await waitFor(
		"The message did not queue",
		() =>
			column(id).status === queuedReason &&
			Boolean(column(id).composer?.textContent?.includes(fixture.working.queued)),
		30_000,
		() => describe(id),
	);
	check(working(id), "The turn ended before the message queued");
	check(
		!column(id).transcript.includes(fixture.working.queued),
		"The queued message showed in the conversation before the agent took it up",
	);
	await captureBoth(home, "queued", report, () => ({
		status: column(id).status,
		working: working(id),
	}));

	// The agent took it up at its next step and answered it.
	const answer = fixture.working.answer.split("`").join("");
	await waitFor(
		"The agent did not take up the queued message",
		() =>
			!working(id) &&
			column(id).transcript.includes(fixture.working.queued) &&
			column(id).transcript.includes(answer) &&
			!column(id).composer?.textContent?.includes(fixture.working.queued),
		180_000,
		() => describe(id),
	);
	await captureBoth(home, "taken-up", report, () => ({
		status: column(id).status ?? null,
	}));

	// A command to approve: the card answers it, typed text never reaches it.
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
			column(id).status === t("agents.nativeChat.reason.approval"),
		`The composer stayed open during the approval: ${JSON.stringify(describe(id))}`,
	);
	await captureBoth(home, "approval", report, () => ({
		status: column(id).status,
		draft: column(id).input?.value,
	}));
	const allow = [
		...(column(id).conversation?.querySelectorAll("button") ?? []),
	].find((button) => button.textContent?.trim() === t("agents.chat.allow"));
	check(allow, "The approval card has no Allow");
	allow.click();
	await waitFor(
		"The approved command did not finish its turn",
		() => !working(id) && column(id).transcript.includes(fixture.approval.after),
		180_000,
		() => describe(id),
	);
	report("done");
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
