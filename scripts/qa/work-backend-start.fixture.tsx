// The first screen while this computer's backend starts (#4418), over the
// canned backend of `pnpm ui:capture`: Work's list, a terminal agent's
// conversation with its message box, and About. `?scene=` picks how far the
// start is: `starting` (the default) before the backend answers, `up` once it
// did, `failed` after its start failed. `-unread` is a window that knows no
// agent yet, and `-chat` one whose conversation is a chat.
import { createRoot } from "react-dom/client";
import { TooltipProvider } from "@/components/ui/tooltip";
import { WorkConversationList } from "@/components/work/WorkConversationList";
import { WorkMain } from "@/components/work/WorkMain";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import { setNativeAgentView } from "@/lib/agents/chatHandoverRuntime";
import { ensureLangLoaded, setLang } from "@/lib/i18n";
import type { BackendStart } from "@/lib/ipc/durePreviousBackend";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { NO_PREVIOUS_BACKEND, usePreviousBackendStore } from "@/lib/platform/previousBackend";
import { agentKey } from "@/lib/work/conversationList";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkSideStore } from "@/lib/work/workSideStore";
import { useStore } from "@/store";
import { managedAgentFixture, managedBindingFixture, stopFenceFixture } from "@/test/agentFixtures";
import type { Agent } from "@/types";
import "@/index.css";

const scene = new URLSearchParams(location.search).get("scene") ?? "starting";
const start = scene.split("-")[0] as BackendStart;
const unread = scene.endsWith("-unread");
const chat = scene.endsWith("-chat");
const MINUTE = 60_000;
const NOW = Date.now();

await ensureLangLoaded("en");
setLang("en");

const EPOCH = "fixture-epoch";
const terminalAgent = (id: string, displayName: string): Agent =>
	managedAgentFixture({
		id,
		name: id,
		displayName,
		provider: "claude",
		sessionId: `session-${id}`,
		nativeView: "conversation",
		startedAtMs: NOW - 60 * MINUTE,
		runtimeBinding: managedBindingFixture({
			sessionId: `session-${id}`,
			workspaceId: "fixture-workspace",
			backendProfileId: LOCAL_BACKEND_PROFILE,
			conversationIdentity: {
				...stopFenceFixture({ terminalEpoch: EPOCH }),
				schemaVersion: 1,
				sessionId: `session-${id}`,
				workspaceId: "fixture-workspace",
				revision: "1",
				observedThroughOutputSeq: "1",
				source: "provider_event",
				providerId: "claude",
				conversationId: `conversation-${id}`,
			},
		}),
	});
const terminal = terminalAgent("release-notes", "Release notes");
const agents: Agent[] = [
	chat
		? {
				...terminal,
				runtimeBinding: undefined,
				interactionProfile: {
					schemaVersion: 1,
					kind: "structured_protocol",
					backendProfileId: LOCAL_BACKEND_PROFILE,
					interactionSessionId: "fixture-chat",
				},
			}
		: terminal,
	terminalAgent("sign-in-page", "Sign-in page"),
	terminalAgent("faster-checks", "Faster checks"),
];
const shown = agents[0];

// A request joins the start: it waits, answers, or fails with it.
const tauri = (
	window as unknown as {
		__TAURI_INTERNALS__: { invoke(cmd: string, args?: unknown): Promise<unknown> };
	}
).__TAURI_INTERNALS__;
const cannedInvoke = tauri.invoke.bind(tauri);
const SAID = [
	{ agent: agents[1], minutes: 12, text: "The new page is ready to look at on a small screen." },
	{ agent: agents[2], minutes: 47, text: "The slow checks now run only before a merge." },
];
tauri.invoke = (cmd, args) => {
	if (cmd === "read_provider_conversation_transcript") {
		const entries = [
			{ role: "user", text: "Write the release notes for 0.3.80 and keep them short." },
			{ role: "agent", text: "The notes are ready. They name the three changes people will notice, each in one sentence." },
		];
		return Promise.resolve({
			schemaVersion: 1,
			provider: "claude",
			conversationId: `conversation-${shown.id}`,
			historyComplete: true,
			finalResponse: entries[1].text,
			entries,
		});
	}
	if (cmd === "transcript_follow_page" || cmd === "follow_provider_conversation_transcript")
		return Promise.reject(new Error("not followed in this fixture"));
	if (cmd === "read_agent_background_work")
		return Promise.resolve({ items: [], counts: { subagents: 0, workflows: 0, shells: 0, monitors: 0 }, truncated: false });
	if (cmd === "dure_backend_profiles")
		return Promise.resolve({
			schemaVersion: 1,
			profiles: [
				{
					id: LOCAL_BACKEND_PROFILE, default: true, kind: "local",
					target: { source: "local", hostId: "local" },
					missingCapabilities: [], protocolSupported: true,
				},
			],
		});
	if (cmd !== "hub_personal" && cmd !== "dure_backend_request" && cmd !== "dure_backend_subscribe") return cannedInvoke(cmd, args);
	if (start === "starting") return new Promise(() => {});
	if (start === "failed")
		return Promise.reject({
			code: "backend_reconcile_failed",
			message: "this computer's Dure backend has not started yet; Dure keeps trying",
		});
	const { operation, body } = args as { operation: string; body?: { read?: string } };
	if (cmd === "hub_personal" && operation === "status")
		return Promise.resolve({
			schemaVersion: 1,
			personal: {
				on: true, organizationId: "org-personal", person: "prn-me",
				features: ["kept_notices.v1", "conversations.recent.v1"],
			},
		});
	if (cmd === "hub_personal" && JSON.stringify([operation, body]).includes("recent"))
		return Promise.resolve({
			schemaVersion: 1,
			answer: "recent",
			items: SAID.map(({ agent, minutes, text }) => ({
				conversation: `dm-${agent.id}`,
				kind: "dm",
				with: [{ principal: `prn-${agent.id}`, kind: "agent", agentId: agent.id, name: agent.name }],
				newest: { seq: 1, atMs: NOW - minutes * MINUTE, author: `prn-${agent.id}`, text, files: 0 },
				unread: 0,
				lastReadSeq: 1,
			})),
		});
	return new Promise(() => {});
};

usePreviousBackendStore.setState({ shown: { ...NO_PREVIOUS_BACKEND, start } });
const hostState = {
	terminalEpoch: EPOCH,
	revision: "1",
	observedThroughOutputSeq: "1",
	source: "provider_event" as const,
	lifecycle: "running" as const,
	activity: "waiting" as const,
	attention: "none" as const,
	turnCompletedCount: "1",
};
useStore.setState({
	uiPrefs: { ...useStore.getState().uiPrefs, interfaceMode: "pro" },
	agents: unread ? [] : agents,
	projects: [
		{ id: shown.projectId, name: "release-tools", path: "/fixture/release-tools", kind: "local", isRepo: true },
	],
	sessionAgentRuntimeState: Object.fromEntries(agents.map(({ sessionId }) => [sessionId, hostState])),
	// What the read of the agent's settings brings once the backend answers.
	...(start === "up"
		? {
				agentRuntimeLaunchPresentation: {
					[shown.id]: {
						ownerKey: agentRuntimePresentationOwnerKey(shown),
						routeAuthority: {
							schemaVersion: 1,
							profileId: LOCAL_BACKEND_PROFILE,
							revision: `sha256:${"a".repeat(64)}`,
							backend: { id: "dure-local", generation: "backend-1" },
							target: { source: "local", hostId: "local" },
						},
						selectionRevision: 1,
						launchSelection: { model: "opus", effort: "high", permissionMode: "auto_edit" },
					},
				},
			}
		: {}),
} as never);
// The last one's session has ended. It rests, which only its backend says.
useAgentAttention.setState({
	displayStates: { [agents[0].id]: "waiting", [agents[1].id]: "waiting", [agents[2].id]: "exited" },
	...(start === "up"
		? { restingSince: { [agents[2].id]: NOW - 40 * MINUTE } }
		: { recoveryUnknown: Object.fromEntries(agents.map(({ id }) => [id, true as const])) }),
});
setNativeAgentView(shown.id, "conversation");
if (!unread) {
	const key = agentKey(LOCAL_BACKEND_PROFILE, shown.id);
	useWorkConversationStore.setState({ selected: key, opening: null, all: true });
	useWorkSideStore.getState().openTab(key, "about");
}

createRoot(document.getElementById("root") as HTMLElement).render(
	<TooltipProvider>
		<div className="flex h-screen bg-background text-foreground">
			<WorkConversationList className="w-64 shrink-0 border-r border-glass-hairline bg-sidebar pt-2" />
			<main className="relative min-w-0 flex-1">
				<WorkMain />
			</main>
		</div>
	</TooltipProvider>,
);
