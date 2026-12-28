// The line at the window's top about an agent that New agent is starting, and
// the agent list beside it (#2617), over the canned backend of
// `pnpm ui:capture`. `?scene=` picks what the app's journal of starts holds:
// `starting` (the default) has one just begun; `worktree` one that makes a
// worktree; `first-chat` a Claude Chat after ten seconds; `server` the same on
// an SSH Host with a long name; `several` three at once; `list` one while other
// agents are in the list, its line closed; `room` one refused for want of room;
// `changed` one refused because Claude's program there was changed, and
// `changed-here` the same on this computer and `changed-windows` in a folder on
// Windows; `missing` one whose program isn't on the server and `mode` one with a
// permission mode it doesn't have; `chat` one whose chat program didn't start; `branch` one whose branch is open in another worktree; `late` one that
// failed after minutes, beside the next start. `?lang=ko` reads it in Korean.
import { createRoot } from "react-dom/client";
import { QuickDispatchNotices } from "@/components/agents/quickDispatch/QuickDispatchNotices";
import { WorkConversationList } from "@/components/work/WorkConversationList";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { serveAgentChatFixtureForQa } from "@/lib/agents/chat/agentChatSessionRuntime";
import { publishConversationPlace } from "@/lib/agents/chat/conversationPresentationState";
import type { DureAgentConversationClient } from "@/lib/ipc/dureAgentConversation";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { agentFixture } from "@/test/agentFixtures";
import { quickDispatchFailureMessage } from "@/lib/agents/quickDispatch/quickDispatchFailure";
import {
	beginQuickDispatchIntent,
	failQuickDispatchIntent,
	type NewQuickDispatchIntent,
} from "@/lib/agents/quickDispatch/quickDispatchIntent";
import { ensureLangLoaded, type Lang, setLang } from "@/lib/i18n";
import { useStore } from "@/store";
import type { Agent } from "@/types";
import "@/index.css";

const query = new URLSearchParams(location.search);
const scene = query.get("scene") ?? "starting";
const lang = (query.get("lang") ?? "en") as Lang;
const HOST = "build-box.eu-west-1.example.internal";

const request = (over: Partial<NewQuickDispatchIntent> = {}): NewQuickDispatchIntent => ({
	promptText: "Say hello",
	attachmentPaths: [],
	projectId: "app",
	providerId: "claude",
	accountId: null,
	model: null,
	effort: null,
	typedName: null,
	useWorktree: false,
	...over,
});
const onServer = {
	remoteTarget: { hostId: "h1", path: "/srv/app", host: "10.0.0.1", port: 22, user: "dev", registrationGeneration: null, sshConfigAlias: null },
};
const minutesAgo = (minutes: number) => Date.now() - minutes * 60_000;

/** Runs `change` as if it were `minutes` ago. */
async function ago<T>(minutes: number, change: () => Promise<T>): Promise<T> {
	const now = Date.now;
	const then = minutesAgo(minutes);
	Date.now = () => then;
	try {
		return await change();
	} finally {
		Date.now = now;
	}
}

async function fail(over: Partial<NewQuickDispatchIntent>, cause: unknown, code: string) {
	const { intentId } = await ago(4, () => beginQuickDispatchIntent(request(over)));
	const message = quickDispatchFailureMessage(cause, over.remoteTarget ? HOST : null);
	await failQuickDispatchIntent(intentId, { code, message, atMs: Date.now() });
}

/** A start that a backend refused with `code`, and `step` as what it said of it. */
const refuse = (over: Partial<NewQuickDispatchIntent>, code: string, step: Record<string, string>) =>
	fail(over, Object.assign(new Error(code), { code: "agent_run_stage_failed", details: { errorCode: code, ...step } }), code);

/** A start that a check of the provider refused before any step. */
const refuseCheck = (over: Partial<NewQuickDispatchIntent>, reasonCode: string) => {
	const code = "agent_spawn_provider_preflight_failed";
	return fail(over, Object.assign(new Error(`provider preflight check failed: ${reasonCode}`), { code, details: { reasonCode } }), reasonCode);
};

// As claude-runtime-provision.mjs words it.
const changedProgram = (home: string, target: string) =>
	`Claude's program was changed after Dure installed it, so Dure doesn't run it. Delete the folder ${home}/.dure/runtimes/claude-code/sdk-0.3.346/cli-2.1.346/${target} on this host and start the chat again: Dure then downloads the program again.`;

const SCENES: Record<string, () => Promise<unknown>> = {
	starting: () => beginQuickDispatchIntent(request()),
	worktree: () => beginQuickDispatchIntent(request({ useWorktree: true })),
	"first-chat": () => ago(1, () => beginQuickDispatchIntent(request())),
	server: () => ago(1, () => beginQuickDispatchIntent(request(onServer))),
	several: async () => {
		await beginQuickDispatchIntent(request());
		await ago(1, () => beginQuickDispatchIntent(request(onServer)));
		await beginQuickDispatchIntent(request({ providerId: "codex" }));
	},
	list: () => ago(1, () => beginQuickDispatchIntent(request(onServer))),
	room: () =>
		refuse(
			onServer,
			"claude_conversation_runtime_no_room",
			{ detail: "Claude's chat runtime needs 308 MB in this host's home, and 205 MB is free." },
		),
	changed: () => refuse(onServer, "claude_conversation_runtime_changed", { detail: changedProgram("/home/dev", "linux-x64-gnu") }),
	"changed-here": () => refuse({}, "claude_conversation_runtime_changed", { detail: changedProgram("/Users/kim", "darwin-arm64") }),
	"changed-windows": () =>
		refuse({}, "claude_conversation_runtime_changed", {
			detail: `Claude's program was changed after Dure installed it, so Dure doesn't run it. Delete the folder C:\\Users\\Kim Lee\\.dure\\runtimes\\claude-code\\sdk-0.3.346\\cli-2.1.346\\win32-x64 on this host and start the chat again: Dure then downloads the program again.`,
		}),
	missing: () => refuseCheck(onServer, "provider_executable_unavailable"),
	mode: () => refuseCheck({}, "permission_mode_unsupported"),
	chat: () =>
		refuse(onServer, "claude_conversation_host_attach_failed", {
			stage: "structured_launch",
			providerId: "claude",
			detail: "host_exited_before_ready",
		}),
	branch: () =>
		refuse({}, "workspace_branch_already_checked_out", {
			stage: "worktree",
			branch: "agent/keep-the-sidebar-width-after-a-restart",
		}),
	late: async () => {
		const code = "agent_run_outcome_unknown";
		// As src/lib/ipc/dureAgentRun.ts throws it when the server goes away.
		const details = { applyCode: "backend_transport_eof", statusCode: "backend_transport_unavailable" };
		await fail(onServer, Object.assign(new Error(code), { code, details }), code);
		await beginQuickDispatchIntent(request());
	},
};

await ensureLangLoaded(lang);
setLang(lang);
document.documentElement.lang = lang;
localStorage.removeItem("dure:quick-dispatch-intents:v1");
useStore.setState({
	sshHosts: [{ id: "h1", name: HOST, host: "10.0.0.1", port: 22, user: "dev", auth: "auto" }],
	...(scene === "list"
		? {
				projects: [{ id: "app", name: "app", path: "/app", kind: "local", isRepo: true }],
				agents: ["fix-the-sidebar", "update-the-docs"].map((name) => ({
					id: name,
					name,
					provider: "claude",
					projectId: "app",
					sessionId: `s-${name}`,
				})) as Agent[],
			}
		: {}),
});
await SCENES[scene]?.();

if (scene === "list") {
	const id = "cloud-release";
	const atMs = minutesAgo(1500);
	const agent = agentFixture({
		id, name: id, displayName: "Codex Cloud", projectId: "app", worktreePath: "",
		interactionProfile: { schemaVersion: 1, kind: "structured_protocol", backendProfileId: "local", interactionSessionId: id },
	});
	useStore.setState({
		agents: [...useStore.getState().agents, agent],
		structuredAgentRuntimeTiers: { local: { [id]: {
			agentId: id, interactionSessionId: id, lifecycle: "running", activity: "waiting",
			attention: "none", timelineEpoch: id, turnCompletedSequence: "2",
		} } },
	});
	useAgentAttention.setState({ displayStates: { [id]: "waiting" } });
	publishConversationPlace(id, "cloud");
	const state = {
		rows: [{
			key: "local dm", source: { profile: "local" }, conversation: "dm", kind: "dm",
			with: [{ principal: id, kind: "agent", agentId: id, name: agent.name }],
			newest: { seq: 1, atMs, author: id, text: "The release notes are ready.", files: 0 },
			unread: 0, lastReadSeq: 1, notSent: false,
		}],
		sources: [{ profile: "local", state: "ready", notSent: [] }], unread: 0, asking: 0, more: false,
	};
	Object.assign(directConversations(), { getState: () => state, watch: () => () => {} });
	const url = new URL(location.href);
	url.searchParams.set("qaChatLargeWindow", "work-list");
	history.replaceState(null, "", url);
	serveAgentChatFixtureForQa({
		read: async () => ({ read: { type: "page", page: {
			binding: { agentId: id, interactionSessionId: id, timelineEpoch: id, providerId: "codex" },
			place: { kind: "cloud" }, activeTurn: null, pendingRequests: [], latestFailure: null,
			rows: [{ item: { body: { type: "lifecycle", state: "turn_completed" } } }],
		} } }),
	} as DureAgentConversationClient);
	const expand = new MutationObserver(() => {
		const toggle = document.querySelector<HTMLButtonElement>('[data-slot="work-finished-band"] button[aria-expanded="false"]');
		if (!toggle) return;
		expand.disconnect();
		toggle.click();
	});
	expand.observe(document.body, { childList: true, subtree: true });
}

const container = document.getElementById("root");
if (container) {
	createRoot(container).render(
		<div className="flex h-screen text-foreground">
			<WorkConversationList className="w-64 shrink-0 bg-sidebar" />
			<main className="relative min-w-0 flex-1 bg-background">
				{scene !== "list" && <QuickDispatchNotices dialogOpen={false} />}
			</main>
		</div>,
	);
}
