import { useSyncExternalStore } from "react";
import { createRoot } from "react-dom/client";
import { AgentChatSurface } from "@/components/agents/chat/AgentChatSurface";
import { useChatLaunchSelectionOwner } from "@/components/agents/chat/useChatLaunchSelectionOwner";
import type { ChatTurnFailureRecovery } from "@/components/agents/chat/ChatTurnFailureActions";
import { useChatContentTypography } from "@/components/agents/chat/useChatContentTypography";
import { chatSignInLabel } from "@/lib/agents/chat/chatSignIn";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationContract";
import type { TurnFailureReason } from "@/lib/agents/chat/turnFailureReason";
import { t } from "@/lib/i18n";
import { homeDir } from "@/lib/ipc";
import { qaLog } from "@/lib/qa/qaLog";
import {
	qaChatSessionView,
	qaLaunchSelection,
} from "@/qa/chatSessionViewFixture";
import { capturePhases, check, tokenColor, waitFor } from "@/qa/probeSteps";
import { useStore } from "@/store";

/** A Chat turn that failed, for each cause Claude reports, drawn by the real
 * chat surface on the real tokens in WKWebView: the transcript's sentence
 * with Claude's own words beneath it, and the composer's offer of what to do.
 * Claude's words are the ones Claude Code 2.1.234 wrote for each failure
 * (#1230). The session view is a fixture: no backend or provider runs. */

const identity = {
	agentId: "qa-turn-failure",
	backendProfileId: "local",
	interactionSessionId: "qa-turn-failure-conversation",
};
const PROMPT = "qa-turn-failure-prompt";
const ASK = "Summarize what changed in the release notes since last week.";
// The pane's own surface: it owns the launch selection the failure's
// "Choose another model…" opens.
const launchSelection = qaLaunchSelection("qa-turn-failure");
const FAILURE_ITEM = "qa-turn-failed";

interface Scenario {
	readonly name: string;
	readonly reason: TurnFailureReason;
	/** Claude's class and the failed request's HTTP status, when recorded. */
	readonly cause?: {
		error: string | null;
		status: number | null;
		requiredRuntimeVersion?: string;
	};
	readonly words?: string;
	readonly recovery?: ChatTurnFailureRecovery;
}

const SCENARIOS: readonly Scenario[] = [
	{
		name: "runtime-outdated",
		reason: "provider_error",
		cause: { error: "unknown", status: 400, requiredRuntimeVersion: "2.1.290" },
		words:
			"API Error: 400 Claude Code 2.1.234 does not support this model; version 2.1.290 or newer is required. Run 'claude update', or update the Claude desktop app, then try again.",
	},
	{
		name: "refused",
		reason: "provider_error",
		cause: { error: "unknown", status: 400 },
		words: "API Error: 400 messages: text content blocks must be non-empty",
	},
	{
		name: "model-unavailable",
		reason: "provider_error",
		cause: { error: "model_not_found", status: 404 },
		words:
			"There's an issue with the selected model (claude-qa-preview). It may not exist or you may not have access to it.",
	},
	{
		name: "connection-lost",
		reason: "provider_error",
		cause: { error: "server_error", status: null },
		words: "API Error: Connection dropped (ECONNRESET)",
	},
	{
		name: "overloaded",
		reason: "provider_error",
		cause: { error: "server_error", status: 529 },
		words:
			"API Error: 529 Overloaded. This is a server-side issue, usually temporary — try again in a moment. If it persists, check your inference gateway (gateway.example.internal:8443).",
	},
	{
		name: "signed-out",
		reason: "authentication_failed",
		cause: { error: "authentication_failed", status: 401 },
		words:
			"Failed to authenticate. API Error: 401 OAuth token has expired. Please obtain a new token or refresh your existing token.",
		recovery: { manageAccounts: () => {}, signIn: { label: chatSignInLabel("claude", { name: "work" }, "build-box"), run: () => {} } },
	},
	// A backend from before the cause was recorded: Dure's sentence alone.
	{ name: "no-cause", reason: "provider_error" },
];

function row(
	sequence: number,
	itemId: string,
	body: AgentTimelineRowV1["item"]["body"],
): AgentTimelineRowV1 {
	return {
		cursor: { epoch: "qa-timeline", sequence },
		item: {
			itemId,
			turnId: null,
			clientMessageId: PROMPT,
			providerMessageId: null,
			createdAtMs: Date.now() - 60_000 + sequence,
			body,
		},
	};
}

/** The rows the backend records for one failed turn: its start, the prompt,
 * Claude's cause and words, then the failure. The model catalog Claude
 * reported earlier gives the composer its model picker. */
function rows(scenario: Scenario): AgentTimelineRowV1[] {
	return [
		row(1, "qa-ready", {
			type: "lifecycle",
			state: "session_ready",
			detail: null,
		}),
		row(2, "qa-catalog", {
			type: "provider_evidence",
			namespace: "provider.claude",
			kind: "provider_catalog",
			value: {
				models: [
					{ value: "claude-qa-preview", displayName: "QA Preview" },
					{ value: "claude-qa-stable", displayName: "QA Stable" },
				],
			},
		}),
		row(3, "qa-start", {
			type: "lifecycle",
			state: "turn_started",
			detail: null,
		}),
		row(4, "qa-ask", {
			type: "message",
			role: "user",
			markdown: ASK,
		}),
		...(scenario.cause
			? [
					row(5, "qa-cause", {
						type: "provider_evidence",
						namespace: "provider.claude",
						kind: "turn_failure_cause",
						value: scenario.cause,
					}),
				]
			: []),
		...(scenario.words
			? [
					row(6, "qa-words", {
						type: "error",
						code: "provider_assistant_error",
						message: scenario.words,
					}),
				]
			: []),
		row(7, FAILURE_ITEM, {
			type: "lifecycle",
			state: "turn_failed",
			detail: scenario.reason,
		}),
	];
}

function sessionView(scenario: Scenario): AgentChatSessionView {
	return qaChatSessionView({
		identity,
		rows: rows(scenario),
		latestFailure: {
			itemId: FAILURE_ITEM,
			createdAtMs: 7,
			reason: scenario.reason,
			userInput: ASK,
		},
	});
}

let current = SCENARIOS[0]!;
const listeners = new Set<() => void>();
function show(scenario: Scenario) {
	current = scenario;
	for (const listener of listeners) listener();
}

function ProbeSurface() {
	const scenario = useSyncExternalStore(
		(listener) => {
			listeners.add(listener);
			return () => listeners.delete(listener);
		},
		() => current,
	);
	const typography = useChatContentTypography();
	const session = sessionView(scenario);
	const { launchSelection: pills } = useChatLaunchSelectionOwner(session, {
		agentId: session.draftIdentity.agentId,
		launch: launchSelection,
		busy: false,
	});
	return (
		<div
			data-qa-turn-failure
			className="fixed inset-0 z-[2147483647] flex flex-col"
			style={{ background: typography.background }}
		>
			<AgentChatSurface
				session={session}
				typography={typography}
				launchSelection={pills}
				recovery={scenario.recovery}
			/>
		</div>
	);
}

const color = (element: Element | null | undefined) =>
	element ? getComputedStyle(element).color : null;

/** What the failed turn shows, measured the way a person sees it. */
function failureFacts() {
	const surface = document.querySelector("[data-qa-turn-failure]");
	const footer = surface?.querySelector<HTMLElement>(
		"[data-agent-failed-turn]",
	);
	check(surface && footer, "The failed turn's box is missing");
	const sentence = footer.querySelector("[role=status]");
	const icon = footer.querySelector("[data-slot=wait-bar-icon]");
	const detail = footer.querySelector("[data-selectable]");
	const actions = footer.querySelector("[data-turn-failure-actions]");
	const buttons = Array.from(actions?.querySelectorAll("button") ?? []);
	const prompt = surface.querySelector("article");
	return {
		dark: document.documentElement.classList.contains("dark"),
		tokens: {
			destructive: tokenColor(footer, "text-status-error"),
			foreground: tokenColor(footer, "text-foreground"),
			muted: tokenColor(footer, "text-muted-foreground"),
		},
		sentence: sentence?.textContent ?? null,
		sentenceColor: color(sentence),
		iconColor: color(icon),
		detail: detail?.textContent ?? null,
		detailColor: color(detail),
		detailSelectable: detail?.hasAttribute("data-selectable") ?? false,
		// Claude's words appear once: under the sentence, not as an alert too.
		wordsShown: current.words
			? (surface.textContent ?? "").split(current.words).length - 1
			: 0,
		// What to do next sits under the sentence; the composer repeats none
		// of it.
		actions: buttons.map((button) => button.textContent ?? ""),
		actionColors: buttons.map(color),
		actionFontSizes: buttons.map((button) =>
			Number.parseFloat(getComputedStyle(button).fontSize),
		),
		bodyFontSize: prompt
			? Number.parseFloat(getComputedStyle(prompt).fontSize)
			: null,
		composerAlerts: surface.querySelectorAll("[data-slot=alert]").length,
		expected: {
			runtimeOutdated: t("agents.chat.turnFailure.runtimeOutdated"),
			checkForUpdates: t("settings.general.appUpdates.check"),
			refused: t("agents.chat.turnFailure.requestRejected"),
			modelUnavailable: t("agents.chat.turnFailure.modelUnavailable"),
			connectionLost: t("agents.chat.turnFailure.connectionLost"),
			providerUnavailable: t("agents.chat.turnFailure.providerUnavailable"),
			authenticationFailed: t("agents.chat.turnFailure.authenticationFailed"),
			providerError: t("agents.chat.turnFailure.providerError"),
			chooseModel: t("agents.chat.recovery.chooseModel"),
			signIn: chatSignInLabel("claude", { name: "work" }, "build-box"),
			tryAgain: t("common.retry"),
			goOn: t("agents.chat.recovery.goOn"),
			manageAccounts: t("agents.chat.recovery.manageAccounts"),
			words: current.words ?? null,
		},
	};
}

async function run(report: (phase: string, facts?: object) => void) {
	const home = await homeDir();
	check(
		home.includes("/dure-chat-turn-failure.") && home.endsWith("/home"),
		"Turn failure QA escaped its disposable HOME",
	);
	await waitFor("The store did not hydrate", () =>
		useStore.persist.hasHydrated(),
	);
	const element = document.createElement("div");
	document.body.append(element);
	createRoot(element).render(<ProbeSurface />);
	await capturePhases(
		home,
		"chat-turn-failure",
		report,
		SCENARIOS.map((scenario) => ({
			name: scenario.name,
			show: () => show(scenario),
			facts: failureFacts,
		})),
	);
}

export async function runChatTurnFailureProbe() {
	const proof = new URLSearchParams(location.search).get("qaChatTurnFailure");
	if (!import.meta.env.DEV || !proof) return;
	const report = (phase: string, facts: object = {}) =>
		qaLog(`chat-turn-failure-${phase}`, { proof, ...facts });
	try {
		await run(report);
	} catch (error) {
		report("failed", {
			error: error instanceof Error ? error.message : String(error),
		});
	}
}
