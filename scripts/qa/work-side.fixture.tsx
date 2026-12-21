// The Work conversation's right side (#2651) with its tabs Work and About,
// over the canned backend of `pnpm ui:capture`. `?scene=` picks the open tab:
// `work` (the default) shows a real live session transcript with a running step
// beside the conversation; `about` shows the agent's details and actions.
// `restore` uses the window's saved state, including a closed panel.
import { useMemo, useSyncExternalStore } from "react";
import { createRoot } from "react-dom/client";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { TooltipProvider } from "@/components/ui/tooltip";
import { WorkDirectConversation } from "@/components/work/WorkDirectConversation";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { setLang } from "@/lib/i18n";
import { exposeQaHarnessGlobals } from "@/lib/qa/qaHarnessGlobals";
import { channelsActions, channelsSnapshot } from "@/lib/team/client/channelsSource";
import { createFakeTeamHost, type FakeOrganization } from "@/lib/team/client/fakeTeamClient";
import { createTeamClientStore } from "@/lib/team/client/teamClientStore";
import { conversationKey } from "@/lib/team/teamModel";
import { withAppAgents } from "@/lib/work/directConversationView";
import { useWorkSideStore } from "@/lib/work/workSideStore";
import { useStore } from "@/store";
import type { Agent, Project } from "@/types";
import "@/index.css";

const scene = new URLSearchParams(location.search).get("scene") ?? "work";
setLang("en");
exposeQaHarnessGlobals(window, useStore, undefined);

const ORG = "org-personal";
const CONVERSATION = "dm-login-fix";
const PROVIDER_CONVERSATION_ID = "conv-login-fix-1";
const TERMINAL_EPOCH = "epoch-login-fix-1";
const NOW = Date.UTC(2026, 11, 21, 18, 44, 0);

const project: Project = {
	id: "proj-dure",
	name: "dure",
	kind: "local",
	path: "/Users/dev/dure",
	isRepo: true,
};

const leadAgent: Agent = {
	id: "agent-lead",
	name: "dure-lead",
	nameSupplied: true,
	provider: "claude",
	projectId: project.id,
	sessionId: "session-lead",
	sessionKind: "pty",
	worktreePath: "/Users/dev/dure",
	branch: "main",
};

const workerAgent: Agent = {
	id: "agent-login-fix",
	name: "login-fix",
	nameSupplied: true,
	provider: "claude",
	projectId: project.id,
	sessionId: "session-login-fix",
	sessionKind: "pty",
	conversationId: PROVIDER_CONVERSATION_ID,
	worktreePath: "/Users/dev/dure/.worktrees/login-fix",
	branch: "login-fix",
	accountId: "acc-work",
	runParent: { agentId: leadAgent.id },
	runtimeBinding: {
		schemaVersion: 1,
		runtime: "hmux_managed_v1",
		source: "local",
		hostId: "local",
		sessionId: "session-login-fix",
		workspaceId: "workspace-dure",
		conversationIdentity: {
			schemaVersion: 1,
			terminalEpoch: TERMINAL_EPOCH,
			sessionId: "session-login-fix",
			workspaceId: "workspace-dure",
			revision: "2",
			observedThroughOutputSeq: "12",
			providerId: "claude",
			conversationId: PROVIDER_CONVERSATION_ID,
			source: "provider_event",
		},
	},
};

const bridge = (window as unknown as {
	__TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown) => Promise<unknown> };
}).__TAURI_INTERNALS__;
const canned = bridge.invoke.bind(bridge);
bridge.invoke = (cmd, args) => {
	if (cmd === "read_provider_conversation_transcript") {
		return Promise.resolve({
			schemaVersion: 1,
			provider: "claude",
			conversationId: PROVIDER_CONVERSATION_ID,
			historyComplete: true,
			entries: [
				{
					role: "user",
					text: "Fix the sign-in error people get after a token expires, and add regression tests for expired refresh tokens.",
				},
				{
					role: "agent",
					text: "I traced the sign-in failure to refreshToken() swallowing the expired-session error instead of clearing the stale cookie. I updated the handler to reset the session and return a clear message.",
				},
				{
					role: "user",
					text: "Start fresh and run the auth test suite to verify.",
				},
			],
			tools: [
				{
					afterEntries: 1,
					callId: "call-read-1",
					name: "Read",
					state: "completed",
					input: { file_path: "src/lib/auth/tokens.ts" },
				},
				{
					afterEntries: 1,
					callId: "call-edit-1",
					name: "Edit",
					state: "completed",
					input: { file_path: "src/lib/auth/tokens.ts" },
				},
				{
					afterEntries: 3,
					callId: "call-bash-1",
					name: "Bash",
					state: "running",
					input: { command: "pnpm vitest run src/lib/auth/tokens.test.ts" },
				},
			],
		});
	}
	return canned(cmd, args);
};

useStore.setState({
	projects: [project],
	agents: [leadAgent, workerAgent],
	accounts: [
		{ id: "acc-work", provider: "claude", name: "Work", dir: "/Users/dev/.dure/accounts/claude-work" },
		{ id: "acc-personal", provider: "claude", name: "Personal", dir: "/Users/dev/.dure/accounts/claude-personal" },
	],
	sessionAgentRuntimeState: {
		[workerAgent.sessionId]: {
			terminalEpoch: TERMINAL_EPOCH,
			revision: "2",
			observedThroughOutputSeq: "12",
			source: "provider_event",
			lifecycle: "running",
			activity: "working",
			attention: "none",
			turnCompletedCount: "1",
		},
	},
});

const SEEDED: FakeOrganization = {
	workspace: { id: ORG, name: "Personal", principal: "prn-me", personal: true },
	granted: ["organization.read"],
	people: [
		{ kind: "person", id: "prn-me", name: "You", handle: "you" },
		{ kind: "agent", id: "prn-login-fix", name: "login-fix", handle: "login-fix", agentId: workerAgent.id },
	],
	conversations: [
		{
			conversation: { id: CONVERSATION, kind: "dm", visibility: "private", name: "login-fix", lastSeq: 2 },
			members: ["prn-me", "prn-login-fix"],
			messages: [
				{
					id: "m-1",
					conversation: CONVERSATION,
					seq: 1,
					author: "prn-login-fix",
					createdAtMs: NOW - 2 * 60_000,
					body: "Two ways to fix the sign-in error after a token expires: keep the old tokens with a migration, or start fresh and sign everyone out once.",
					mentions: [],
					clientId: "cid-1",
					replies: 0,
					verified: "agent",
					reactions: [],
				},
				{
					id: "m-2",
					conversation: CONVERSATION,
					seq: 2,
					author: "prn-me",
					createdAtMs: NOW - 60_000,
					body: "Start fresh. Keep the notice short and clear.",
					mentions: [],
					clientId: "cid-2",
					replies: 0,
					verified: "signed",
					reactions: [],
				},
			],
			lastReadSeq: 2,
			granted: ["conversation.read", "message.post"],
		},
	],
	unsent: [],
};

const ROW: WorkRow = {
	key: `local\n${workerAgent.id}`,
	waits: false,
	agent: {
		id: workerAgent.id,
		profile: "local",
		managed: true,
		leads: false,
		needsPerson: false,
		session: "live",
		app: workerAgent,
	},
	direct: {
		key: `local\n${CONVERSATION}`,
		conversation: CONVERSATION,
		kind: "dm",
		with: [{ principal: "prn-login-fix", kind: "agent", agentId: workerAgent.id, name: workerAgent.name }],
		newest: {
			seq: 2,
			atMs: NOW - 60_000,
			author: "prn-me",
			text: "Start fresh. Keep the notice short and clear.",
			files: 0,
		},
		unread: 0,
		lastReadSeq: 2,
		source: { profile: "local" },
		notSent: false,
	},
};

if (scene !== "restore") {
	useWorkSideStore.getState().openTab(ROW.key, scene === "about" ? "about" : "work");
}

const host = createFakeTeamHost([SEEDED]);
const store = createTeamClientStore(host.client);
await store.start();
store.show(conversationKey(ORG, CONVERSATION));
await new Promise((done) => setTimeout(done, 50));

function WorkSideFixture() {
	const state = useSyncExternalStore(
		(listener) => store.subscribe(listener),
		() => store.getState(),
	);
	const actions = useMemo(() => channelsActions(store, host.client), []);
	const appAgents = useMemo(
		() => new Map([[workerAgent.id, { provider: workerAgent.provider, title: workerAgent.name }]]),
		[],
	);
	const snapshot = useMemo(
		() => withAppAgents(channelsSnapshot(state, ORG, false), appAgents),
		[state, appAgents],
	);
	const source = useMemo(() => ({ snapshot, actions }), [snapshot, actions]);

	return (
		<TooltipProvider>
			<div className="flex h-screen w-screen bg-background p-3">
				<div className="pane-card-surface flex min-h-0 flex-1 overflow-hidden rounded-[var(--glass-radius-pane)] bg-glass-pane">
					<TeamChannelsProvider source={source}>
						<WorkDirectConversation row={ROW} />
					</TeamChannelsProvider>
				</div>
			</div>
		</TooltipProvider>
	);
}

const root = document.getElementById("root");
if (root) createRoot(root).render(<WorkSideFixture />);
