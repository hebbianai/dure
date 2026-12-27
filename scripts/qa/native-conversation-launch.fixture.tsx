import { createRoot } from "react-dom/client";
import { AgentUpdateNotice } from "@/components/agents/AgentUpdateNotice";
import { NativeAgentResponseView } from "@/components/agents/NativeAgentResponseView";
import { AgentToolbarSurfaceProvider } from "@/components/agents/useAgentToolbarControls";
import { WorkMain } from "@/components/work/WorkMain";
import {
	NativeAgentToolbar,
	type NativeAgentToolbarRuntime,
} from "@/components/panels/NativeAgentToolbar";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import {
	type AgentLaunchSelectionSurface,
	agentLaunchSelectionCommandRunner,
	agentLaunchSelectionPresentation,
} from "@/lib/agents/agentLaunchSelectionSurface";
import type { AgentRuntimeLaunchSelectionView } from "@/lib/agents/agentRuntimeLaunchSelection";
import { resolveAgentState } from "@/lib/agents/agentStateModel";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import { agentRuntimeSettingActions } from "@/lib/agents/agentRuntimeSettingActions";
import type { AgentUpdateRowState } from "@/lib/agents/agentUpdate";
import { startAgentUpdate } from "@/lib/agents/agentUpdateRun";
import { setNativeAgentView } from "@/lib/agents/chatHandoverRuntime";
import type { ObservedProviderModelV1 } from "@/lib/agents/providerModels";
import { ensureLangLoaded, setLang, t } from "@/lib/i18n";
import type { DureAgentRuntimeLaunchSelectionV1 } from "@/lib/ipc/dureAgentRuntime";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { agentKey } from "@/lib/work/conversationList";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { publishAgentSessionLaunchSelection } from "@/lib/workspace/window/agentSessionWindowLaunchSelection";
import { useStore } from "@/store";
import {
	hmuxSessionMetadataFixture,
	managedAgentFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";
import type { Agent } from "@/types";
import "@/index.css";

// A terminal Claude Code agent's pane: its real toolbar over its real
// Conversation view, with the pane's launch pills. Scenes: the terminal
// shown (`terminal`), the Conversation with no, a few or many turns, a
// narrow pane, and a change that waits for the turn to end (`pending`),
// also in a narrow pane. `work` and `work-pending` show the same agent in the
// Work view, whose composer has the pills its pane publishes; in
// `work-elsewhere` its pane publishes none in this window, and the pills'
// place offers that pane. A scene named `busy` catches the pane busy, as
// while it resumes the agent: it shows its terminal then, and the Work view
// follows it. In a `refused` scene a pick was made while the pane was busy:
// the pane ran it, refused it and publishes what it says, in its
// Conversation once the pane is free again (`refused`, `refused-narrow`),
// and while it is still busy (`terminal-refused-busy`, `work-refused-busy`),
// where the pick was a permission mode, which never waits.
// `menu` opens the model menu, which says a pick restarts the agent and
// the conversation continues.
// In `background` its last turn ended with a shell it started still running,
// also in the Work view (`work-background`); in `scheduled` only a prompt it
// scheduled for later is left. The Host still reports both as working, and
// the agent reads as the attention watch resolves that.
// A `chat` scene has a move into Chat that the agent's backend keeps for the
// agent's rest: it waits for the turn (`chat-waits`) or for the agent's
// scheduled prompts (`chat-scheduled`), or it ended without applying
// (`chat-ended`), as a model or effort pick can (`pending-ended`). A scene
// named `-menu` opens the menu that says so.
// An `update-` scene has an agent update in the corner, its list closed and
// the hint on its × open by keyboard focus: one agent still waits
// (`update-running`), or the update stopped at one (`update-stopped`).
const scene = new URLSearchParams(location.search).get("scene") ?? "few";
const sessionId = "fixture-session";
const workspaceId = "fixture-workspace";
const terminalEpoch = "fixture-epoch";
const conversationId = "fixture-conversation";
const working = scene.includes("pending");
// The large window follows the source pane's offer for a pre-update Host.
const largeUpdate = scene.startsWith("large-update-");
const updateProgress = scene.startsWith("update-");
const refused = scene.includes("refused");
const busy = scene.includes("busy");
const chatMove = scene.startsWith("chat-");
const ended = scene.includes("ended");
const scheduled = scene === "scheduled" || scene.startsWith("chat-scheduled");
const background = scene.endsWith("background") || scheduled;
const workView = scene.startsWith("work");
const resting = scene.startsWith("work-resting-");
const language = scene.endsWith("-ko") ? "ko" : "en";
const paneId = "agent:fixture-agent";

const models: readonly ObservedProviderModelV1[] = [
	{ value: "opus", displayName: "Opus 5.5", isDefault: true },
	{ value: "sonnet", displayName: "Sonnet 5.5" },
	{ value: "haiku", displayName: "Haiku 5.5" },
].map((model) => ({
	...model,
	supportsEffort: model.value !== "haiku",
	supportedEffortLevels:
		model.value === "haiku" ? [] : ["low", "medium", "high", "xhigh", "max"],
}));
const selection: DureAgentRuntimeLaunchSelectionV1 = {
	model: "opus",
	effort: "high",
	permissionMode: "default",
};
const waiting: DureAgentRuntimeLaunchSelectionV1 = { ...selection, effort: "max" };

const binding = managedBindingFixture({
	sessionId,
	workspaceId,
	conversationIdentity: {
		...stopFenceFixture({ terminalEpoch }),
		schemaVersion: 1,
		sessionId,
		workspaceId,
		revision: "1",
		observedThroughOutputSeq: "1",
		source: "provider_event",
		providerId: "claude",
		conversationId,
	},
});
const agent: Agent = managedAgentFixture({
	id: "fixture-agent",
	name: "release-walkthrough",
	displayName: "Release walkthrough",
	provider: "claude",
	sessionId,
	runtimeBinding: binding,
	nativeView: scene.startsWith("terminal") ? "terminal" : "conversation",
	// What the agent's backend keeps for the agent's rest.
	...(working || chatMove
		? {
				atRest: {
					changeId: "fixture-pending",
					askedRevision: 1,
					choice: chatMove
						? { interactionProfile: "structured_protocol" as const }
						: { effort: { id: waiting.effort } },
					askedAtMs: Date.now(),
					deadlineMs: Date.now() + 24 * 60 * 60 * 1000,
					...(ended ? { cause: "deadline_passed" } : {}),
				},
			}
		: {}),
});

const turnsByScene: Record<string, number> = { empty: 0, many: 9 };
const turns = resting ? (scene.includes("-long") ? 9 : 1) : (turnsByScene[scene] ?? 2);
const entries = Array.from({ length: turns }, (_, index) => [
	{
		role: "user" as const,
		text:
			index === 0
				? "Walk the release checklist for 0.2.151 and tell me what is left."
				: `Step ${index + 1}: check the next item on the list and fix what fails.`,
	},
	{
		role: "agent" as const,
		text:
			index === 0
				? "The changelog and version bumps are done. Two items are left: the macOS notarization check and the Linux package smoke."
				: `Item ${index + 1} passes now. I re-ran its check and recorded the result in the release notes.`,
	},
]).flat();

// The transcript and background-work reads this view makes, answered here;
// the canned backend answers everything else.
const tauri = (
	window as unknown as {
		__TAURI_INTERNALS__: { invoke(cmd: string, args?: unknown): Promise<unknown> };
	}
).__TAURI_INTERNALS__;
const cannedInvoke = tauri.invoke.bind(tauri);
tauri.invoke = (cmd, args) => {
	switch (cmd) {
		case "read_provider_conversation_transcript":
			return Promise.resolve({
				schemaVersion: 1,
				provider: "claude",
				conversationId,
				historyComplete: true,
				finalResponse: entries[entries.length - 1]?.text ?? null,
				entries,
			});
		case "transcript_follow_page":
		case "follow_provider_conversation_transcript":
			return Promise.reject(new Error("not followed in this fixture"));
		case "read_agent_background_work":
			return Promise.resolve(
				background && !scheduled
					? {
							items: [
								{
									id: "shell-1",
									kind: "shell",
									label: "Run the Linux package smoke",
									startedUnixMs: Date.now() - 4 * 60_000,
								},
							],
							counts: { subagents: 0, workflows: 0, shells: 1, monitors: 0 },
							truncated: false,
						}
					: {
							items: [],
							counts: { subagents: 0, workflows: 0, shells: 0, monitors: 0 },
							truncated: false,
						},
			);
		default:
			return cannedInvoke(cmd, args);
	}
};

const hostState = {
	terminalEpoch,
	revision: "1",
	observedThroughOutputSeq: "1",
	source: "provider_event" as const,
	lifecycle: "running" as const,
	activity:
		working || largeUpdate || background || scene.startsWith("chat-waits")
			? ("working" as const)
			: ("waiting" as const),
	attention: "none" as const,
	...(largeUpdate ? { programStatus: { state: "working" as const } } : {}),
	turnCompletedCount: "2",
	...(background ? { backgroundWork: true as const } : {}),
	...(scheduled ? { scheduledOnly: true as const } : {}),
};

await ensureLangLoaded(language);
setLang(language);
// As the app's useAppLanguage does: Korean wraps only between words.
document.documentElement.lang = language;
useStore.setState({
	language,
	uiPrefs: {
		...useStore.getState().uiPrefs,
		interfaceMode: "pro",
		hiddenToolbarControls: [],
	},
	agents: [agent],
	activeSpaceId: "fixture-space",
	spaces: [{ id: "fixture-space", name: "Release" }] as never,
	layouts: {
		"fixture-space": {
			panels: {
				[paneId]: {
					contentComponent: "agent",
					params: { agentRef: { agentId: agent.id } },
				},
			},
		},
	} as never,
	projects: [
		{
			id: agent.projectId,
			name: "release-tools",
			path: "/fixture/release-tools",
			kind: "local",
			isRepo: true,
		},
	],
	sessionAgentRuntimeState: resting ? {} : { [sessionId]: hostState },
	...(largeUpdate ? {
		hmuxSessionMetadata: hmuxSessionMetadataFixture({ sessionId, workspaceId, terminalEpoch, capabilities: [] }),
	} : {}),
	// Work's box shows the agent's own launch settings: what a read of its
	// backend left in this window.
	...(workView && !resting
		? {
				agentRuntimeLaunchPresentation: {
					[agent.id]: {
						ownerKey: agentRuntimePresentationOwnerKey(agent),
						routeAuthority: {
							schemaVersion: 1,
							profileId: LOCAL_BACKEND_PROFILE,
							revision: `sha256:${"a".repeat(64)}`,
							backend: { id: "dure-local", generation: "backend-1" },
							target: { source: "local", hostId: "local" },
						},
						selectionRevision: 1,
						launchSelection: selection,
					},
				},
			}
		: {}),
});
useAgentAttention.setState({
	restingSince: resting ? { [agent.id]: Date.now() - 3_600_000 } : {},
	displayStates: {
		[agent.id]: resting ? "exited" : resolveAgentState({ hmux: hostState, hmuxObserved: true }),
	},
});
setNativeAgentView(agent.id, agent.nativeView ?? "terminal");

const settle = async () => ({ outcome: "applied" as const });
const launch: AgentRuntimeLaunchSelectionView = {
	ownerKey: "fixture-owner",
	paneId: "agent:fixture-agent",
	selectionRevision: 1,
	conversationId,
	loaded: true,
	hydrationError: false,
	...selection,
	switching: false,
	error: null,
	...(working
		? {
				pending: {
					requestId: "fixture-pending",
					selection: waiting,
					...(ended ? { error: "deadline_passed" } : {}),
				},
				cancelPending: async () => true,
				applyPendingNow: async () => {},
			}
		: {}),
	switchSelection: settle,
	retryHydration: () => {},
	dismissError: () => {},
};
const settings = agentRuntimeSettingActions({
	provider: "claude",
	launch,
	models,
	observedModel: null,
	busy,
});
const refusal = refused
	? await agentLaunchSelectionCommandRunner(
			agentRuntimeSettingActions({
				provider: "claude",
				launch,
				models,
				observedModel: null,
				busy: true,
			}),
			launch,
		)(
			busy
				? { kind: "select", field: "permissionMode", value: "plan" }
				: { kind: "select", field: "effort", value: "max" },
		)
	: undefined;
const launchSelection: AgentLaunchSelectionSurface = {
	presentation: agentLaunchSelectionPresentation({
		launch: refusal
			? { ...launch, error: refusal.detail, errorMessage: refusal.message }
			: launch,
		settings,
		observedModel: null,
		catalog: { offered: true, status: "idle" },
		busy,
	}),
	run: async () => {},
};
const runtime: NativeAgentToolbarRuntime = {
	surface: largeUpdate ? "large_window" : "pane",
	// The pane's own pills lock while it is busy, before this change too.
	transitioning: busy,
	setTransitioning: () => {},
	conversationViewDisabled: false,
	presentFork: async () => {},
	account: {
		switch: async () => {},
		applyPending: async () => {},
		cancelPending: async () => {},
	},
	view: {
		setView: async (view) => setNativeAgentView(agent.id, view),
		requestChat: async () => "completed",
		applyChatNow: async () => {},
		cancelChat: async () => {},
	},
	projectMove: { prepare: async () => undefined as never },
	launchSelection,
};

function Pane() {
	const shown =
		useStore((state) => state.agents.find((entry) => entry.id === agent.id)) ??
		agent;
	return (
		<div
			className="flex flex-col overflow-hidden border-r bg-background text-foreground"
			style={{ height: "100%", width: scene.endsWith("narrow") ? 440 : "100%" }}
		>
			<NativeAgentToolbar agent={shown} binding={binding} runtime={runtime} />
			<div className="relative min-h-0 flex-1">
				<NativeAgentResponseView
					agent={shown}
					rehost={largeUpdate ? {
						presentation: { version: "0.3.81", refreshing: false, refused: false, rowText: null },
						run: async () => {},
					} : undefined}
					launchSelection={launchSelection}
					setView={runtime.view.setView}
				>
					<pre
						className="h-full bg-surface-terminal p-3 font-mono text-xs text-muted-foreground"
						data-fixture-terminal
					>
						{"╭─ Claude Code ─────────────────────────╮\n│ ✻ Welcome back                         │\n╰───────────────────────────────────────╯\n\n> "}
					</pre>
				</NativeAgentResponseView>
			</div>
		</div>
	);
}

// The Work view shows the agent its pane holds, with the pills the pane
// publishes.
function Work() {
	return (
		<div
			className="flex flex-col overflow-hidden bg-background text-foreground"
			style={{ height: "100%", width: "100%" }}
		>
			<WorkMain />
		</div>
	);
}

if (workView) {
	if (!resting && scene !== "work-elsewhere") {
		publishAgentSessionLaunchSelection(paneId, launchSelection);
	}
	useWorkConversationStore
		.getState()
		.select(agentKey(LOCAL_BACKEND_PROFILE, agent.id));
}
if (updateProgress) {
	const answers: Record<string, AgentUpdateRowState> = {
		builder: { kind: "updated" },
		"release-reviewer": scene.startsWith("update-stopped")
			? { kind: "start_failed", cause: null }
			: { kind: "waiting", reason: "agent_working", message: "" },
	};
	const answer = async (agentId: string) => answers[agentId]!;
	startAgentUpdate(
		Object.keys(answers).map((name) => ({
			agentId: name,
			sessionId: name,
			name,
			profileId: LOCAL_BACKEND_PROFILE,
			fromVersion: "0.3.83",
			toVersion: "0.3.84",
		})),
		{
			update: ({ agentId }) => answer(agentId),
			check: answer,
			startAgain: answer,
			host: (agentId) => ({
				session: agentId,
				revision: "1",
				resting: { kind: "ready", scheduled: false },
			}),
			asks: () => ({}),
			setAsk: () => {},
			message: async () => "sent",
			restartAnswered: () => {},
			focused: () => new Set(),
			watchHosts: () => () => {},
			tick: () => () => {},
			now: () => 0,
		},
	);
}
createRoot(document.getElementById("root") as HTMLElement).render(
	workView ? <Work /> : (
		<AgentToolbarSurfaceProvider value={runtime.surface}>
			<Pane />
			{updateProgress && <AgentUpdateNotice />}
		</AgentToolbarSurfaceProvider>
	),
);
if (updateProgress) {
	window.setTimeout(() => {
		// The hint answers only focus that a key moved.
		document.body.dispatchEvent(
			new KeyboardEvent("keydown", { key: "Tab", bubbles: true }),
		);
		document
			.querySelector<HTMLElement>(
				`button[aria-label="${t("agents.update.hideProgress")}"]`,
			)
			?.focus();
	}, 300);
}
if (scene.endsWith("-menu")) {
	const label = t("agents.runtime.viewLabel");
	window.setTimeout(() => {
		// The View control by its name; the pills' clock by its icon, since
		// its name says what the change waits for or why it ended.
		const trigger = chatMove
			? [...document.querySelectorAll<HTMLElement>("button")].find(
					(button) =>
						button.getAttribute("aria-label") === label ||
						button.title === label,
				)
			: document.querySelector<HTMLElement>("button:has(svg.lucide-clock-3)");
		trigger?.focus();
		trigger?.dispatchEvent(
			new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }),
		);
	}, 300);
}
if (scene === "menu") {
	window.setTimeout(() => {
		const trigger = document.querySelector<HTMLElement>(
			`[role="combobox"][aria-label^="${t("agents.chat.modelLabel")}"]`,
		);
		trigger?.focus();
		trigger?.dispatchEvent(
			new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }),
		);
	}, 300);
}
