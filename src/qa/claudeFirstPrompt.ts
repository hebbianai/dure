import { spawnAgent } from "@/lib/cli/cliServer";
import { t } from "@/lib/i18n";
import { homeDir, readFile } from "@/lib/ipc";
import { qaLog } from "@/lib/qa/qaLog";
import { useStore } from "@/store";

/** What claude-first-prompt-home-setup.mjs wrote. */
interface Fixture {
	project: string;
	brief: string;
}

function check(condition: unknown, message: string): asserts condition {
	if (!condition) throw new Error(message);
}

/** A fresh home raises the first-run tooling notice; close it the way a
 * person would. */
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
	ready: () => boolean | Promise<boolean>,
	timeoutMs: number,
	describe: () => object = () => ({}),
) {
	const deadline = performance.now() + timeoutMs;
	while (!(await ready())) {
		if (performance.now() >= deadline) {
			throw new Error(`${message}: ${JSON.stringify(describe())}`);
		}
		dismissNotices();
		await new Promise((done) => setTimeout(done, 100));
	}
}

async function exists(path: string) {
	try {
		await readFile(path);
		return true;
	} catch {
		return false;
	}
}

/** Inside the real App in WKWebView: a real Claude Code agent is started
 * with a brief the way `dure run` starts one, and its first turn ends. The
 * client checks what Claude sent and which process lines carried the brief. */
async function run(report: (phase: string, facts?: object) => void) {
	const home = await homeDir();
	check(
		home.includes("/dure-claude-first-prompt.") && home.endsWith("/home"),
		"Claude first prompt QA escaped its disposable HOME",
	);
	const fixture = JSON.parse(
		(await readFile(`${home}/claude-first-prompt-fixture.json`)).content,
	) as Fixture;
	await waitFor(
		"The agent registry did not hydrate",
		() => useStore.persist.hasHydrated(),
		30_000,
	);
	useStore.setState({
		projects: [
			{
				id: "qa-first-prompt-project",
				name: "release-tools",
				path: fixture.project,
				kind: "local",
				isRepo: false,
			},
		],
	});
	await waitFor(
		"The stand-in API did not start",
		() => exists(`${home}/claude-first-prompt-api-ready`),
		180_000,
	);
	report("spawning");
	const calledAt = Date.now();
	const agent = await spawnAgent({
		project: "qa-first-prompt-project",
		provider: "claude",
		name: "release-check",
		prompt: fixture.brief,
		useWorktree: false,
	});
	report("spawned", {
		calledAt,
		returnedAt: Date.now(),
		agentId: agent.id,
		sessionId: agent.sessionId,
	});
	const runtime = () =>
		useStore.getState().sessionAgentRuntimeState[agent.sessionId];
	await waitFor(
		"Claude's first turn did not end",
		() => Number(runtime()?.turnCompletedCount ?? 0) > 0,
		90_000,
		() => ({ runtime: runtime() ?? null }),
	);
	report("done", { runtime: runtime() });
}

export async function runClaudeFirstPromptProbe() {
	const proof = new URLSearchParams(location.search).get("qaClaudeFirstPrompt");
	if (!import.meta.env.DEV || !proof) return;
	const report = (phase: string, facts: object = {}) =>
		qaLog(`claude-first-prompt-${phase}`, { proof, ...facts });
	try {
		report("started");
		await run(report);
	} catch (error) {
		report("failed", {
			error: error instanceof Error ? error.message : String(error),
		});
	}
}
