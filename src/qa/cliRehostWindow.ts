import { subscribeDureAgentRuntimeChanges } from "@/lib/ipc/dureAgentRuntimeChanges";
import { t } from "@/lib/i18n";
import { homeDir, readFile } from "@/lib/ipc";
import { qaLog } from "@/lib/qa/qaLog";
import {
	getDockview,
	mountedDockviewEntries,
} from "@/lib/workspace/dock/dockRegistry";
import { durableAppStorage, useStore } from "@/store";

/** Inside the real App in WKWebView (#1097): the client starts a lead Agent
 * and rehosts it twice from the CLI while this window stays off-screen and
 * unfocused. Each rehost must move the window's Agent onto the Session the
 * backend published. The probe also listens to the backend's runtime change
 * feed itself, so the report shows when the backend announced each rehost
 * and when the window moved. */

const REHOSTS = [1, 2] as const;
/** How long the window may take to follow a published rehost. */
const FOLLOW_TIMEOUT_MS = 30_000;

interface SessionRef {
	readonly sessionId: string;
	readonly workspaceId: string;
}

function check(condition: unknown, message: string): asserts condition {
	if (!condition) throw new Error(message);
}

const sleep = (ms: number) => new Promise((done) => setTimeout(done, ms));

async function waitFor(
	message: string,
	ready: () => boolean,
	timeoutMs: number,
) {
	const deadline = performance.now() + timeoutMs;
	while (!ready()) {
		check(performance.now() < deadline, message);
		dismissNotices();
		await sleep(50);
	}
}

/** A fresh home raises a first-run notice and the getting-started guide. */
function dismissNotices() {
	for (const button of document.querySelectorAll<HTMLButtonElement>(
		`section > div > button[aria-label="${t("common.close")}"]`,
	)) {
		button.click();
	}
	for (const [, api] of mountedDockviewEntries()) {
		for (const panel of api.panels) {
			if (panel.api.component === "onboarding") panel.api.close();
		}
	}
}

async function readText(path: string): Promise<string | undefined> {
	try {
		return (await readFile(path)).content;
	} catch {
		return undefined;
	}
}

async function waitForFile(path: string, message: string, timeoutMs = 600_000) {
	const deadline = performance.now() + timeoutMs;
	for (;;) {
		const text = await readText(path);
		if (text !== undefined) return text;
		check(performance.now() < deadline, message);
		dismissNotices();
		await sleep(100);
	}
}

function leadSession(agentId: string): SessionRef | undefined {
	const agent = useStore.getState().agents.find((each) => each.id === agentId);
	const binding = agent?.runtimeBinding;
	return binding?.runtime === "hmux_managed_v1" &&
		agent?.sessionId === binding.sessionId
		? { sessionId: binding.sessionId, workspaceId: binding.workspaceId }
		: undefined;
}

const same = (a: SessionRef | undefined, b: SessionRef) =>
	a?.sessionId === b.sessionId && a.workspaceId === b.workspaceId;

/** When the backend announced each Agent, and when the window's lead moved
 * to each Session, in wall-clock milliseconds the client shares. */
const announcements: { at: number; agentIds: string[] }[] = [];
const moves: { at: number; session: SessionRef | undefined }[] = [];
const warnings: string[] = [];

async function listen(leadAgentId: string) {
	const subscription = await subscribeDureAgentRuntimeChanges(
		"local",
		(event) => {
			if (event.kind === "changed") {
				announcements.push({ at: Date.now(), agentIds: event.agentIds });
			} else {
				announcements.push({ at: Date.now(), agentIds: [event.kind] });
			}
		},
	);
	check(subscription, "The backend has no runtime change feed");
	let last = leadSession(leadAgentId);
	moves.push({ at: Date.now(), session: last });
	useStore.subscribe(() => {
		const current = leadSession(leadAgentId);
		if (current?.sessionId !== last?.sessionId) {
			last = current;
			moves.push({ at: Date.now(), session: current });
		}
	});
	const warn = console.warn.bind(console);
	console.warn = (...args: unknown[]) => {
		warnings.push(args.map(String).join(" ").slice(0, 400));
		if (warnings.length > 12) warnings.shift();
		warn(...args);
	};
}

async function run(report: (phase: string, facts?: object) => void) {
	const home = await homeDir();
	check(
		home.includes("/dure-cli-rehost-window.") && home.endsWith("/home"),
		"CLI rehost QA escaped its disposable HOME",
	);
	await waitFor(
		"The store did not hydrate",
		() => useStore.persist.hasHydrated(),
		60_000,
	);
	await waitFor(
		"The workspace did not mount",
		() => Boolean(getDockview(useStore.getState().activeSpaceId)),
		60_000,
	);
	useStore.setState((state) => ({
		notifyPrefs: { ...state.notifyPrefs, enabled: false, appIconBadge: false },
	}));
	useStore.getState().setUiPrefs({ onboardingDismissed: true });
	await durableAppStorage.flush();
	report("ready", { load: crypto.randomUUID(), focused: document.hasFocus() });

	const { leadAgentId } = JSON.parse(
		await waitForFile(`${home}/lead-started.json`, "The lead was not started"),
	) as { leadAgentId: string };
	await waitFor(
		"The window never bound the lead's Session",
		() => Boolean(leadSession(leadAgentId)),
		180_000,
	);
	await listen(leadAgentId);
	report("lead", {
		session: leadSession(leadAgentId),
		focused: document.hasFocus(),
	});

	let since = Date.now();
	for (const step of REHOSTS) {
		const published = JSON.parse(
			await waitForFile(
				`${home}/rehosted-${step}.json`,
				`Rehost ${step} was not run`,
			),
		) as { session: SessionRef; returnedAt: number };
		await waitFor(
			`The window stayed off rehost ${step}'s Session`,
			() => same(leadSession(leadAgentId), published.session),
			FOLLOW_TIMEOUT_MS,
		);
		const moved = moves.find(
			(move) => move.session && same(move.session, published.session),
		);
		const announced = announcements.find(
			(each) => each.at >= since && each.agentIds.includes(leadAgentId),
		);
		since = Date.now();
		report(`moved-${step}`, {
			session: leadSession(leadAgentId),
			focused: document.hasFocus(),
			movedAt: moved?.at ?? null,
			announcedAt: announced?.at ?? null,
			cliReturnedAt: published.returnedAt,
		});
	}
	report("done", { announcements, moves, focused: document.hasFocus() });
}

export async function runCliRehostWindowProbe() {
	const proof = new URLSearchParams(location.search).get("qaCliRehostWindow");
	if (!import.meta.env.DEV || !proof) return;
	const report = (phase: string, facts: object = {}) =>
		qaLog(`cli-rehost-window-${phase}`, { proof, ...facts });
	try {
		report("started");
		await run(report);
	} catch (error) {
		report("failed", {
			error: error instanceof Error ? error.message : String(error),
			announcements,
			moves,
			warnings,
		});
	}
}
