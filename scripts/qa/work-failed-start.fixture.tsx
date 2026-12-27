// Work with an agent whose start failed (#3532), over the canned backend of
// `pnpm ui:capture`: its row in the list, and why over its conversation's box
// with the two ways out. `?scene=` picks what shows: `failed` (the default)
// is a chat program that didn't start; `cut` a start that was cut off;
// `retrying` another try under way; `remove` the question before it goes;
// `menu` the row's menu; `ended` one that can only be removed; `narrow` the
// failed one in a narrow column; `waits` and `waits-narrow` one that waits for
// the person's answer about its folder (#3460); `declined` and `declined-menu`
// one whose folder the person didn't trust, beside the failed one (#4391).
import { createRoot } from "react-dom/client";
import { AgentChatSurface } from "@/components/agents/chat/AgentChatSurface";
import { TooltipProvider } from "@/components/ui/tooltip";
import { WorkConversationList } from "@/components/work/WorkConversationList";
import { WorkMain } from "@/components/work/WorkMain";
import { ensureLangLoaded, setLang } from "@/lib/i18n";
import { createFakeTeamHost, type FakeOrganization } from "@/lib/team/client/fakeTeamClient";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import type { DirectConversationsState } from "@/lib/team/direct/directConversations";
import type { FailedStart } from "@/lib/work/failedStart";
import { useFailedStarts } from "@/lib/work/failedStartStore";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { qaChatSessionView } from "@/qa/chatSessionViewFixture";
import { useStore } from "@/store";
import "@/index.css";

const scene = new URLSearchParams(location.search).get("scene") ?? "failed";
const lang = scene.endsWith("-ko") ? "ko" : "en";
await ensureLangLoaded(lang);
setLang(lang);
document.documentElement.lang = lang;
const connection = scene.startsWith("busy") ? "busy" : scene.startsWith("away") ? "unreachable" : undefined;
const ORG = "org-personal";
const ME = "prn-me";
const NOW = Date.now();
const declined = scene.startsWith("declined");
const TALKS = [
	{ name: "improve-the-sign-in", mine: true, minutes: 2, body: "Improve the sign-in page and make it easy to read on small screens." },
	{ name: "release-notes", mine: declined, minutes: 14, body: "The notes for the next release are ready to read." },
	{ name: "ci-speed", mine: false, minutes: 47, body: "The slow checks now run only before a merge." },
];
const FAILED = `local\nagent-${TALKS[0].name}`;
const DECLINED = `local\nagent-${TALKS[1].name}`;

const messages = TALKS.map(({ name, mine, minutes, body }) => ({
	id: `m-${name}`, conversation: `dm-${name}`, seq: 1, author: mine ? ME : `prn-${name}`, body, mentions: [],
	clientId: `cid-${name}`, createdAtMs: NOW - minutes * 60_000, replies: 0, reactions: [],
}));
const seeded: FakeOrganization = {
	workspace: { id: ORG, name: "Personal", principal: ME, personal: true },
	granted: ["organization.read"],
	people: [
		{ kind: "person", id: ME, name: "You", handle: "you" },
		...TALKS.map(({ name }) => ({ kind: "agent" as const, id: `prn-${name}`, name, handle: name, owner: ME, agentId: `agent-${name}` })),
	],
	conversations: TALKS.map(({ name }, at) => ({
		conversation: { id: `dm-${name}`, kind: "dm", visibility: "private", name, lastSeq: 1 },
		members: [ME, `prn-${name}`],
		messages: [messages[at]],
		lastReadSeq: 1,
		granted: ["conversation.read", "message.post"],
	})),
};
const host = createFakeTeamHost([seeded]);
const state: DirectConversationsState = {
	rows: TALKS.map(({ name }, at) => ({
		key: `local dm-${name}`,
		source: { profile: "local" },
		conversation: `dm-${name}`,
		kind: "dm",
		with: [{ principal: `prn-${name}`, kind: "agent", agentId: `agent-${name}`, name }],
		newest: { seq: 1, atMs: messages[at].createdAtMs, author: messages[at].author, text: messages[at].body, files: 0 },
		unread: 0,
		lastReadSeq: 1,
		notSent: false,
	})),
	sources: [{ profile: "local", state: connection ?? "ready", notSent: [] }],
	unread: 0,
	asking: 0,
	more: false,
};
Object.assign(directConversations(), {
	getState: () => state,
	subscribe: () => () => {},
	watch: () => () => {},
	setSources: () => {},
	workspaceOf: () => ({ organization: ORG, person: ME, client: host.client }),
	heardReadMark: () => {},
});

useStore.setState({ projects: [], agents: [] });
useWorkConversationStore.setState({ selected: declined ? DECLINED : FAILED, opening: null, all: true });
const start = {
	agentId: `agent-${TALKS[0].name}`,
	name: TALKS[0].name,
	operationId: "start-qa",
	...(scene === "ended" ? { onlyRemove: true } : {}),
	...(scene === "cut" || scene === "ended"
		? {}
		: { step: { stage: "structured_launch", errorCode: "claude_conversation_host_attach_failed", detail: "host_exited_before_ready", providerId: "claude" } }),
} as FailedStart;
const ended = {
	agentId: `agent-${TALKS[1].name}`, name: TALKS[1].name, operationId: "start-declined",
	onlyRemove: true, folderDeclined: true, startFailedAtMs: NOW - 14 * 60_000,
} as FailedStart;
const narrow = scene.includes("narrow");
const transcript = scene.startsWith("transcript");
const waits = scene.startsWith("waits");
useFailedStarts.setState({
	starts: new Map(waits || connection ? [] : [[FAILED, start], ...(declined ? [[DECLINED, ended] as const] : [])]),
	waits: new Map(waits ? [[FAILED, start]] : []),
	busy: new Set(scene === "retrying" ? [FAILED] : []),
	confirming: scene === "remove" ? FAILED : null,
});

function ServerTranscript() {
	const session = qaChatSessionView({
		identity: { agentId: "agent-sign-in", backendProfileId: "ssh-build", interactionSessionId: "qa-sign-in" },
		rows: [
			lang === "ko" ? "작은 화면에서도 로그인 안내를 읽기 쉽게 바꿔 주세요." : TALKS[0].body,
			lang === "ko" ? "글자 크기를 키웠습니다. 좁은 화면에서 줄바꿈을 확인하고 있습니다." :
				"I increased the text size. I’m checking how the instructions wrap on narrow screens.",
		].map((markdown, index) => ({
			cursor: { epoch: "qa-timeline", sequence: index + 1 },
			item: {
				itemId: `message-${index}`, turnId: null, clientMessageId: null, providerMessageId: null,
				createdAtMs: NOW - (2 - index) * 60_000,
				body: { type: "message", role: index === 0 ? "user" : "assistant", markdown },
			},
		})),
	});
	return <AgentChatSurface session={{ ...session, reconnecting: true, backendWait: "busy", backendServer: "Build room" }} />;
}

createRoot(document.getElementById("root")!).render(
	<TooltipProvider>
		<div className="flex h-screen bg-background text-foreground">
			{!narrow && !transcript && (
				<WorkConversationList className="w-64 shrink-0 border-r border-glass-hairline bg-sidebar pt-2" />
			)}
			<main className={narrow ? "relative w-80" : "relative min-w-0 flex-1"}>
				{transcript ? <ServerTranscript /> : <WorkMain />}
			</main>
		</div>
	</TooltipProvider>,
);

if (scene.endsWith("menu")) {
	const timer = setInterval(() => {
		const row = document.querySelector<HTMLElement>('button[aria-current="true"]');
		if (!row) return;
		clearInterval(timer);
		row.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 90, clientY: 60 }));
	}, 100);
}
