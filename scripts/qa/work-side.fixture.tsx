// The Work conversation's right side (#2651) with its tabs Work, Team, and
// About, over the canned backend of `pnpm ui:capture`. `?scene=` picks what
// shows: `work` (the default) shows a real live session transcript with a
// running step; `about` shows the agent's details and actions; `team` shows a
// lead agent's Team tab with one row per job (Waits for you, In progress, and
// Finished folded).
import { useMemo, useSyncExternalStore } from "react";
import { createRoot } from "react-dom/client";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { TooltipProvider } from "@/components/ui/tooltip";
import { WorkDirectConversation } from "@/components/work/WorkDirectConversation";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { setLang } from "@/lib/i18n";
import { exposeQaHarnessGlobals } from "@/lib/qa/qaHarnessGlobals";
import { channelsActions, channelsSnapshot } from "@/lib/team/client/channelsSource";
import { createFakeTeamHost, type FakeOrganization } from "@/lib/team/client/fakeTeamClient";
import { createTeamClientStore } from "@/lib/team/client/teamClientStore";
import { conversationKey } from "@/lib/team/teamModel";
import { withAppAgents } from "@/lib/work/directConversationView";
import { useWorkSideStore } from "@/lib/work/workSideStore";
import { publishAgentSessionLaunchSelection } from "@/lib/workspace/window/agentSessionWindowLaunchSelection";
import { useStore } from "@/store";
import type { Agent, Project } from "@/types";
import "@/index.css";

const scene = new URLSearchParams(location.search).get("scene") ?? "work";
setLang("en");
exposeQaHarnessGlobals(window, useStore, undefined);

const ORG = "org-personal";
const PROVIDER_CONVERSATION_ID = "conv-login-fix-1";
const TERMINAL_EPOCH = "epoch-login-fix-1";
const NOW = Date.UTC(2026, 11, 21, 18, 45, 0);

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

const childOfLead = (
	id: string,
	name: string,
	provider: Agent["provider"],
	branch?: string,
): Agent => ({
	id,
	name,
	nameSupplied: true,
	provider,
	projectId: project.id,
	sessionId: `session-${id}`,
	sessionKind: "pty",
	worktreePath: `/Users/dev/dure/.worktrees/${name}`,
	branch: branch ?? "",
	accountId: "acc-work",
	runParent: { agentId: leadAgent.id },
});

const tokenMigration = childOfLead("agent-token-migration", "token-migration", "claude", "agent/token-migration");
const loginFix: Agent = {
	...childOfLead("agent-login-fix", "login-fix", "claude", "login-fix"),
	conversationId: PROVIDER_CONVERSATION_ID,
	runtimeBinding: {
		schemaVersion: 1,
		runtime: "hmux_managed_v1",
		source: "local",
		hostId: "local",
		sessionId: "session-agent-login-fix",
		workspaceId: "workspace-dure",
		conversationIdentity: {
			schemaVersion: 1,
			terminalEpoch: TERMINAL_EPOCH,
			sessionId: "session-agent-login-fix",
			workspaceId: "workspace-dure",
			revision: "2",
			observedThroughOutputSeq: "12",
			providerId: "claude",
			conversationId: PROVIDER_CONVERSATION_ID,
			source: "provider_event",
		},
	},
};
const benchRunner = childOfLead("agent-bench-runner", "bench-runner", "codex", "agent/faster-start");
const loginTests = childOfLead("agent-login-tests", "login-tests", "codex", "agent/faster-start");
const sessionCleanup = childOfLead("agent-session-cleanup", "session-cleanup", "claude", "agent/session-cleanup");
const docsSite = childOfLead("agent-docs-site", "docs-site", "claude", "agent/docs-site");
const finishedOne = childOfLead("agent-old-1", "token-audit", "claude");
const finishedTwo = childOfLead("agent-old-2", "ci-cache", "codex");

const TEAM_CLAIMS = [
	{
		schemaVersion: 1,
		claimedAtMs: NOW - 2 * 3600_000,
		updatedAtMs: NOW - 60_000,
		claim: {
			repository: "/Users/dev/dure/.git",
			holder: "token-migration",
			sessionId: tokenMigration.sessionId,
			issue: "410",
			branch: "agent/token-migration",
			paths: [],
		},
	},
	{
		schemaVersion: 1,
		claimedAtMs: NOW - 2 * 3600_000,
		updatedAtMs: NOW - 2 * 60_000,
		claim: {
			repository: "/Users/dev/dure/.git",
			holder: "login-fix",
			sessionId: loginFix.sessionId,
			issue: "412",
			branch: "login-fix",
			paths: [],
		},
	},
	{
		schemaVersion: 1,
		claimedAtMs: NOW - 90 * 60_000,
		updatedAtMs: NOW - 10_000,
		claim: {
			repository: "/Users/dev/dure/.git",
			holder: "bench-runner",
			sessionId: benchRunner.sessionId,
			issue: "418",
			branch: "agent/faster-start",
			paths: [],
		},
	},
	{
		schemaVersion: 1,
		claimedAtMs: NOW - 90 * 60_000,
		updatedAtMs: NOW - 15_000,
		claim: {
			repository: "/Users/dev/dure/.git",
			holder: "login-tests",
			sessionId: loginTests.sessionId,
			issue: "418",
			paths: [],
		},
	},
	{
		schemaVersion: 1,
		claimedAtMs: NOW - 60 * 60_000,
		updatedAtMs: NOW - 20_000,
		claim: {
			repository: "/Users/dev/dure/.git",
			holder: "session-cleanup",
			sessionId: sessionCleanup.sessionId,
			issue: "419",
			paths: [],
		},
	},
	{
		schemaVersion: 1,
		claimedAtMs: NOW - 24 * 3600_000,
		updatedAtMs: NOW - 24 * 3600_000,
		claim: {
			repository: "/Users/dev/dure/.git",
			holder: "docs-site",
			sessionId: docsSite.sessionId,
			issue: "409",
			branch: "agent/docs-site",
			paths: [],
		},
	},
];

const ISSUES: Record<
	string,
	{ number: number; title: string; state: string; url: string }
> = {
	"410": {
		number: 410,
		title: "Move the old sign-in tokens",
		state: "OPEN",
		url: "https://github.com/hebbianai/dure/issues/410",
	},
	"412": {
		number: 412,
		title: "Say what went wrong when sign-in fails",
		state: "OPEN",
		url: "https://github.com/hebbianai/dure/issues/412",
	},
	"418": {
		number: 418,
		title: "Start the app faster after signing in",
		state: "OPEN",
		url: "https://github.com/hebbianai/dure/issues/418",
	},
	"419": {
		number: 419,
		title: "Remove sessions nobody can open any more",
		state: "OPEN",
		url: "https://github.com/hebbianai/dure/issues/419",
	},
	"409": {
		number: 409,
		title: "Help page for signing in",
		state: "OPEN",
		url: "https://github.com/hebbianai/dure/issues/409",
	},
};

const PRS: Record<
	string,
	{
		number: number;
		title: string;
		state: string;
		url: string;
		isDraft: boolean;
		baseRef: string;
		requestedReviewers: string[];
		reviewDecision: string;
	}
> = {
	"login-fix": {
		number: 414,
		title: "fix: sign-in errors",
		state: "OPEN",
		url: "https://github.com/hebbianai/dure/pull/414",
		isDraft: false,
		baseRef: "main",
		requestedReviewers: [],
		reviewDecision: "",
	},
	"agent/faster-start": {
		number: 420,
		title: "perf: faster start",
		state: "OPEN",
		url: "https://github.com/hebbianai/dure/pull/420",
		isDraft: false,
		baseRef: "main",
		requestedReviewers: [],
		reviewDecision: "",
	},
	"agent/docs-site": {
		number: 409,
		title: "docs: sign-in help",
		state: "MERGED",
		url: "https://github.com/hebbianai/dure/pull/409",
		isDraft: false,
		baseRef: "main",
		requestedReviewers: [],
		reviewDecision: "",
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
	if (cmd === "dure_backend_request") {
		const req = args as { operation?: string } | undefined;
		if (req?.operation === "work_claim.list") {
			return Promise.resolve({
				schemaVersion: 1,
				backendId: "dure-local",
				backendGeneration: "backend-1",
				routeAuthority: {
					schemaVersion: 1,
					profileId: "local",
					revision: `sha256:${"a".repeat(64)}`,
					backend: { id: "dure-local", generation: "backend-1" },
					target: { source: "local", hostId: "local" },
				},
				result: { schemaVersion: 1, complete: true, claims: TEAM_CLAIMS },
			});
		}
	}
	if (cmd === "agent_pull_request") {
		const req = args as { branch?: string } | undefined;
		const pr = req?.branch ? PRS[req.branch] : undefined;
		return Promise.resolve(pr ? { kind: "open", ...pr } : { kind: "none" });
	}
	if (cmd === "gh_exec") {
		const req = args as { args?: string[] } | undefined;
		const argv = req?.args ?? [];
		if (argv[0] === "api" && argv[1] === "graphql") {
			const repository: Record<string, unknown> = {};
			for (const [key, issue] of Object.entries(ISSUES)) {
				repository[`i${key}`] = issue;
			}
			return Promise.resolve({
				stdout: JSON.stringify({ data: { repository } }),
				stderr: "",
				code: 0,
				timed_out: false,
				missing: false,
			});
		}
	}
	return canned(cmd, args);
};

const isTeam = scene === "team";
const isFiles = scene === "files" || scene === "file-preview";

const RELEASE_NOTES_ATTACHMENT = {
	id: "att-release-notes",
	name: "0.2.154-release-notes.md",
	mediaType: "text/markdown",
	bytes: 2840,
};

const AUTH_TRACE_ATTACHMENT = {
	id: "att-auth-trace",
	name: "token-refresh-trace.log",
	mediaType: "text/plain",
	bytes: 1420,
};

const RELEASE_NOTES_TEXT = `# Dure 0.2.154

## Sign-in recovery
- Clear stale refresh cookies when the provider returns \`expired_token\`.
- Surface a plain notice instead of looping on a silent 401.
- Regression tests added in \`src/lib/auth/tokens.test.ts\`.
`;

useStore.setState({
	projects: [project],
	activeSpaceId: "space-main",
	spaces: [{ id: "space-main", name: "Main", type: "workspace" }],
	layouts: {
		"space-main": {
			panels: {
				"pane-login-fix": {
					id: "pane-login-fix",
					contentComponent: "agent",
					params: { agentRef: { agentId: loginFix.id } },
				},
			},
		},
	},
	agents: [
		leadAgent,
		tokenMigration,
		loginFix,
		benchRunner,
		loginTests,
		sessionCleanup,
		docsSite,
		finishedOne,
		finishedTwo,
	],
	accounts: [
		{ id: "acc-work", provider: "claude", name: "Work", dir: "/Users/dev/.dure/accounts/claude-work" },
		{ id: "acc-personal", provider: "claude", name: "Personal", dir: "/Users/dev/.dure/accounts/claude-personal" },
	],
	sessionAgentRuntimeState: {
		[tokenMigration.sessionId]: {
			terminalEpoch: "epoch-mig",
			revision: "1",
			observedThroughOutputSeq: "1",
			source: "provider_event",
			lifecycle: "running",
			activity: "waiting",
			attention: "input_required",
			attentionId: "att-mig",
			questionRequest: {
				questions: [
					{ question: "Can I run the migration on the test database?", options: [] },
				],
			},
		},
		[loginFix.sessionId]: isTeam
			? {
					terminalEpoch: TERMINAL_EPOCH,
					revision: "2",
					observedThroughOutputSeq: "12",
					source: "provider_event",
					lifecycle: "running",
					activity: "waiting",
					attention: "input_required",
					attentionId: "att-login",
					questionRequest: {
						questions: [
							{ question: "Two things for the notice, and then I send it.", options: [] },
						],
					},
				}
			: {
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

useAgentAttention.setState({
	displayStates: {
		[tokenMigration.id]: "input",
		[loginFix.id]: isTeam ? "input" : "working",
		[benchRunner.id]: "working",
		[loginTests.id]: "working",
		[sessionCleanup.id]: "working",
		[docsSite.id]: "waiting",
		[finishedOne.id]: "exited",
		[finishedTwo.id]: "exited",
	},
});

const shownAgent = isTeam ? leadAgent : loginFix;
const conversationId = isTeam ? "dm-dure-lead" : "dm-login-fix";
const principalId = isTeam ? "prn-dure-lead" : "prn-login-fix";

useWorkSideStore.setState({
	open: true,
	tab:
		scene === "about"
			? "about"
			: isTeam
				? "team"
				: isFiles
					? "files"
					: "work",
	previewFile:
		scene === "file-preview"
			? {
					conversation: conversationKey(ORG, conversationId),
					attachment: RELEASE_NOTES_ATTACHMENT,
					seq: 3,
				}
			: null,
});

publishAgentSessionLaunchSelection("pane-login-fix", {
	presentation: {
		loaded: true,
		hydrationError: false,
		model: "claude-opus-4-6",
		effort: "high",
		permissionMode: "default",
		switching: false,
		error: null,
		observedModel: null,
		catalog: { offered: true, status: "idle" },
		modelOptions: [
			{ value: "claude-opus-4-6", label: "Opus 4.6" },
			{ value: "claude-sonnet-4-6", label: "Sonnet 4.6" },
		],
		effortOptions: [
			{ value: "high", label: "High" },
			{ value: "medium", label: "Medium" },
			{ value: "low", label: "Low" },
		],
		permissionOptions: [],
	},
	run: async () => {},
});

const SEEDED: FakeOrganization = {
	workspace: { id: ORG, name: "Personal", principal: "prn-me", personal: true },
	granted: ["organization.read"],
	people: [
		{ kind: "person", id: "prn-me", name: "You", handle: "you" },
		{
			kind: "agent",
			id: principalId,
			name: shownAgent.name,
			handle: shownAgent.name,
			agentId: shownAgent.id,
		},
	],
	conversations: [
		{
			conversation: { id: conversationId, kind: "dm", visibility: "private", name: shownAgent.name, lastSeq: isTeam ? 2 : 3 },
			members: ["prn-me", principalId],
			messages: isTeam
				? [
						{
							id: "m-1",
							conversation: conversationId,
							seq: 1,
							author: principalId,
							createdAtMs: NOW - 5 * 60_000,
							body: "The login work is split in three. login-fix does the error itself, token-migration the old tokens, docs-site the help page.",
							mentions: [],
							clientId: "cid-1",
							replies: 0,
							verified: "agent",
							reactions: [],
						},
						{
							id: "m-2",
							conversation: conversationId,
							seq: 2,
							author: "prn-me",
							createdAtMs: NOW - 2 * 60_000,
							body: "Who checks the help page?",
							mentions: [],
							clientId: "cid-2",
							replies: 0,
							verified: "signed",
							reactions: [],
						},
					]
				: [
						{
							id: "m-1",
							conversation: conversationId,
							seq: 1,
							author: principalId,
							createdAtMs: NOW - 15 * 60_000,
							body: "Two ways to fix https://github.com/hebbianai/dure/issues/412 after a token expires: keep the old tokens with a migration, or start fresh and sign everyone out once.",
							mentions: [],
							clientId: "cid-1",
							replies: 0,
							verified: "agent",
							reactions: [],
							attachments: [AUTH_TRACE_ATTACHMENT],
						},
						{
							id: "m-2",
							conversation: conversationId,
							seq: 2,
							author: "prn-me",
							createdAtMs: NOW - 5 * 60_000,
							body: "Start fresh. Keep the notice short and clear.",
							mentions: [],
							clientId: "cid-2",
							replies: 0,
							verified: "signed",
							reactions: [],
						},
						{
							id: "m-3",
							conversation: conversationId,
							seq: 3,
							author: principalId,
							createdAtMs: NOW - 60_000,
							body: "Done — opened https://github.com/hebbianai/dure/pull/414 and attached the release notes draft.",
							mentions: [],
							clientId: "cid-3",
							replies: 0,
							verified: "agent",
							reactions: [],
							attachments: [RELEASE_NOTES_ATTACHMENT],
						},
					],
			lastReadSeq: isTeam ? 2 : 3,
			granted: ["conversation.read", "message.post"],
		},
	],
	unsent: [],
};

const ROW: WorkRow = {
	key: `local\n${shownAgent.id}`,
	waits: false,
	agent: {
		id: shownAgent.id,
		profile: "local",
		managed: !isTeam,
		leads: isTeam,
		needsPerson: false,
		session: "live",
		app: shownAgent,
	},
	direct: {
		key: `local\n${conversationId}`,
		conversation: conversationId,
		kind: "dm",
		with: [{ principal: principalId, kind: "agent", agentId: shownAgent.id, name: shownAgent.name }],
		newest: {
			seq: 2,
			atMs: NOW - 60_000,
			author: "prn-me",
			text: isTeam ? "Who checks the help page?" : "Start fresh. Keep the notice short and clear.",
			files: 0,
		},
		unread: 0,
		lastReadSeq: 2,
		source: { profile: "local" },
		notSent: false,
	},
};

const host = createFakeTeamHost([SEEDED]);
const store = createTeamClientStore(host.client);
await store.start();
store.show(conversationKey(ORG, conversationId));
await new Promise((done) => setTimeout(done, 50));

function WorkSideFixture() {
	const state = useSyncExternalStore(
		(listener) => store.subscribe(listener),
		() => store.getState(),
	);
	const actions = useMemo(() => {
		const base = channelsActions(store, host.client);
		return {
			...base,
			readAttachment: async (_key: unknown, attachment: { id: string; mediaType: string }) => ({
				mime: attachment.mediaType,
				dataB64: btoa(
					attachment.id === RELEASE_NOTES_ATTACHMENT.id
						? RELEASE_NOTES_TEXT
						: "18:30:12 refresh_token -> 401 expired_token\n18:30:12 session cleared\n",
				),
			}),
		};
	}, []);
	const appAgents = useMemo(
		() => new Map([[shownAgent.id, { provider: shownAgent.provider, title: shownAgent.name }]]),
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
