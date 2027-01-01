import { useEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import { AgentChatSurface } from "@/components/agents/chat/AgentChatSurface";
import { useChatLaunchSelectionOwner } from "@/components/agents/chat/useChatLaunchSelectionOwner";
import type { AgentRuntimeLaunchSelectionView } from "@/lib/agents/agentRuntimeLaunchSelection";
import type { AgentQueuedInputV1, AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationContract";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import { setLang, t } from "@/lib/i18n";
import type { DureAgentRuntimeLaunchSelectionV1 } from "@/lib/ipc/dureAgentRuntime";
import { exposeQaHarnessGlobals } from "@/lib/qa/qaHarnessGlobals";
import { useStore } from "@/store";
import { codexModelCatalog } from "@/test/providerModelCatalogFixtures";
import "@/index.css";

// A Codex or Claude Chat whose runtime takes a pick of its model and effort
// without a restart (#2718). Codex scenes: a pick that waits for the next turn
// between turns (`waiting`), confirmed (`confirmed`), a turn running with the
// effort menu open (`turn`), a pick made during that turn (`turn-picked`), a
// narrow pane (`narrow`), and menus (`menu-model`, `menu-permissions`). Claude
// scenes (`claude-*`): in-session picks that apply from the next step during a
// turn (`claude-turn-menu`, `claude-turn-picked`, `claude-narrow`), between
// turns (`claude-menu`), and confirmed alias + ultracode (`claude-confirmed`).
const scene = new URLSearchParams(location.search).get("scene") ?? "waiting";
const claudeScene = scene.startsWith("claude-");
const contextScene = scene.startsWith("context-");
const wakeScene = scene === "held" || scene.startsWith("continued");
const queueScene = scene.startsWith("queue-");
const turnRunning =
	queueScene ||
	scene.startsWith("turn") ||
	scene === "claude-turn-menu" ||
	scene === "claude-turn-picked" ||
	scene === "claude-narrow";
const narrow = scene === "narrow" || scene === "claude-narrow";
const menuScene = scene.startsWith("menu-") || scene === "claude-menu";
setLang("en");
exposeQaHarnessGlobals(window, useStore, undefined);
// Pro shows the permissions pill, which a turn keeps closed.

const claudeCatalog = [
	{
		value: "opus",
		resolvedModel: "claude-opus-5-6",
		displayName: "Opus",
		supportsEffort: true,
		supportedEffortLevels: ["low", "medium", "high", "xhigh", "max"],
	},
	{
		value: "sonnet",
		resolvedModel: "claude-sonnet-5-6",
		displayName: "Sonnet",
		supportsEffort: true,
		supportedEffortLevels: ["low", "medium", "high", "xhigh", "max"],
	},
	{
		value: "haiku",
		resolvedModel: "claude-haiku-5-5",
		displayName: "Haiku",
		supportsEffort: false,
		supportedEffortLevels: [],
	},
];

const runs = claudeScene
	? { model: "claude-sonnet-5-6", effort: "high" }
	: { model: "gpt-5.6-sol", effort: menuScene ? "ultra" : "high" };
const picked: DureAgentRuntimeLaunchSelectionV1 = claudeScene
	? {
			model:
				scene === "claude-turn-picked" ||
				scene === "claude-narrow" ||
				scene === "claude-confirmed"
					? "opus"
					: "sonnet",
			effort: scene === "claude-confirmed" ? "ultracode" : "high",
			permissionMode: "default",
		}
	: {
			model: "gpt-5.6-sol",
			effort: scene === "turn" || menuScene ? runs.effort : "xhigh",
			permissionMode: "default",
		};
const reported = claudeScene
	? scene === "claude-confirmed"
		? { model: "claude-opus-5-6", effort: "xhigh" }
		: runs
	: scene === "confirmed" || contextScene
		? { ...runs, effort: "xhigh" }
		: runs;

let sequence = 0;
function row(
	itemId: string,
	body: AgentTimelineRowV1["item"]["body"],
	turnId: string | null = null,
): AgentTimelineRowV1 {
	sequence += 1;
	return {
		cursor: { epoch: "fixture", sequence },
		item: {
			itemId,
			turnId,
			clientMessageId: null,
			providerMessageId: null,
			createdAtMs: queueScene
				? Date.now() - 6 * 60_000 + sequence * 1_000
				: Date.UTC(2026, 11, 20, 3, 0, sequence),
			body,
		},
	};
}
const message = (
	itemId: string,
	role: "user" | "assistant",
	markdown: string,
	turnId: string,
) => row(itemId, { type: "message", role, markdown }, turnId);

const namespace = claudeScene ? "provider.claude" : "provider.codex";
const rows: AgentTimelineRowV1[] = [
	row("catalog", {
		type: "provider_evidence",
		namespace,
		kind: "provider_catalog",
		value: { models: claudeScene ? claudeCatalog : codexModelCatalog },
	}),
	message(
		"ask-1",
		"user",
		"Walk the release checklist for 0.2.152 and tell me what is left.",
		"turn-1",
	),
	message(
		"answer-1",
		"assistant",
		"Three items are left: the Linux package smoke, the release notes, and the phone build. The package smoke is the slowest, so I'll start there.",
		"turn-1",
	),
	row("turn-1-settings", {
		type: "provider_evidence",
		namespace,
		kind: claudeScene ? "session_turn_settings" : "turn_settings",
		value: { phase: "ran", ...reported },
	}),
	...(turnRunning
		? [
				message(
					"ask-2",
					"user",
					"Run the package smoke now and fix what fails.",
					"turn-2",
				),
			]
		: []),
];

if (contextScene && scene !== "context-none") {
	const percent = scene === "context-tooltip" ? 62 : Number(scene.slice("context-".length));
	rows.push(row("context", {
		type: "provider_evidence",
		namespace: "provider.codex",
		kind: "context_usage",
		value: { usedTokens: percent * 2000, capacityTokens: 200_000 },
	}, "turn-1"));
}

const queuedMessages: AgentQueuedInputV1[] = [];
if (queueScene || scene === "continued-unsent") {
	const count = scene === "continued-unsent" ? 1 : scene === "queue-notice" ? 12 : Number(scene.split("-")[1]);
	const since = Date.now() - 5 * 60_000;
	for (let i = 0; i < count; i++) {
		const clientMessageId = `follow-up-${i}`;
		const event = row(clientMessageId, { type: "queued_input", state: "queued" });
		event.item.clientMessageId = clientMessageId;
		event.item.createdAtMs = since + i * 1_000;
		rows.push(event);
		queuedMessages.push({
			clientMessageId,
			sequence: event.cursor.sequence,
			preview: ["Check the phone build", "Update the release notes", "Test the upgrade path"][i]
				?? `Review package ${i + 1} in the release report`,
			...(scene === "queue-notice" && i === 8 && {
				notice: {
					kind: "child_results",
					parts: [{ agentId: "test", name: "Linux build", outcome: "input_required" }],
					revision: "1",
				},
			}),
		});
	}
}

const noop = () => {};
const done = async () => {};
const noLiveText: ReturnType<AgentChatSessionView["liveText"]["read"]> = [];
const session: AgentChatSessionView = {
	draftIdentity: {
		agentId: "fixture-chat",
		backendProfileId: "local",
		interactionSessionId: "fixture-session",
	},
	phase: "ready",
	reconnecting: false,
	sending: false,
	savingGoal: false,
	retryTurnAvailable: false,
	interrupting: false,
	loadingOlder: false,
	queuedMessages,
	...(turnRunning
		? { activeTurn: { turnId: "turn-2", clientMessageId: "ask-2" } }
		: {}),
	page: {
		binding: {
			schemaVersion: 1,
			interactionSessionId: "fixture-session",
			agentId: "fixture-chat",
			providerId: claudeScene ? "claude" : "codex",
			executionProfile: { kind: "provider_default" },
			providerConversationRef: "fixture-thread",
			runtime: { runtimeGeneration: "fixture", providerEpoch: "fixture" },
			timelineEpoch: "fixture",
			bindingRevision: 1,
			historyComplete: true,
			createdAtMs: 1,
			updatedAtMs: 1,
		},
		rows,
		pendingRequests: [],
		activeTurn: turnRunning
			? { turnId: "turn-2", clientMessageId: "ask-2" }
			: null,
		recovery: null,
		latestFailure: null,
		goal: null,
		finalCursor: { epoch: "fixture", sequence },
		hasMore: false,
	},
	liveText: { subscribe: () => noop, read: () => noLiveText },
	putGoal: async () => true,
	retryConnection: noop,
	loadOlder: done,
	readProviderHistory: async () => null,
	send: done,
	resend: done,
	retryTurn: done,
	editRetryableTurn: async () => undefined,
	answerPending: done,
	interrupt: done,
	resumeProvider: done,
	dismissActionError: noop,
	loadMoreQueued: done,
	dequeueMessage: async () => "",
} as AgentChatSessionView;

function useLaunch(): AgentRuntimeLaunchSelectionView {
	const [selection, setSelection] = useState(picked);
	return {
		...selection,
		ownerKey: "fixture-chat",
		paneId: "agent:fixture-chat",
		conversationId: "fixture-thread",
		loaded: true,
		hydrationError: false,
		switching: false,
		error: null,
		retryHydration: noop,
		dismissError: noop,
		switchSelection: async (update) => {
			const next = update(selection);
			setSelection({
				model: next.model,
				effort: next.effort,
				permissionMode: next.permissionMode ?? selection.permissionMode,
			});
			return { outcome: "applied" };
		},
	};
}

/** Opens the queue, menu or tooltip through the same control a person uses. */
function useOpenScene() {
	useEffect(() => {
		if (queueScene && scene.endsWith("-open")) {
			document.querySelector<HTMLButtonElement>('[data-slot="queue-summary"]')?.click();
			return;
		}
		if (scene === "context-tooltip") {
			document.querySelector('[data-slot="chat-context"]')?.dispatchEvent(
				new PointerEvent("pointermove", { bubbles: true, pointerType: "mouse" }),
			);
			return;
		}
		const label =
			scene === "turn"
				? t("agents.chat.effortLabel")
				: scene === "menu-model" || scene === "claude-menu" || scene === "claude-turn-menu"
					? t("agents.chat.modelLabel")
					: scene === "menu-permissions"
						? t("agents.chat.permissionLabel")
						: undefined;
		if (!label) return;
		const timer = window.setTimeout(() => {
			const trigger = document.querySelector<HTMLElement>(
				`[role="combobox"][aria-label^="${label}"]`,
			);
			trigger?.focus();
			trigger?.dispatchEvent(
				new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }),
			);
		}, 300);
		return () => window.clearTimeout(timer);
	}, []);
}

const holder = { agentId: "agent-2", name: "Release notes" };
const wake = {
	change: null,
	cause: null,
	check: null,
	account: null,
	previousAccount: null,
	steps: [],
	resuming: false,
	resumeFailed: false,
	resumeReason: null,
	details: "session: session-0123456789abcdef0123456789abcdef\noperation: wake-1",
	run: () => {},
	openHolder: () => {},
	...(scene === "held"
		? { conversationHolderSessionId: "session-0123456789abcdef0123456789abcdef", conversationHolder: holder }
		: { continuedIn: holder, removeSource: () => {} }),
};

function Pane() {
	const launch = useLaunch();
	// The pane owns the pills its composer shows (#2718).
	const { launchSelection: pills } = useChatLaunchSelectionOwner(session, {
		agentId: session.draftIdentity.agentId,
		launch,
		busy: false,
	});
	useOpenScene();
	return (
		<div
			className="flex justify-center bg-background text-foreground"
			style={{ height: "100%", width: "100%" }}
		>
			<div
				className="border-x border-border"
				style={{ height: "100%", width: contextScene || queueScene || wakeScene ? "100%" : narrow ? 380 : 760 }}
				data-chat-fixture-pane
			>
				<AgentChatSurface
					session={session}
					launchSelection={wakeScene ? undefined : pills}
					{...(wakeScene && { runtimeRepair: wake })}
					typography={{ fontSize: 13, lineHeight: 1.5 }}
				/>
			</div>
		</div>
	);
}

createRoot(document.getElementById("root") as HTMLElement).render(<Pane />);
