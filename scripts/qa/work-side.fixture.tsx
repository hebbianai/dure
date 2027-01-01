// The Work conversation's right side (#2651) with its tabs Work, Team, Files,
// and About, over the canned backend of `pnpm ui:capture`. `?scene=` picks what
// shows: `work` (the default) shows a real live session transcript with a
// running step; `about` shows the agent's details and actions, and
// `about-kept`, `about-kept-all`, `about-kept-failed` and
// `about-kept-all-failed` a change kept for the working agent until it rests
// (its model; its model, effort and account; either one not applied),
// and `about-move` and `about-move-failed` a move to another provider kept so; `team` shows a
// lead agent's Team tab with one row per job (Waits for you, In progress, and
// Finished folded), and its scenes across computers
// (work-side.fixture-servers.ts); `files` shows the Files tab; `file-preview`
// shows an in-side file preview; `restore` uses the window's saved state,
// including a closed panel.
import { useMemo, useSyncExternalStore } from "react";
import { createRoot } from "react-dom/client";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { TooltipProvider } from "@/components/ui/tooltip";
import { WorkDirectConversation } from "@/components/work/WorkDirectConversation";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { useAgentUnfinished } from "@/lib/agents/agentUnfinishedStore";
import { hmuxSessionMetadataKey } from "@/lib/hmux/identity/hmuxSessionMetadata";
import { ensureLangLoaded, setLang } from "@/lib/i18n";
import { bytesToBase64 } from "@/lib/platform/base64";
import { exposeQaHarnessGlobals } from "@/lib/qa/qaHarnessGlobals";
import { channelsActions, channelsSnapshot } from "@/lib/team/client/channelsSource";
import { createFakeTeamHost, type FakeOrganization } from "@/lib/team/client/fakeTeamClient";
import { createTeamClientStore } from "@/lib/team/client/teamClientStore";
import { conversationKey } from "@/lib/team/teamModel";
import type { AgentRuntimeAtRestV1 } from "@/lib/agents/agentRuntimeAtRestTypes";
import { withAppAgents } from "@/lib/work/directConversationView";
import { useWorkSideStore } from "@/lib/work/workSideStore";
import { agentRuntimeBackendEnvelope, agentRuntimeProjectionContext, nativeRuntimeReceipt } from "@/test/dureAgentRuntimeFixtures";
import { useStore } from "@/store";
import type { Agent, Project } from "@/types";
import { issueTitles, teamProgress } from "./work-side.fixture-issues";
import { teamAcrossComputers } from "./work-side.fixture-servers";
import "@/index.css";

const scene = new URLSearchParams(location.search).get("scene") ?? "work";
const lang = scene.endsWith("-ko") ? "ko" : "en";
await ensureLangLoaded(lang);
setLang(lang);
document.documentElement.lang = lang;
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
const isAbout = scene.startsWith("about");
const keptAll = scene.startsWith("about-kept-all");
const keptMove = scene.startsWith("about-move");
/** The change About keeps for the working agent, in the `about-kept` and
 * `about-move` scenes. */
const keptChange: AgentRuntimeAtRestV1 | undefined = keptMove || scene.startsWith("about-kept")
	? {
			changeId: "kept-login-fix-1",
			askedRevision: 1,
			choice: keptMove ? { moveTo: { providerId: "codex", account: { id: "codex-work" } } } : {
				model: { id: "claude-sonnet-4-6" },
				...(keptAll
					? { effort: { id: "medium" }, account: { id: "acc-personal" } }
					: {}),
			},
			askedAtMs: NOW - 30_000,
			deadlineMs: NOW - 30_000 + 24 * 60 * 60 * 1000,
			...(scene.includes("-failed") ? { cause: "deadline_passed" } : {}),
		}
	: undefined;
const loginFix: Agent = {
	...childOfLead("agent-login-fix", "login-fix", "claude", "login-fix"),
	...(scene === "work-terminal" ? { nativeView: "terminal" as const } : {}),
	...(keptChange ? { atRest: keptChange } : {}),
	conversationId: PROVIDER_CONVERSATION_ID,
	runtimeBinding: {
		schemaVersion: 1,
		runtime: "hmux_managed_v1",
		source: "local",
		hostId: "local",
		backendProfileId: "local",
		sessionId: "session-agent-login-fix",
		workspaceId: "workspace-dure",
		createIdempotencyKey: "create-login-fix-1",
		stopFence: {
			runnerPrincipal: "principal-qa",
			runnerInstance: "runner-qa",
			channelEpoch: "1",
			hostInstanceId: "host-qa",
			terminalEpoch: TERMINAL_EPOCH,
		},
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

const appProject = { id: "project-1", scopeId: "personal", rootId: "desk", repositoryId: "garden" };
const mail = { id: "a".repeat(32), name: "Studio", address: "studio@example.org",
	projects: [appProject], needsSignIn: false, temporary: false, removing: false };
const second = { ...mail, id: "b".repeat(32), name: "Personal", address: "personal@example.org", needsSignIn: true };
const apps = { issuesHost: "issues.example.org", connections: [mail, second,
	{ ...mail, id: "c".repeat(32), service: "issues", name: "Orchard", address: "Orchard" },
	{ ...mail, id: "d".repeat(32), service: "custom", name: "Library", address: "https://docs.example.org/mcp" },
] };
const aboutApps = scene.startsWith("about-apps");
bridge.invoke = (cmd, args) => {
	if (aboutApps) {
		if (cmd === "mail_connections") return Promise.resolve(apps);
		if (cmd === "mail_projects") return Promise.resolve({ complete: true, projects: [{ project: appProject, name: project.name }] });
		if (cmd === "mail_reconnect" && (args as { id: string }).id === second.id) {
			second.needsSignIn = false;
			return Promise.resolve(apps);
		}
		if (cmd === "dure_backend_request" && (args as { operation: string }).operation === "agent_runtime.projection.inspect") {
			const receipt = nativeRuntimeReceipt({ kind: "provider_default" });
			const authority = receipt.authority.authority;
			Object.assign(authority, loginFix.runtimeBinding?.stopFence, { runtimeWorkspaceId: "workspace-dure" });
			Object.assign(authority.binding, { agentId: loginFix.id, sessionId: loginFix.sessionId });
			receipt.agentId = loginFix.id;
			return Promise.resolve({
				...agentRuntimeBackendEnvelope(),
				result: { schemaVersion: 1, state: "stable", receipt, projectionContext: agentRuntimeProjectionContext(loginFix.id) },
			});
		}
	}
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
			for (const [key, title] of Object.entries(issueTitles)) {
				repository[`i${key}`] = {
					number: Number(key), title, state: "OPEN",
					url: `https://github.com/hebbianai/dure/issues/${key}`,
				};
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

const isTeam = scene.startsWith("team");
const progressScene = scene.startsWith("team-progress");
const solo = scene === "team-solo";
const progress = progressScene || solo
	? teamProgress(solo, NOW, leadAgent, benchRunner, tokenMigration)
	: undefined;
const acrossComputers = teamAcrossComputers(scene, {
	project,
	lead: leadAgent,
	here: [tokenMigration, loginFix, sessionCleanup],
	there: [benchRunner, loginTests, docsSite],
	finished: [finishedOne, finishedTwo],
});
const isApproval = scene === "work-approval";
const isNarrow = scene === "work-narrow";
const isFiles =
	scene === "files" ||
	scene === "file-preview" ||
	scene === "file-preview-log" ||
	scene === "file-preview-html";
const isHtmlPreview = scene === "file-preview-html";

const RELEASE_NOTES_TEXT = `# Dure 0.2.154

## Sign-in recovery
- Clear stale refresh cookies when the provider returns \`expired_token\`.
- Surface a plain notice instead of looping on a silent 401.
- Regression tests added in \`src/lib/auth/tokens.test.ts\`.

## Verification
- Verified local refresh recovery across two accounts.
- Confirmed signed-out sessions prompt once and return cleanly.
`;

const AUTH_TRACE_TEXT = [
	"18:30:10.041 INFO  auth.refresh  starting token refresh for account=work endpoint=https://auth.example.com/oauth/token?grant_type=refresh_token&client_id=dure-desktop",
	"18:30:10.318 WARN  auth.refresh  provider returned status=401 error=expired_token request_id=req_01JFK7Q2V4R8P9W3X6M1N0B5C2",
	"18:30:10.319 INFO  auth.session  clearing stale refresh cookie and marking account needs_reauth",
	"18:30:10.322 INFO  auth.notice   emitted plain sign-in prompt to Work conversation conv-login-fix-1",
	"18:30:11.104 INFO  auth.session  idle; waiting for fresh sign-in",
	"18:30:12.008 INFO  auth.tests    tokens.test.ts: expired refresh cookie cleared without retry loop (passed)",
	"18:30:12.019 INFO  auth.tests    tokens.test.ts: plain notice shown once on 401 (passed)",
].join("\n");

const RELEASE_NOTES_BYTES = new TextEncoder().encode(RELEASE_NOTES_TEXT);
const AUTH_TRACE_BYTES = new TextEncoder().encode(AUTH_TRACE_TEXT);

const SIGNIN_REPORT_TEXT = `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<style>
  *{box-sizing:border-box}
  body{margin:0;padding:24px;font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",sans-serif;background:#f8fafc;color:#0f172a;line-height:1.5}
  .wrap{max-width:720px;margin:0 auto}
  .eyebrow{font-size:11px;font-weight:700;letter-spacing:.08em;text-transform:uppercase;color:#2563eb}
  h1{margin:4px 0 6px;font-size:22px;line-height:1.25}
  .sub{margin:0 0 18px;font-size:13px;color:#475569}
  .grid{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:10px;margin-bottom:18px}
  .kpi{background:#fff;border:1px solid #e2e8f0;border-radius:10px;padding:12px 14px}
  .kpi-label{font-size:11px;color:#64748b}
  .kpi-val{font-size:20px;font-weight:700;margin-top:2px}
  .ok{color:#059669}
  table{width:100%;border-collapse:collapse;background:#fff;border:1px solid #e2e8f0;border-radius:10px;overflow:hidden;font-size:13px}
  th,td{text-align:left;padding:10px 12px;border-bottom:1px solid #e2e8f0}
  th{background:#f1f5f9;font-size:11px;text-transform:uppercase;letter-spacing:.05em;color:#475569}
  tr:last-child td{border-bottom:0}
</style>
<script>window.__shouldNotRun = true;</script>
</head>
<body>
  <div class="wrap">
    <div class="eyebrow">Sign-in Recovery · Audit</div>
    <h1>Token Refresh Verification Report</h1>
    <p class="sub">Expired refresh cookie recovery across two desktop accounts after PR #414.</p>
    <div class="grid">
      <div class="kpi"><div class="kpi-label">Suites passed</div><div class="kpi-val ok">18 / 18</div></div>
      <div class="kpi"><div class="kpi-label">Retry loops</div><div class="kpi-val">0</div></div>
      <div class="kpi"><div class="kpi-label">Mean recovery</div><div class="kpi-val">142 ms</div></div>
    </div>
    <table>
      <thead><tr><th>Scenario</th><th>Result</th><th>Notes</th></tr></thead>
      <tbody>
        <tr><td>Expired refresh token</td><td class="ok">Pass</td><td>Cookie cleared, single notice emitted</td></tr>
        <tr><td>Revoked session</td><td class="ok">Pass</td><td>Signed out cleanly without silent 401 loop</td></tr>
        <tr><td>Multi-account switch</td><td class="ok">Pass</td><td>Sibling account session unaffected</td></tr>
      </tbody>
    </table>
  </div>
</body>
</html>`;
const SIGNIN_REPORT_BYTES = new TextEncoder().encode(SIGNIN_REPORT_TEXT);

const SIGNIN_REPORT_ATTACHMENT = {
	id: "att-signin-report",
	name: "sign-in-audit.html",
	mediaType: "text/plain",
	bytes: SIGNIN_REPORT_BYTES.length,
	sha256: "3".repeat(64),
};

const RELEASE_NOTES_ATTACHMENT = {
	id: "att-release-notes",
	name: "0.2.154-release-notes.md",
	mediaType: "text/plain",
	bytes: RELEASE_NOTES_BYTES.length,
	sha256: "1".repeat(64),
};

const AUTH_TRACE_ATTACHMENT = {
	id: "att-auth-trace",
	name: "token-refresh-trace.log",
	mediaType: "text/plain",
	bytes: AUTH_TRACE_BYTES.length,
	sha256: "2".repeat(64),
};

useStore.setState({
	projects: [project],
	agentRuntimeLaunchPresentation: {
		[loginFix.id]: {
			ownerKey: "owner-login-fix",
			routeAuthority: {
				schemaVersion: 1,
				profileId: "local",
				revision: `sha256:${"a".repeat(64)}`,
				backend: { id: "dure-local", generation: "backend-1" },
				target: { source: "local", hostId: "local" },
			},
			selectionRevision: 1,
			launchSelection: {
				model: "claude-opus-4-6",
				effort: "high",
				permissionMode: "default",
			},
		},
	},
	agents: progress?.agents ?? [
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
	...acrossComputers,
	accounts: [
		{ id: "acc-work", provider: "claude", name: "Work", dir: "/Users/dev/.dure/accounts/claude-work" },
		{ id: "acc-personal", provider: "claude", name: "Personal", dir: "/Users/dev/.dure/accounts/claude-personal" },
	],
	hmuxSessionMetadata: {
		[hmuxSessionMetadataKey("workspace-dure", "session-agent-login-fix")]: {
			sessionId: "session-agent-login-fix",
			workspaceId: "workspace-dure",
			lifecycle: "ready",
			terminalEpoch: TERMINAL_EPOCH,
			outputSeq: "12",
			capabilities: ["agent_prompt_while_working_v1"],
		},
	},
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
			: isApproval
				? {
						terminalEpoch: TERMINAL_EPOCH,
						revision: "2",
						observedThroughOutputSeq: "12",
						source: "provider_event",
						lifecycle: "running",
						activity: "waiting",
						attention: "approval_required",
						attentionId: "att-approval-1",
						approvalRequest: {
							toolName: "Bash",
							summary: "pnpm vitest run src/lib/auth/tokens.test.ts",
							choices: ["approve", "approve_always", "deny"],
							alwaysRule: "Bash(pnpm vitest run:*)",
							dialogName: "approve Bash",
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
						programStatus: {
							state: "working",
							message: "Running auth tests",
						},
					},
	},
});

useAgentAttention.setState({
	displayStates: {
		[tokenMigration.id]: "input",
		[loginFix.id]: isTeam ? "input" : isApproval ? "blocked" : "working",
		[benchRunner.id]: "working",
		[loginTests.id]: "working",
		[sessionCleanup.id]: "working",
		[docsSite.id]: "waiting",
		[finishedOne.id]: "exited",
		[finishedTwo.id]: "exited",
	},
});

const shownAgent = isTeam ? (acrossComputers?.agents[0] ?? leadAgent) : loginFix;
const conversationId = isTeam ? "dm-dure-lead" : "dm-login-fix";
const principalId = isTeam ? "prn-dure-lead" : "prn-login-fix";
const teamQuestion = progressScene || solo ? "Who is working on #5212?" : "Who checks the help page?";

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
							body: progressScene || solo
								? "I finished the analysis for #5212. The refresh step uses the old token."
								: "The login work is split in three. login-fix does the error itself, token-migration the old tokens, docs-site the help page.",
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
							body: teamQuestion,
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
							attachments: isHtmlPreview
								? [SIGNIN_REPORT_ATTACHMENT]
								: [RELEASE_NOTES_ATTACHMENT],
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
			text: isTeam ? teamQuestion : "Start fresh. Keep the notice short and clear.",
			files: 0,
		},
		unread: 0,
		lastReadSeq: 2,
		source: { profile: "local" },
		notSent: false,
	},
};

if (progress) {
	useAgentUnfinished.getState().applyProgress("local", progress.items);
	useWorkSideStore.getState().setWidth(ROW.key, scene.endsWith("-narrow") ? 320 : 460);
}

if (scene === "file-preview") {
	useWorkSideStore.getState().openFilePreview(ROW.key, {
		conversation: conversationKey(ORG, conversationId),
		attachment: RELEASE_NOTES_ATTACHMENT,
		seq: 3,
	});
} else if (scene === "file-preview-log") {
	useWorkSideStore.getState().openFilePreview(ROW.key, {
		conversation: conversationKey(ORG, conversationId),
		attachment: AUTH_TRACE_ATTACHMENT,
		seq: 1,
	});
} else if (scene === "file-preview-html") {
	useWorkSideStore.getState().openFilePreview(ROW.key, {
		conversation: conversationKey(ORG, conversationId),
		attachment: SIGNIN_REPORT_ATTACHMENT,
		seq: 3,
	});
} else if (scene !== "restore") {
	useWorkSideStore
		.getState()
		.openTab(
			ROW.key,
			isAbout
				? "about"
				: isTeam
					? "team"
					: isFiles
						? "files"
						: "work",
		);
}

if (aboutApps) useWorkSideStore.getState().setWidth(ROW.key, scene.includes("narrow") ? 304 : 460);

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
				dataB64: bytesToBase64(
					attachment.id === SIGNIN_REPORT_ATTACHMENT.id
						? SIGNIN_REPORT_BYTES
						: attachment.id === RELEASE_NOTES_ATTACHMENT.id
							? RELEASE_NOTES_BYTES
							: AUTH_TRACE_BYTES,
				),
			}),
			readAttachmentHead: async (_key: unknown, attachment: { id: string }) => ({
				bytes:
					attachment.id === SIGNIN_REPORT_ATTACHMENT.id
						? SIGNIN_REPORT_BYTES
						: attachment.id === RELEASE_NOTES_ATTACHMENT.id
							? RELEASE_NOTES_BYTES
							: AUTH_TRACE_BYTES,
				whole: true,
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
				<div
					className="pane-card-surface flex min-h-0 flex-1 overflow-hidden rounded-[var(--glass-radius-pane)] bg-glass-pane"
					style={isNarrow ? { maxWidth: 608, margin: "0 auto" } : undefined}
				>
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

// Show the release as well as the open jobs. The normal Team scene stays folded.
if (root && progressScene) {
	const observer = new MutationObserver(() => {
		const toggle = root.querySelector<HTMLButtonElement>('[data-slot="work-side-team"] button[aria-expanded="false"]');
		if (!toggle) return;
		observer.disconnect();
		toggle.click();
	});
	observer.observe(root, { childList: true, subtree: true });
}
