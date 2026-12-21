// What the person decided for a project (#2846) in a Work conversation, over
// the canned backend of `pnpm ui:capture`: the line under a question the
// person answered on its card, and the list of what was decided, opened from
// how many stand, beside the project's name in the conversation's head.
// `?scene=` picks what shows: `offer` (the default) is the line before a keep,
// with nothing decided; `kept` is it after one; `left` is a keep that let the
// oldest of a full list go; `few` and `many` are the list with three and
// twenty decisions; `removed` is the list once one was taken away.
import { useEffect, useMemo, useSyncExternalStore } from "react";
import { createRoot } from "react-dom/client";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { TeamDecisionsProvider } from "@/components/team/TeamDecisions";
import { TooltipProvider } from "@/components/ui/tooltip";
import { WorkDirectConversation } from "@/components/work/WorkDirectConversation";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { setLang } from "@/lib/i18n";
import { exposeQaHarnessGlobals } from "@/lib/qa/qaHarnessGlobals";
import { channelsActions, channelsSnapshot } from "@/lib/team/client/channelsSource";
import { createFakeTeamHost, type FakeOrganization } from "@/lib/team/client/fakeTeamClient";
import { createTeamClientStore } from "@/lib/team/client/teamClientStore";
import { createProjectDecisions, type TeamDecision } from "@/lib/team/projectDecisions";
import { withAppAgents } from "@/lib/work/directConversationView";
import { useStore } from "@/store";
import type { Agent, Project } from "@/types";
import "@/index.css";

const scene = new URLSearchParams(location.search).get("scene") ?? "offer";
setLang("en");
exposeQaHarnessGlobals(window, useStore, undefined);

const ORG = "org-personal";
const NOW = Date.now();
const MINUTE = 60_000;
const DAY = 24 * 60 * MINUTE;
const PROJECT = "/Users/dev/dure/.git";
const CONVERSATION = "dm-account-move";
const AGENT_PRINCIPAL = "prn-account-move";

const project: Project = { id: "proj-dure", name: "dure", kind: "local", path: "/Users/dev/dure", isRepo: true };
const agent: Agent = {
	id: "agent-account-move",
	name: "account-move",
	nameSupplied: true,
	provider: "codex",
	projectId: project.id,
	sessionId: "session-account-move",
	sessionKind: "pty",
	worktreePath: "/Users/dev/dure/.worktrees/account-move",
	branch: "agent/account-move",
};
useStore.setState({ projects: [project], agents: [agent] });
useAgentAttention.setState({ displayStates: { [agent.id]: "waiting" } });

/** Others of the project who asked before, by the names the list shows. */
const ASKERS = ["release-notes", "ci-speed", "login-fix", "docs-site"].map((name) => ({
	kind: "agent" as const,
	id: `prn-${name}`,
	name,
	handle: name,
	owner: "prn-me",
}));

const ASKED: readonly [string, string][] = [
	["Store notes: English only, or every locale?", "Every locale"],
	["Run the slow Linux checks on every push, or only before a merge?", "Only before a merge"],
	["The help page has two screenshots of the old login. Replace them or remove them?", "Replace them"],
	["Which branch do release builds come from?", "main, never a release branch"],
	["Squash a pull request's commits when it merges?", "Squash"],
	["A test that fails once in a hundred runs: mark it flaky or fix it first?", "Fix it first"],
	["Keep the old settings file next to the new one for a release?", "No, move it in one step"],
	["Where do new screenshots for the docs go?", "docs/scenes, as HTML"],
	["Name new agents after the job or after the issue?", "After the job"],
	["Write commit messages in the past tense or as commands?", "As commands"],
	["Should the changelog name who made each change?", "No"],
	["When a dependency update breaks a test, pin it or fix the test?", "Fix the test"],
	["Translate new copy now, or leave it to the maintainers?", "Leave it to the maintainers"],
	["Run the database migration on staging first?", "Always staging first"],
	["Use the shared cargo target folder across worktrees?", "No, one per worktree"],
	["Open a draft pull request before review, or only after?", "Only after review"],
	["Keep the beta channel on the newest build?", "Yes"],
	["Close an issue when its pull request merges, or after the release?", "When it merges"],
	["Show times in 24-hour form?", "As the reader's language does"],
	["Ask before adding a new dependency?", "Ask: Scope: runtime only; dev tools are fine"],
];

/** `count` decisions, the newest first decided an hour ago and each older
 * one a day before the one after it. */
function decided(count: number): TeamDecision[] {
	return ASKED.slice(0, count).map(([question, answer], at) => ({
		number: at + 1,
		project: PROJECT,
		question,
		answer,
		askedBy: ASKERS[at % ASKERS.length]?.id ?? AGENT_PRINCIPAL,
		decidedAtMs: NOW - (count - at) * DAY + 23 * 60 * MINUTE,
		conversation: `dm-${ASKERS[at % ASKERS.length]?.name ?? "other"}`,
		seq: 2,
	}));
}

let list: TeamDecision[] = decided(scene === "few" || scene === "removed" ? 3 : scene === "many" || scene === "left" ? 20 : 0);
/** This computer's backend's decisions, as `team.personal_query` and
 * `team.personal_command` answer them. */
const decisions = createProjectDecisions({
	query: async () => ({ schemaVersion: 1, answer: { answer: "decisions", with: list } }),
	command: async (change) => {
		const asked = change as { do: string; number?: number };
		if (asked.do === "remove_decision") {
			list = list.filter((each) => each.number !== asked.number);
			return { schemaVersion: 1, reply: { reply: "done" } };
		}
		const number = Math.max(0, ...list.map((each) => each.number)) + 1;
		const left = list.length >= 20 ? list[0] : undefined;
		list = [
			...list.slice(left ? 1 : 0),
			{
				number,
				project: PROJECT,
				question: "The login tokens from before the move are still there. Keep them, or start fresh?",
				answer: "Start fresh",
				askedBy: AGENT_PRINCIPAL,
				decidedAtMs: NOW - 2 * MINUTE,
				conversation: CONVERSATION,
				seq: 2,
			},
		];
		return { schemaVersion: 1, reply: { reply: "decided", number, ...(left ? { left } : {}) } };
	},
});

const SEEDED: FakeOrganization = {
	workspace: { id: ORG, name: "Personal", principal: "prn-me", personal: true },
	granted: ["organization.read"],
	people: [
		{ kind: "person", id: "prn-me", name: "You", handle: "you" },
		{ kind: "agent", id: AGENT_PRINCIPAL, name: agent.name, handle: agent.name, owner: "prn-me", agentId: agent.id },
		...ASKERS,
	],
	conversations: [
		{
			conversation: { id: CONVERSATION, kind: "dm", visibility: "private", name: agent.name, lastSeq: 3 },
			members: ["prn-me", AGENT_PRINCIPAL],
			messages: [
				{
					id: "m-1",
					conversation: CONVERSATION,
					seq: 1,
					author: AGENT_PRINCIPAL,
					createdAtMs: NOW - 9 * MINUTE,
					body: "The account moved to the new server. Sign-in works there now.",
					mentions: [],
					clientId: "cid-1",
					replies: 0,
					reactions: [],
				},
				{
					id: "m-2",
					conversation: CONVERSATION,
					seq: 2,
					author: AGENT_PRINCIPAL,
					createdAtMs: NOW - 8 * MINUTE,
					body: "The login tokens from before the move are still there. Keep them, or start fresh?",
					mentions: [],
					clientId: "cid-2",
					replies: 0,
					reactions: [],
					ask: {
						response: {
							kind: "select",
							options: [
								{ id: "keep", label: "Keep the old tokens" },
								{ id: "fresh", label: "Start fresh" },
							],
							minSelections: 1,
							maxSelections: 1,
						},
						state: "answered",
						settledBy: 3,
						settledAtMs: NOW - 2 * MINUTE,
						project: PROJECT,
					},
				},
				{
					id: "m-3",
					conversation: CONVERSATION,
					seq: 3,
					author: "prn-me",
					createdAtMs: NOW - 2 * MINUTE,
					body: "Start fresh",
					mentions: [],
					clientId: "cid-3",
					replies: 0,
					reactions: [],
					answers: { seq: 2, value: { kind: "select", optionIds: ["fresh"] } },
				},
			],
			lastReadSeq: 3,
			granted: ["conversation.read", "message.post"],
		},
	],
	unsent: [],
};

const ROW: WorkRow = {
	key: `local\n${agent.id}`,
	waits: false,
	agent: { id: agent.id, profile: "local", managed: false, leads: false, needsPerson: false, session: "live", app: agent },
	direct: {
		key: `local\n${CONVERSATION}`,
		conversation: CONVERSATION,
		kind: "dm",
		with: [{ principal: AGENT_PRINCIPAL, kind: "agent", agentId: agent.id, name: agent.name }],
		newest: { seq: 3, atMs: NOW - 2 * MINUTE, author: "prn-me", text: "Start fresh", files: 0 },
		unread: 0,
		lastReadSeq: 3,
		source: { profile: "local" },
		notSent: false,
	},
};

const host = createFakeTeamHost([SEEDED]);
const store = createTeamClientStore(host.client);
await store.start();
store.show(ORG, CONVERSATION);
await new Promise((done) => setTimeout(done, 50));

/** Clicks each of `selectors` in turn, each once it is there. */
function useClicks(selectors: readonly string[]) {
	useEffect(() => {
		let at = 0;
		const timer = setInterval(() => {
			const selector = selectors[at];
			if (selector === undefined) return clearInterval(timer);
			const button = document.querySelector<HTMLElement>(selector);
			if (!button) return;
			at += 1;
			button.click();
		}, 40);
		return () => clearInterval(timer);
	}, [selectors]);
}

const CLICKS: Record<string, readonly string[]> = {
	kept: ['[data-slot="team-keep-decided"] button'],
	left: ['[data-slot="team-keep-decided"] button'],
	few: ['[data-slot="team-decided-count"]'],
	many: ['[data-slot="team-decided-count"]'],
	removed: ['[data-slot="team-decided-count"]', '[data-slot="team-decided-row"]:nth-child(2) button'],
};
const clicks = CLICKS[scene] ?? [];

function WorkDecisionsFixture() {
	const state = useSyncExternalStore(
		(listener) => store.subscribe(listener),
		() => store.getState(),
	);
	const actions = useMemo(() => channelsActions(store, host.client), []);
	const appAgents = useMemo(() => new Map([[agent.id, { provider: agent.provider, title: agent.name }]]), []);
	const snapshot = useMemo(() => withAppAgents(channelsSnapshot(state, ORG, false), appAgents), [state, appAgents]);
	const source = useMemo(() => ({ snapshot, actions }), [snapshot, actions]);
	useClicks(clicks);
	return (
		<TooltipProvider>
			<div className="flex h-screen w-screen bg-background p-3">
				<div className="pane-card-surface flex min-h-0 flex-1 overflow-hidden rounded-[var(--glass-radius-pane)] bg-glass-pane">
					<TeamChannelsProvider source={source}>
						<TeamDecisionsProvider decisions={decisions}>
							<WorkDirectConversation row={ROW} />
						</TeamDecisionsProvider>
					</TeamChannelsProvider>
				</div>
			</div>
		</TooltipProvider>
	);
}

const root = document.getElementById("root");
if (root) createRoot(root).render(<WorkDecisionsFixture />);
