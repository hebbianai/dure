import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { t } from "@/lib/i18n";
import { homeDir } from "@/lib/ipc";
import { readFile } from "@/lib/ipc/files";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { qaLog } from "@/lib/qa/qaLog";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { agentKey } from "@/lib/work/conversationList";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** What work-file-links-home-setup.mjs wrote: ended Claude agents whose
 * last answers name one or two files, many, and none. */
interface Fixture {
	agents: Agent[];
	few: string;
	many: string;
	none: string;
}

function check(condition: unknown, message: string): asserts condition {
	if (!condition) throw new Error(message);
}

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

const painted = () =>
	new Promise((done) =>
		requestAnimationFrame(() => requestAnimationFrame(done)),
	);

function conversation(key: string): HTMLElement | null {
	return document.querySelector<HTMLElement>(
		`[data-work-agent="${CSS.escape(key)}"] [data-slot="work-conversation"]`,
	);
}

/** The file links in the conversation as a person meets them: the words
 * they open, whether they sit in a code span or a code block, and the
 * weight of their words beside the message's own; the web links; and the
 * files the person sent that open from their names. */
function linkFacts(key: string) {
	const root = conversation(key);
	const links = Array.from(
		root?.querySelectorAll<HTMLButtonElement>("button[aria-labelledby]") ?? [],
	);
	// A web link carries the icon of a link that leaves the app; a file
	// link is its words alone.
	const opensFile = (button: Element) => !button.querySelector("svg");
	return {
		webLinks: links.filter((button) => !opensFile(button)).length,
		links: links.filter(opensFile).map((button) => {
			const words = document.getElementById(
				button.getAttribute("aria-labelledby") ?? "",
			);
			const message = button.closest("article") ?? root;
			return {
				text: words?.textContent ?? "",
				code: Boolean(words?.querySelector("code")),
				inBlock: Boolean(button.closest("pre")),
				weight: Number(words ? getComputedStyle(words).fontWeight : 0),
				messageWeight: Number(
					message ? getComputedStyle(message).fontWeight : 0,
				),
			};
		}),
		sent: Array.from(
			root?.querySelectorAll('[data-slot="message-files"] button') ?? [],
			(button) => button.textContent ?? "",
		),
		blocks: Array.from(
			root?.querySelectorAll("pre") ?? [],
			(block) => block.textContent ?? "",
		),
		text: root?.textContent ?? "",
	};
}

function dismissNotices() {
	const close = JSON.stringify(t("common.close"));
	for (const button of document.querySelectorAll<HTMLButtonElement>(
		`section > div > button[aria-label=${close}]`,
	)) {
		button.click();
	}
}

/** Each phase holds until the client has captured the window. */
async function captured(home: string, phase: string) {
	const deadline = performance.now() + 180_000;
	for (;;) {
		dismissNotices();
		try {
			await readFile(`${home}/work-file-links-captured-${phase}`);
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

/** Inside the real App in WKWebView: ended Claude agents' last answers in
 * the Work view, read through the app's own transcript reader, in light and
 * dark. A click is not made: the file window it opens takes the person's
 * focus. */
async function run(report: (phase: string, facts?: object) => void) {
	const home = await homeDir();
	check(
		home.includes("/dure-work-file-links.") && home.endsWith("/home"),
		"Work file links QA escaped its disposable HOME",
	);
	const fixture = JSON.parse(
		(await readFile(`${home}/work-file-links-fixture.json`)).content,
	) as Fixture;
	await waitFor("The agent registry did not hydrate", () =>
		useStore.persist.hasHydrated(),
	);
	useStore.setState((state) => ({
		agents: [...state.agents, ...fixture.agents],
	}));
	useWindowSidebarStore.getState().setTab("work");
	await waitFor(
		"The ended agents did not read Exited",
		() =>
			fixture.agents.every(
				({ id }) => useAgentAttention.getState().displayStates[id] === "exited",
			),
		180_000,
	);
	const phases: [string, string, string][] = [
		["few-light", fixture.few, "To read it next to the diff"],
		["few-dark", fixture.few, "To read it next to the diff"],
		["many-light", fixture.many, "needed no change"],
		["many-dark", fixture.many, "needed no change"],
		["none-light", fixture.none, "for the and/or rules"],
		["none-dark", fixture.none, "for the and/or rules"],
	];
	for (const [phase, key, words] of phases) {
		useWorkConversationStore
			.getState()
			.select(agentKey(LOCAL_BACKEND_PROFILE, key));
		const theme = phase.endsWith("-dark") ? "dark" : "light";
		let steady = 0;
		await waitFor(
			`The ${phase} answer did not show`,
			() => {
				if (useStore.getState().uiPrefs?.theme !== theme) {
					useStore.getState().setUiPrefs({ theme });
				}
				const shown =
					document.documentElement.classList.contains("dark") ===
						(theme === "dark") &&
					Boolean(conversation(key)?.textContent?.includes(words));
				steady = shown ? steady + 1 : 0;
				return steady >= 10;
			},
			90_000,
		);
		dismissNotices();
		await painted();
		report(phase, {
			dark: document.documentElement.classList.contains("dark"),
			...linkFacts(key),
		});
		await captured(home, phase);
	}
	report("done");
}

export async function runWorkFileLinksProbe() {
	const proof = new URLSearchParams(location.search).get("qaWorkFileLinks");
	if (!import.meta.env.DEV || !proof) return;
	const report = (phase: string, facts: object = {}) =>
		qaLog(`work-file-links-${phase}`, { proof, ...facts });
	try {
		report("started");
		await run(report);
	} catch (error) {
		report("failed", {
			error: error instanceof Error ? error.message : String(error),
		});
	}
}
