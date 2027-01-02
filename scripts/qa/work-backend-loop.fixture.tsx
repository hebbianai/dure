// Failing backend background-loop notice in Work (#5641), over the canned
// backend of `pnpm ui:capture`:
//   local    - one failing loop on this computer (wide Work pane)
//   narrow   - same notice in a narrow Work pane
//   server   - one failing loop on a remote SSH backend
//   multiple - three failing loops collapsed to one notice
//   report   - after pressing Report error, previewing the redacted JSON report
import { createRoot } from "react-dom/client";
import { TooltipProvider } from "@/components/ui/tooltip";
import { WorkMain } from "@/components/work/WorkMain";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { setNativeAgentView } from "@/lib/agents/chatHandoverRuntime";
import { ensureLangLoaded, setLang } from "@/lib/i18n";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import {
	NO_PREVIOUS_BACKEND,
	usePreviousBackendStore,
} from "@/lib/platform/previousBackend";
import { agentKey } from "@/lib/work/conversationList";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useStore } from "@/store";
import {
	managedAgentFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";
import type { Agent } from "@/types";
import "@/index.css";

const scene = new URLSearchParams(location.search).get("scene") ?? "local";
const NOW = Date.parse("2027-01-02T03:00:00Z");
const MINUTE = 60_000;

await ensureLangLoaded("en");
setLang("en");

const EPOCH = "fixture-epoch";
const shown: Agent = managedAgentFixture({
	id: "release-notes",
	name: "release-notes",
	displayName: "Release notes",
	provider: "claude",
	sessionId: "session-release-notes",
	nativeView: "conversation",
	startedAtMs: NOW - 45 * MINUTE,
	runtimeBinding: managedBindingFixture({
		sessionId: "session-release-notes",
		workspaceId: "fixture-workspace",
		backendProfileId: LOCAL_BACKEND_PROFILE,
		conversationIdentity: {
			...stopFenceFixture({ terminalEpoch: EPOCH }),
			schemaVersion: 1,
			sessionId: "session-release-notes",
			workspaceId: "fixture-workspace",
			revision: "1",
			observedThroughOutputSeq: "1",
			source: "provider_event",
			providerId: "claude",
			conversationId: "conversation-release-notes",
		},
	}),
});

const tauri = (
	window as unknown as {
		__TAURI_INTERNALS__: {
			invoke(cmd: string, args?: unknown): Promise<unknown>;
		};
	}
).__TAURI_INTERNALS__;
const cannedInvoke = tauri.invoke.bind(tauri);
tauri.invoke = (cmd, args) => {
	if (cmd === "feedback_environment") {
		return Promise.resolve({ os: "macOS 15.0", arch: "arm64" });
	}
	if (cmd === "read_provider_conversation_transcript") {
		const entries = [
			{
				role: "user",
				text: "Check whether the release pull request checks are green yet.",
			},
			{
				role: "agent",
				text: "The branch is pushed and tests passed locally. Waiting on pull request checks.",
			},
		];
		return Promise.resolve({
			schemaVersion: 1,
			provider: "claude",
			conversationId: "conversation-release-notes",
			historyComplete: true,
			finalResponse: entries[1].text,
			entries,
		});
	}
	if (
		cmd === "transcript_follow_page" ||
		cmd === "follow_provider_conversation_transcript"
	) {
		return Promise.reject(new Error("not followed in this fixture"));
	}
	if (cmd === "read_agent_background_work") {
		return Promise.resolve({
			items: [],
			counts: { subagents: 0, workflows: 0, shells: 0, monitors: 0 },
			truncated: false,
		});
	}
	if (cmd === "dure_backend_profiles") {
		return Promise.resolve({
			schemaVersion: 1,
			profiles: [
				{
					id: LOCAL_BACKEND_PROFILE,
					default: true,
					kind: "local",
					target: { source: "local", hostId: "local" },
					missingCapabilities: [],
					protocolSupported: true,
				},
			],
		});
	}
	if (
		cmd === "hub_personal" ||
		cmd === "dure_backend_request" ||
		cmd === "dure_backend_subscribe"
	) {
		return new Promise(() => {});
	}
	return cannedInvoke(cmd, args);
};

usePreviousBackendStore.setState({
	shown: { ...NO_PREVIOUS_BACKEND, start: "up" },
});

const prLoop = {
	loop: "pull_requests",
	place: "control-plane/src/pull_requests.rs:42",
	sinceMs: NOW - 3 * MINUTE,
};

useBackendCompatibilityStore.setState({
	compatibility: {
		mode: "current",
		comparisonBasis: "runtime-fingerprint",
		frontendBuildId: "0.3.171",
		frontendSourceRevision: null,
		frontendWorktreeOverlay: "clean",
		frontendRuntimeFingerprint: null,
		backend: {
			buildId: "0.3.171",
			packageVersion: "0.3.171",
			runtimeFingerprint: null,
		},
		missingFeatures: [],
	} as never,
	localBackend: {
		profileId: LOCAL_BACKEND_PROFILE,
		remote: null,
		kind: "current",
		version: "0.3.171",
		...(scene === "server"
			? {}
			: scene === "multiple"
				? {
						failingLoops: [
							prLoop,
							{
								loop: "schedules",
								place: "control-plane/src/schedule_runtime.rs:88",
								sinceMs: NOW - 2 * MINUTE,
							},
							{
								loop: "storage_warning",
								place: "control-plane/src/storage_warning.rs:51",
								sinceMs: NOW - MINUTE,
							},
						],
					}
				: { failingLoops: [prLoop] }),
	},
	backends:
		scene === "server"
			? [
					{
						profileId: "build-box",
						remote: { host: "build.example.test", port: 22, user: "dure" },
						kind: "current",
						version: "0.3.171",
						failingLoops: [
							{
								loop: "schedules",
								place: "control-plane/src/schedule_runtime.rs:88",
								sinceMs: NOW - 3 * MINUTE,
							},
						],
					},
				]
			: [],
	profiles: [],
});

useStore.setState({
	agents: [shown],
	projects: [
		{
			id: shown.projectId,
			name: "release-tools",
			path: "/fixture/release-tools",
			kind: "local",
			isRepo: true,
		},
	],
	sessionAgentRuntimeState: {
		[shown.sessionId]: {
			terminalEpoch: EPOCH,
			revision: "1",
			observedThroughOutputSeq: "1",
			source: "provider_event" as const,
			lifecycle: "running" as const,
			activity: "waiting" as const,
			attention: "none" as const,
			turnCompletedCount: "1",
		},
	},
} as never);
useAgentAttention.setState({
	displayStates: { [shown.id]: "waiting" },
});
setNativeAgentView(shown.id, "conversation");
const key = agentKey(LOCAL_BACKEND_PROFILE, shown.id);
useWorkConversationStore.setState({ selected: key, opening: null, all: true });

createRoot(document.getElementById("root") as HTMLElement).render(
	<TooltipProvider>
		<div className="flex h-screen bg-background text-foreground">
			<main className="relative min-w-0 flex-1">
				<WorkMain />
			</main>
		</div>
	</TooltipProvider>,
);

if (scene === "report") {
	const openWhenReady = () => {
		const button = document.querySelector<HTMLButtonElement>(
			'[data-action="report-backend-loop"]',
		);
		if (button) {
			button.click();
		} else {
			requestAnimationFrame(openWhenReady);
		}
	};
	requestAnimationFrame(openWhenReady);
}
