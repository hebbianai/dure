// The questions an agent in a terminal asks at once (#2359), on their one card
// in its Work conversation, over the canned backend of `pnpm ui:capture`.
// `?scene=` picks what shows: `one` (the default) is one question, `three`
// three with one that takes several choices and own words, `partly` the same
// with one question answered, `sent` its answers
// once the Host took them, `not-taken` the same question still open 5 seconds
// later, `answered` a question that was answered elsewhere, and `kept` one whose
// Host takes no answers any more, with what the person gave. The choices
// scenes show an ordinary agent message with suggested replies instead.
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
import { ensureLangLoaded, setLang, t } from "@/lib/i18n";
import { exposeQaHarnessGlobals } from "@/lib/qa/qaHarnessGlobals";
import { channelsActions, channelsSnapshot } from "@/lib/team/client/channelsSource";
import { createFakeTeamHost } from "@/lib/team/client/fakeTeamClient";
import { createTeamClientStore } from "@/lib/team/client/teamClientStore";
import { withAppAgents, withBackend } from "@/lib/work/directConversationView";
import { useTeamFlowsView } from "@/lib/team/flows/flowsViewStore";
import { teammateQuestion } from "@/lib/work/teammateText";
import { teammateCheck, TeammateFixture, teammateFixture } from "@/qa/teammateQuestions";
import { useStore } from "@/store";
import { managedAgentFixture, managedBindingFixture } from "@/test/agentFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import type { Project } from "@/types";
import "@/index.css";

const scene = (new URLSearchParams(location.search).get("scene") ?? "one").replace(/-narrow$/, "");
const teammate = scene.startsWith("teammate-");
const suggested = scene.startsWith("choices") || teammate;
const lang = scene.endsWith("-ko") ? "ko" : "en";
await ensureLangLoaded(lang);
setLang(lang);
document.documentElement.lang = lang;
exposeQaHarnessGlobals(window, useStore, undefined);

const bridge = (window as unknown as { __TAURI_INTERNALS__: {
	invoke(command: string, args?: { operation?: string; body?: { place?: { kind: string } } }): Promise<unknown>;
} }).__TAURI_INTERNALS__;
const original = bridge.invoke.bind(bridge);
const route = testDureBackendRouteAuthority("qa-backend", "qa-generation");
bridge.invoke = async (command, args) => command === "dure_backend_request" && args?.operation === "agent_spawn.choose_place"
	? { schemaVersion: 1, backendId: route.backend.id, backendGeneration: route.backend.generation, routeAuthority: route,
		result: teammateCheck(scene, args.body?.place) }
	: original(command, args);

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
	sessionAgentRuntimeState: suggested ? {} : {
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
if (!suggested) useAgentAttention.setState({ displayStates: { [agent.id]: "input" } });
if (!suggested && scene !== "one") {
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
const long = scene === "choices-long";
const choices = long ? [
	"Use a single index shared by all the notebooks in this project",
	"Create a separate index in each notebook so it can move with the notes",
	"Save the index in the cache and rebuild it when the cache is cleared",
	"Keep the index in memory and rebuild it every time the app starts",
	"Use the existing NotesApplicationSearchIndexStorageDirectory setting",
	"Compare the time and disk space each approach needs before deciding",
] : lang === "ko" ? ["노트와 같은 폴더", "서버"] : ["Next to the notes", "On the server"];
const question = lang === "ko" ? "검색 색인을 어디에 저장할까요?" : index.question;
const body = [question, ...choices.map((choice, i) => (i + 1) + ". " + choice)].join("\n");
const sent = scene === "choices-sent";
const guestQuestion = "Can I search my notes while I’m offline?";
const draft = scene === "teammate-warning" ? "Yes. The index is in ~/notes/search." : scene === "teammate-rules" ? "Yes. The app updates the index as you edit.\nIt is in ~/notes/search." : "Yes. The app keeps the search index on this device and updates it as you edit.";
const shared = teammate && scene !== "teammate-off" && scene !== "teammate-invite";
const guest = shared || scene === "teammate-invite"
	? await teammateFixture(shared ? agent.id : "other", agent.name, guestQuestion, scene, draft) : undefined;
const answering = scene === "teammate-answer" || scene === "teammate-warning" || scene === "teammate-rules";
const lastSeq = answering ? 4 : sent ? 3 : 2;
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
				conversation: { id: CONVERSATION, kind: "dm", visibility: "private", name: agent.name, parties: ["prn-me", AGENT_PRINCIPAL], lastSeq },
				members: ["prn-me", AGENT_PRINCIPAL],
				messages: [
					message(1, "prn-me", lang === "ko" ? "노트 앱에 검색 기능을 추가해 주세요." : "Add search to the notes app."),
					teammate ? { ...message(2, AGENT_PRINCIPAL, "Search now works offline. I checked it with the network turned off."), clientId: `reply-${"1".repeat(64)}-1` } : suggested
						? { ...message(2, AGENT_PRINCIPAL, body), choices }
						: message(2, AGENT_PRINCIPAL, "I read how notes are stored. Before I start, I need to know a few things."),
					...(answering ? [
						{ ...message(3, "prn-me", teammateQuestion("Teammate", guestQuestion)), clientId: "question-org-questions-1-0" },
						{ ...message(4, AGENT_PRINCIPAL, draft), clientId: `reply-${"2".repeat(64)}-3` },
					] : []),
					...(sent ? [{ ...message(3, "prn-me", choices[1]), answers: { seq: 2 }, receipt: "sent" as const }] : []),
				],
				lastReadSeq: lastSeq,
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
	waits: !suggested,
	agent: { id: agent.id, profile: "local", managed: false, leads: false, needsPerson: !suggested, session: "live", app: agent },
	direct: {
		key: `local\n${CONVERSATION}`,
		conversation: CONVERSATION,
		kind: "dm",
		with: [{ principal: AGENT_PRINCIPAL, kind: "agent", agentId: agent.id, name: agent.name }],
		newest: {
			seq: lastSeq, atMs: NOW - (10 - lastSeq) * MINUTE, author: sent ? "prn-me" : AGENT_PRINCIPAL,
			text: sent ? choices[1] : suggested ? question : "Before I start", files: 0,
		},
		unread: 0,
		lastReadSeq: lastSeq,
		source: { profile: "local" },
		notSent: false,
	},
};

if (scene === "teammate-link" && guest) useTeamFlowsView.getState().open({ kind: "resumeAgent", setup: guest.channel });
if (scene === "teammate-invite") useTeamFlowsView.getState().open({
	kind: "inviteAgent", agentId: agent.id, agentName: agent.name,
});
function WorkQuestionsFixture() {
	const state = useSyncExternalStore(
		(listener) => store.subscribe(listener),
		() => store.getState(),
	);
	const actions = useMemo(() => {
		const live = channelsActions(store, host.client);
		if (scene === "choices-refused") live.post = async () => ({ taken: false, notice: { reason: "conversation.posts" } });
		return live;
	}, []);
	const appAgents = useMemo(() => new Map([[agent.id, { provider: agent.provider, title: agent.name }]]), []);
	const snapshot = useMemo(() => withBackend(withAppAgents(channelsSnapshot(state, ORG, false), appAgents), {
		answers: suggested,
	}), [state, appAgents]);
	const source = useMemo(() => ({ snapshot, actions }), [snapshot, actions]);
	return (
		<TooltipProvider>
			<div className="flex h-screen w-screen bg-background p-3">
				<div className="pane-card-surface flex min-h-0 min-w-0 flex-1 overflow-hidden rounded-[var(--glass-radius-pane)] bg-glass-pane">
					<TeammateFixture fixture={guest}>
						<TeamChannelsProvider source={source}>
							<WorkDirectConversation row={ROW} />
						</TeamChannelsProvider>
					</TeammateFixture>
				</div>
			</div>
		</TooltipProvider>
	);
}

const root = document.getElementById("root");
if (root && scene === "choices-refused") {
	const observer = new MutationObserver(() => {
		const label = t("team.message.suggestedReplies");
		const reply = root.querySelector<HTMLButtonElement>('[role="group"][aria-label="' + label + '"] button');
		if (!reply) return;
		observer.disconnect();
		reply.click();
	});
	observer.observe(root, { childList: true, subtree: true });
}
if (root) createRoot(root).render(<WorkQuestionsFixture />);
