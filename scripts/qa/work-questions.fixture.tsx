// The questions an agent in a terminal asks at once (#2359), on their one card
// in its Work conversation, over the canned backend of `pnpm ui:capture`.
// `?scene=` picks what shows: `one` (the default) is one question, `three`
// three with one that takes several choices and own words, `partly` the same
// with one question answered, `sent` its answers
// once the Host took them, `not-taken` the same question still open 5 seconds
// later, `answered` a question that was answered elsewhere, and `kept` one whose
// Host takes no answers any more, with what the person gave.
import { useMemo, useSyncExternalStore } from "react";
import { createRoot } from "react-dom/client";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { TooltipProvider } from "@/components/ui/tooltip";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { WorkDirectConversation } from "@/components/work/WorkDirectConversation";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import {
	type NativeAgentQuestionAnswering,
	useNativeAgentQuestionAnswering,
} from "@/lib/agents/chat/nativeAgentQuestionAnswering";
import type { AgentQuestionRequest } from "@/lib/agents/questionRequest";
import { setLang } from "@/lib/i18n";
import { exposeQaHarnessGlobals } from "@/lib/qa/qaHarnessGlobals";
import { channelsActions, channelsSnapshot } from "@/lib/team/client/channelsSource";
import { createFakeTeamHost } from "@/lib/team/client/fakeTeamClient";
import { createTeamClientStore } from "@/lib/team/client/teamClientStore";
import { withAppAgents } from "@/lib/work/directConversationView";
import { useStore } from "@/store";
import { managedAgentFixture, managedBindingFixture } from "@/test/agentFixtures";
import type { Project } from "@/types";
import "@/index.css";

const scene = new URLSearchParams(location.search).get("scene") ?? "one";
setLang("en");
exposeQaHarnessGlobals(window, useStore, undefined);

const ORG = "org-personal";
const NOW = Date.now();
const MINUTE = 60_000;
const CONVERSATION = "dm-search";
const AGENT_PRINCIPAL = "prn-search";
const EPOCH = "terminal-search";
const ATTENTION = "attention-search";

const project: Project = { id: "proj-notes", name: "notes", kind: "local", path: "/Users/dev/notes", isRepo: true };
const agent = managedAgentFixture({
	id: "agent-search",
	name: "search",
	nameSupplied: true,
	provider: "claude",
	projectId: project.id,
	sessionId: "session-search",
	runtimeBinding: managedBindingFixture({ sessionId: "session-search" }),
});

const index = {
	header: "Index",
	question: "Where should the search index live?",
	options: [
		{ label: "SQLite", description: "One file next to the notes" },
		{ label: "PostgreSQL", description: "A server, shared by every device" },
	],
	otherAnswer: true,
} as const;
const three: AgentQuestionRequest["questions"] = [
	index,
	{
		header: "Fields",
		question: "Which parts of a note can be searched?",
		options: [{ label: "Title" }, { label: "Text" }, { label: "Tags" }],
		multiSelect: true,
		otherAnswer: true,
	},
	{
		question: "Rebuild the index on every start?",
		options: [{ label: "Yes" }, { label: "No, only when notes changed" }],
	},
];

const questions = scene === "one" || scene === "answered" ? [index] : three;
const takesAnswers = scene === "one" || scene === "three" || scene === "partly";
const questionRequest: AgentQuestionRequest = {
	questions,
	...(takesAnswers ? { takesAnswers: true as const } : {}),
};
const OUTCOMES: Record<string, NativeAgentQuestionAnswering["outcome"]> = {
	// Ahead of the clock, so that the picture never waits it out.
	sent: { state: "sent", atMs: NOW + 60 * MINUTE },
	"not-taken": { state: "sent", atMs: NOW - MINUTE, late: true },
	answered: { state: "answered", atMs: NOW + 60 * MINUTE },
};

useStore.setState({
	projects: [project],
	agents: [agent],
	sessionAgentRuntimeState: {
		[agent.sessionId]: {
			terminalEpoch: EPOCH,
			revision: "1",
			observedThroughOutputSeq: "1",
			lifecycle: "running",
			activity: "waiting",
			attention: "input_required",
			attentionId: ATTENTION,
			questionRequest,
			source: "provider_event",
		},
	},
});
useAgentAttention.setState({ displayStates: { [agent.id]: "input" } });
if (scene !== "one") {
	useNativeAgentQuestionAnswering.setState({
		byAgent: new Map([
			[
				agent.id,
				{
					terminalEpoch: EPOCH,
					question: { attentionId: ATTENTION, request: questionRequest },
					draft:
						scene === "partly"
							? { selections: { 0: new Set([0]) }, ownWords: {} }
							: {
									selections: { 0: new Set([0]), 1: new Set([0, 1]), 2: new Set([1]) },
									ownWords: questions.length > 1 ? { 1: "The file name of an attachment" } : {},
								},
					outcome: OUTCOMES[scene],
				},
			],
		]),
	});
}

const message = (seq: number, author: string, body: string) => ({
	id: `m-${seq}`,
	conversation: CONVERSATION,
	seq,
	author,
	createdAtMs: NOW - (10 - seq) * MINUTE,
	body,
	mentions: [],
	clientId: `cid-${seq}`,
	replies: 0,
	reactions: [],
});
const host = createFakeTeamHost([
	{
		workspace: { id: ORG, name: "Personal", principal: "prn-me", personal: true },
		granted: ["organization.read"],
		people: [
			{ kind: "person", id: "prn-me", name: "You", handle: "you" },
			{ kind: "agent", id: AGENT_PRINCIPAL, name: agent.name, handle: agent.name, owner: "prn-me", agentId: agent.id },
		],
		conversations: [
			{
				conversation: { id: CONVERSATION, kind: "dm", visibility: "private", name: agent.name, lastSeq: 2 },
				members: ["prn-me", AGENT_PRINCIPAL],
				messages: [
					message(1, "prn-me", "Add search to the notes app."),
					message(2, AGENT_PRINCIPAL, "I read how notes are stored. Before I start, I need to know a few things."),
				],
				lastReadSeq: 2,
				granted: ["conversation.read", "message.post"],
			},
		],
		unsent: [],
	},
]);
const store = createTeamClientStore(host.client);
await store.start();
store.show(ORG, CONVERSATION);
await new Promise((done) => setTimeout(done, 50));

const ROW: WorkRow = {
	key: `local\n${agent.id}`,
	waits: true,
	agent: { id: agent.id, profile: "local", managed: false, leads: false, needsPerson: true, session: "live", app: agent },
	direct: {
		key: `local\n${CONVERSATION}`,
		conversation: CONVERSATION,
		kind: "dm",
		with: [{ principal: AGENT_PRINCIPAL, kind: "agent", agentId: agent.id, name: agent.name }],
		newest: { seq: 2, atMs: NOW - 8 * MINUTE, author: AGENT_PRINCIPAL, text: "Before I start", files: 0 },
		unread: 0,
		lastReadSeq: 2,
		source: { profile: "local" },
		notSent: false,
	},
};

function WorkQuestionsFixture() {
	const state = useSyncExternalStore(
		(listener) => store.subscribe(listener),
		() => store.getState(),
	);
	const actions = useMemo(() => channelsActions(store, host.client), []);
	const appAgents = useMemo(() => new Map([[agent.id, { provider: agent.provider, title: agent.name }]]), []);
	const snapshot = useMemo(() => withAppAgents(channelsSnapshot(state, ORG, false), appAgents), [state, appAgents]);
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
if (root) createRoot(root).render(<WorkQuestionsFixture />);
