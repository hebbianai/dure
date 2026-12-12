import { useSyncExternalStore } from "react";
import { createRoot } from "react-dom/client";
import { AgentChatSurface } from "@/components/agents/chat/AgentChatSurface";
import { useChatContentTypography } from "@/components/agents/chat/useChatContentTypography";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import type {
	AgentTimelineActiveTurnV1,
	AgentTimelineRowV1,
} from "@/lib/agents/chat/agentConversationContract";
import { t } from "@/lib/i18n";
import { homeDir } from "@/lib/ipc";
import { qaLog } from "@/lib/qa/qaLog";
import { qaChatSessionView } from "@/qa/chatSessionViewFixture";
import { capturePhases, check, tokenColor, waitFor } from "@/qa/probeSteps";
import { useStore } from "@/store";

/** A Claude Chat conversation whose messages Claude has and has not taken up
 * yet (#1135), drawn by the real chat surface on the real tokens in
 * WKWebView: the turn's own message held behind Claude's own work, two
 * steers held behind a running tool call, and the turn once Claude took its
 * message up. The rows are what the backend records; no backend, provider or
 * submission runs. */

const identity = {
	agentId: "qa-held-prompt",
	backendProfileId: "local",
	interactionSessionId: "qa-held-prompt-conversation",
};
const EARLIER = { turnId: "qa-turn-1", clientMessageId: "qa-prompt-1" };
const RUNNING: AgentTimelineActiveTurnV1 = {
	turnId: "qa-turn-2",
	clientMessageId: "qa-prompt-2",
};
const STEERS = ["qa-steer-1", "qa-steer-2"] as const;

type Body = AgentTimelineRowV1["item"]["body"];
type Ids = { turnId: string | null; clientMessageId: string | null };

/** A conversation's rows, stamped as recorded `secondsAgo` before `now`. */
function rows(
	now: number,
	entries: ReadonlyArray<
		readonly [secondsAgo: number, body: Body, ids?: Partial<Ids>]
	>,
): AgentTimelineRowV1[] {
	return entries.map(([secondsAgo, body, ids], index) => ({
		cursor: { epoch: "qa-timeline", sequence: index + 1 },
		item: {
			itemId: `qa-row-${index + 1}`,
			turnId: ids?.turnId ?? null,
			clientMessageId: ids?.clientMessageId ?? null,
			providerMessageId: null,
			createdAtMs: now - secondsAgo * 1_000,
			body,
		},
	}));
}

const lifecycle = (
	state: "session_ready" | "turn_started" | "turn_completed",
): Body => ({ type: "lifecycle", state, detail: null });
const user = (markdown: string): Body => ({
	type: "message",
	role: "user",
	markdown,
});
const assistant = (markdown: string): Body => ({
	type: "message",
	role: "assistant",
	markdown,
});
/** What the backend records about a prompt Claude held (`prompt_state`). */
const promptState = (state: "waiting" | "started"): Body => ({
	type: "provider_evidence",
	namespace: "provider.claude",
	kind: "prompt_state",
	value: { state },
});

const ASK_EARLIER =
	"Run the build in the background and tell me when it is done.";
const ANSWER_EARLIER =
	"Started the build in the background. I will report back when it finishes.";
const ASK = "Also bump the version in `package.json` to 2.4.0.";
const ASK_TESTS = "Run the full test suite and fix whatever fails.";
const STEER_TEXT = [
	"Skip the end-to-end suite for now.",
	"Post a short summary here when it passes.",
];

function earlierTurn() {
	return [
		[600, lifecycle("session_ready")],
		[300, lifecycle("turn_started"), EARLIER],
		[300, user(ASK_EARLIER), EARLIER],
		[296, assistant(ANSWER_EARLIER), EARLIER],
		[296, lifecycle("turn_completed"), EARLIER],
	] as const;
}

/** The turn's own message, held while Claude reports on its background
 * build; once `takenUp`, Claude has started it. */
function heldTurn(now: number, takenUp: boolean) {
	return rows(now, [
		...earlierTurn(),
		[42, lifecycle("turn_started"), RUNNING],
		[42, user(ASK), RUNNING],
		[41, promptState("waiting"), RUNNING],
		...(takenUp ? ([[3, promptState("started"), RUNNING]] as const) : []),
	]);
}

/** Two steers held while a test run blocks Claude's turn. */
function heldSteers(now: number) {
	const steer = (index: 0 | 1) => ({
		turnId: RUNNING.turnId,
		clientMessageId: STEERS[index],
	});
	return rows(now, [
		...earlierTurn(),
		[95, lifecycle("turn_started"), RUNNING],
		[95, user(ASK_TESTS), RUNNING],
		[92, assistant("Running the suite now."), RUNNING],
		[
			90,
			{
				type: "tool",
				toolCallId: "qa-tests",
				name: "Bash",
				state: "running",
				input: { command: "pnpm test", description: "Run the test suite" },
				output: null,
			},
			RUNNING,
		],
		[64, user(STEER_TEXT[0] ?? ""), steer(0)],
		[63, promptState("waiting"), steer(0)],
		[18, user(STEER_TEXT[1] ?? ""), steer(1)],
		[17, promptState("waiting"), steer(1)],
	]);
}

const SCENES: ReadonlyArray<
	readonly [name: string, rows: (now: number) => AgentTimelineRowV1[]]
> = [
	["held-turn", (now) => heldTurn(now, false)],
	["held-steers", heldSteers],
	["taken-up", (now) => heldTurn(now, true)],
];

function sessionView(rowsNow: AgentTimelineRowV1[]): AgentChatSessionView {
	return qaChatSessionView({ identity, rows: rowsNow, activeTurn: RUNNING });
}

let current = sessionView(heldTurn(Date.now(), false));
const listeners = new Set<() => void>();
function show(scene: (now: number) => AgentTimelineRowV1[]) {
	current = sessionView(scene(Date.now()));
	for (const listener of listeners) listener();
}

function ProbeSurface() {
	const session = useSyncExternalStore(
		(listener) => {
			listeners.add(listener);
			return () => listeners.delete(listener);
		},
		() => current,
	);
	const typography = useChatContentTypography();
	return (
		<div
			data-qa-held-prompt
			className="fixed inset-0 z-[2147483647] flex flex-col"
			style={{ background: typography.background }}
		>
			<AgentChatSurface session={session} typography={typography} />
		</div>
	);
}

/** Each person's message as drawn, and what the running turn's line says. */
function transcriptFacts() {
	const surface = document.querySelector("[data-qa-held-prompt]");
	check(surface, "The chat surface is missing");
	const bubbles = Array.from(
		surface.querySelectorAll<HTMLElement>("article[data-frame]"),
	).map((bubble) => {
		const style = getComputedStyle(bubble);
		const words = bubble.querySelector(":scope > span:last-child") ?? bubble;
		return {
			text: bubble.textContent ?? "",
			frame: bubble.dataset.frame ?? null,
			color: style.color,
			wordsOpacity: getComputedStyle(words).opacity,
			border: style.borderTopWidth,
			background: style.backgroundColor,
		};
	});
	return {
		dark: document.documentElement.classList.contains("dark"),
		bubbles,
		shimmering: Array.from(surface.querySelectorAll(".chat-shimmer")).map(
			(line) => line.textContent ?? "",
		),
		tokens: {
			foreground: tokenColor(surface, "text-foreground"),
			muted: tokenColor(surface, "text-muted-foreground"),
		},
		expected: {
			queued: t("agents.chat.queuedInput"),
			responding: t("agents.chat.streaming"),
			ask: ASK,
			askTests: ASK_TESTS,
			askEarlier: ASK_EARLIER,
			steers: STEER_TEXT,
		},
	};
}

async function run(report: (phase: string, facts?: object) => void) {
	const home = await homeDir();
	check(
		home.includes("/dure-chat-held-prompt.") && home.endsWith("/home"),
		"Held prompt QA escaped its disposable HOME",
	);
	await waitFor("The store did not hydrate", () =>
		useStore.persist.hasHydrated(),
	);
	const element = document.createElement("div");
	document.body.append(element);
	createRoot(element).render(<ProbeSurface />);
	await capturePhases(
		home,
		"chat-held-prompt",
		report,
		SCENES.map(([name, scene]) => ({
			name,
			show: () => show(scene),
			facts: transcriptFacts,
		})),
	);
}

export async function runChatHeldPromptProbe() {
	const proof = new URLSearchParams(location.search).get("qaChatHeldPrompt");
	if (!import.meta.env.DEV || !proof) return;
	const report = (phase: string, facts: object = {}) =>
		qaLog(`chat-held-prompt-${phase}`, { proof, ...facts });
	try {
		await run(report);
	} catch (error) {
		report("failed", {
			error: error instanceof Error ? error.message : String(error),
		});
	}
}
