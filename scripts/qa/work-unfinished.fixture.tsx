// Work list and conversation bar for agents that ended, stopped, or rested
// without finishing (#4859), over the canned backend of `pnpm ui:capture`.
// `?scene=` picks the state:
//   - `empty`: finished/clean agents (no unfinished notices)
//   - `few`: 3 agents, selected ended/rested agent with unpushed commits + last sentence
//   - `stopped`: 3 agents, selected explicitly stopped agent with uncommitted files
//   - `many`: 6 agents mixing stopped, ended (uncommitted + unpushed), rested (0 turns), working, and clean
//   - `narrow`: narrow conversation column with the unfinished bar
//   - `few-ko` / `many-ko`: Korean locale variants
import { createRoot } from "react-dom/client";
import { TooltipProvider } from "@/components/ui/tooltip";
import { WorkConversationList } from "@/components/work/WorkConversationList";
import { WorkMain } from "@/components/work/WorkMain";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { useAgentUnfinished } from "@/lib/agents/agentUnfinishedStore";
import { ensureLangLoaded, setLang } from "@/lib/i18n";
import type { AgentUnfinishedV1 } from "@/lib/ipc/dureAgentUnfinished";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import type { WorkClaimProgressV1 } from "@/lib/ipc/dureWorkClaims";
import {
	createFakeTeamHost,
	type FakeOrganization,
} from "@/lib/team/client/fakeTeamClient";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import type { DirectConversationsState } from "@/lib/team/direct/directConversations";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useStore } from "@/store";
import { managedAgentFixture } from "@/test/agentFixtures";
import "@/index.css";

const scene = new URLSearchParams(location.search).get("scene") ?? "few";
const lang = scene.endsWith("-ko") ? "ko" : "en";
const base = scene.replace(/-ko$/, "");
await ensureLangLoaded(lang);
setLang(lang);
document.documentElement.lang = lang;

const ORG = "org-personal";
const ME = "prn-me";
const NOW = Date.now();
const ALL_TALKS = [
	{
		name: "auth-refresh",
		provider: "codex" as const,
		minutes: 75,
		body: base.startsWith("claim")
			? "I finished the analysis. The refresh step uses the old token."
			: "Updated the token refresh path. Running the integration tests next.",
	},
	{
		name: "worktree-cleanup",
		provider: "claude" as const,
		minutes: 32,
		body: "Edited four files across the worktree pruning pass.",
	},
	{
		name: "mobile-layout",
		provider: "claude" as const,
		minutes: 14,
		body: "Finished the tablet spacing tweaks and pushed the PR.",
	},
	{
		name: "ci-cache",
		provider: "codex" as const,
		minutes: 95,
		body: "Looking into the flaky cache key on Linux runners.",
	},
	{
		name: "search-index",
		provider: "codex" as const,
		minutes: 5,
		body: "Rebuilding the trigram index now.",
	},
	{
		name: "release-notes",
		provider: "claude" as const,
		minutes: 140,
		body: "Drafted the summary section for 0.3.96.",
	},
];

const talks =
	base === "many"
		? ALL_TALKS
		: base === "empty"
			? ALL_TALKS.slice(2, 5)
			: ALL_TALKS.slice(0, 3);

const messages = talks.map(({ name, minutes, body }) => ({
	id: `m-${name}`,
	conversation: `dm-${name}`,
	seq: 1,
	author: `prn-${name}`,
	body,
	mentions: [],
	clientId: `cid-${name}`,
	createdAtMs: NOW - minutes * 60_000,
	replies: 0,
	reactions: [],
}));

const seeded: FakeOrganization = {
	workspace: { id: ORG, name: "Personal", principal: ME, personal: true },
	granted: ["organization.read"],
	people: [
		{ kind: "person", id: ME, name: "You", handle: "you" },
		...talks.map(({ name }) => ({
			kind: "agent" as const,
			id: `prn-${name}`,
			name,
			handle: name,
			owner: ME,
			agentId: `agent-${name}`,
		})),
	],
	conversations: talks.map(({ name }, at) => ({
		conversation: {
			id: `dm-${name}`,
			kind: "dm",
			visibility: "private",
			parties: [ME, `prn-${name}`],
			name,
			lastSeq: 1,
		},
		members: [ME, `prn-${name}`],
		messages: [messages[at]],
		lastReadSeq: 1,
		granted: ["conversation.read", "message.post"],
	})),
};

const host = createFakeTeamHost([seeded]);
const directState: DirectConversationsState = {
	rows: talks.map(({ name }, at) => ({
		key: `local dm-${name}`,
		source: { profile: LOCAL_BACKEND_PROFILE },
		conversation: `dm-${name}`,
		kind: "dm",
		with: [
			{
				principal: `prn-${name}`,
				kind: "agent",
				agentId: `agent-${name}`,
				name,
			},
		],
		newest: {
			seq: 1,
			atMs: messages[at].createdAtMs,
			author: messages[at].author,
			text: messages[at].body,
			files: 0,
		},
		unread: 0,
		lastReadSeq: 1,
		notSent: false,
	})),
	sources: [{ profile: LOCAL_BACKEND_PROFILE, state: "ready", notSent: [] }],
	unread: 0,
	asking: 0,
	more: false,
};

Object.assign(directConversations(), {
	getState: () => directState,
	subscribe: () => () => {},
	watch: () => () => {},
	setSources: () => {},
	workspaceOf: () => ({ organization: ORG, person: ME, client: host.client }),
	heardReadMark: () => {},
});

const agents = talks.map(({ name, provider }) =>
	managedAgentFixture({
		id: `agent-${name}`,
		name,
		provider,
		branch: `agent/${name}`,
		worktreePath: `/repo/.worktrees/${name}`,
		sessionId: `session-${name}`,
	}),
);

useStore.setState({
	projects: [],
	agents,
});

const displayStates: Record<string, "waiting" | "working" | "exited"> = {};
const unfinished = new Map<string, AgentUnfinishedV1>();

for (const agent of agents) {
	displayStates[agent.id] = "waiting";
}

if (base === "few" || base === "narrow") {
	displayStates["agent-auth-refresh"] = "exited";
	displayStates["agent-worktree-cleanup"] = "exited";
	unfinished.set("agent-auth-refresh", {
		agentId: "agent-auth-refresh",
		episode: "rest:turn:abc:ep1:2",
		trigger: "ended",
		worktree: {
			uncommittedFiles: 0,
			unpushedCommits: 2,
			branch: "agent/auth-refresh",
		},
		lastSentence: "Running the integration tests next.",
		observedAtMs: NOW - 75 * 60_000,
	});
	unfinished.set("agent-worktree-cleanup", {
		agentId: "agent-worktree-cleanup",
		episode: "rest:term:ep2:1",
		trigger: "stopped",
		worktree: {
			uncommittedFiles: 4,
			unpushedCommits: 0,
		},
		lastSentence: "Edited four files across the worktree pruning pass.",
		observedAtMs: NOW - 32 * 60_000,
	});
} else if (base === "stopped") {
	displayStates["agent-auth-refresh"] = "exited";
	displayStates["agent-worktree-cleanup"] = "exited";
	unfinished.set("agent-worktree-cleanup", {
		agentId: "agent-worktree-cleanup",
		episode: "rest:term:ep2:1",
		trigger: "stopped",
		worktree: {
			uncommittedFiles: 4,
			unpushedCommits: 1,
			branch: "agent/worktree-cleanup",
		},
		lastSentence: "Edited four files across the worktree pruning pass.",
		observedAtMs: NOW - 32 * 60_000,
	});
} else if (base === "many") {
	displayStates["agent-auth-refresh"] = "exited";
	displayStates["agent-worktree-cleanup"] = "exited";
	displayStates["agent-ci-cache"] = "waiting";
	displayStates["agent-search-index"] = "working";
	displayStates["agent-release-notes"] = "exited";
	unfinished.set("agent-auth-refresh", {
		agentId: "agent-auth-refresh",
		episode: "rest:turn:abc:ep1:2",
		trigger: "ended",
		worktree: {
			uncommittedFiles: 3,
			unpushedCommits: 2,
			branch: "agent/auth-refresh",
		},
		lastSentence: "Running the integration tests next.",
		observedAtMs: NOW - 75 * 60_000,
	});
	unfinished.set("agent-worktree-cleanup", {
		agentId: "agent-worktree-cleanup",
		episode: "rest:term:ep2:1",
		trigger: "stopped",
		worktree: {
			uncommittedFiles: 4,
			unpushedCommits: 0,
		},
		lastSentence: "Edited four files across the worktree pruning pass.",
		observedAtMs: NOW - 32 * 60_000,
	});
	unfinished.set("agent-ci-cache", {
		agentId: "agent-ci-cache",
		episode: "rest:term:ep4:0",
		trigger: "rested",
		cause: "no_completed_turn",
		observedAtMs: NOW - 95 * 60_000,
	});
	unfinished.set("agent-release-notes", {
		agentId: "agent-release-notes",
		episode: "rest:chat:turn-1",
		trigger: "ended",
		cause: "cut_off",
		lastSentence: "Drafted the summary section for 0.3.96.",
		observedAtMs: NOW - 140 * 60_000,
	});
}

useAgentAttention.setState({ displayStates });
useAgentUnfinished
	.getState()
	.applyBatch(
		LOCAL_BACKEND_PROFILE,
		agents.map((a) => a.id),
		unfinished,
	);

const selectedAgent =
	base === "stopped" ? "agent-worktree-cleanup" : agents[0].id;
if (base.startsWith("claim")) {
	const issues = base === "claim-four" || base === "claim-long" ? [5212, 5230, 5234, 5241] : [5212];
	const evidence: WorkClaimProgressV1["evidence"] = base === "claim-interrupted"
		? [{ kind: "queued_start", interrupted: true }]
		: base === "claim-ended" || base === "claim-long"
			? [{ kind: "run", agentId: "worker", status: "ended" }]
			: [{ kind: "run", agentId: selectedAgent, status: "resting" }];
	useAgentUnfinished.getState().applyProgress(LOCAL_BACKEND_PROFILE,
		issues.map((number, i) => ({
			repository: "/repo/.git", issue: `hebbianai/dure#${number}`,
			lead: selectedAgent, owner: null, state: "no_worker", claimedAtMs: NOW + i, evidence,
		})),
	);
}
useWorkConversationStore.setState({
	selected: `local\n${selectedAgent}`,
	opening: null,
	all: true,
});

const narrow = base === "narrow";
createRoot(document.getElementById("root")!).render(
	<TooltipProvider>
		<div className="flex h-screen bg-background text-foreground">
			{!narrow && (
				<WorkConversationList className="w-64 shrink-0 border-r border-glass-hairline bg-sidebar pt-2" />
			)}
			<main
				className={narrow ? "relative w-80" : "relative min-w-0 flex-1"}
				style={base === "claim-long" ? { maxWidth: 400 } : undefined}
			>
				<WorkMain />
			</main>
		</div>
	</TooltipProvider>,
);
