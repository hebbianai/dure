// The Work list at its narrowest (304 px) with what a row says of the person's
// own newest message, over the canned backend of `pnpm ui:capture`: nobody
// knows whether its agent has it (#4301), for an agent that isn't running and
// for one that is; it waits for an agent that isn't running; and, last, an
// agent at work. `?scene=en|ko` picks the language.
import { createRoot } from "react-dom/client";
import { TooltipProvider } from "@/components/ui/tooltip";
import { WorkConversationList } from "@/components/work/WorkConversationList";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { ensureLangLoaded, setLang } from "@/lib/i18n";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import type { DirectConversationsState } from "@/lib/team/direct/directConversations";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";
import "@/index.css";

const lang = new URLSearchParams(location.search).get("scene") === "ko" ? "ko" : "en";
await ensureLangLoaded(lang);
setLang(lang);
document.documentElement.lang = lang;
const ME = "prn-me";
const NOW = Date.now();
const TALKS = [
	{ name: "sign-in-page", state: "exited", minutes: 2, fact: { messagesUnconfirmed: true }, en: "Please make it easy to read on small screens.", ko: "작은 화면에서도 읽기 쉽게 해 주세요." },
	{ name: "release-notes", state: "waiting", minutes: 6, fact: { messagesUnconfirmed: true }, en: "Add the part about accounts.", ko: "계정 부분도 넣어 주세요." },
	{ name: "ci-speed", state: "exited", minutes: 14, fact: {}, en: "Run the slow checks only before a merge.", ko: "느린 검사는 병합 전에만 돌려 주세요." },
	{ name: "search-index", state: "working", minutes: 47, fact: {}, en: "Rebuild the index tonight.", ko: "오늘 밤에 색인을 다시 만들어 주세요." },
] as const;

const state: DirectConversationsState = {
	rows: TALKS.map(({ name, minutes, fact, ...words }) => ({
		key: `local dm-${name}`,
		source: { profile: "local" },
		conversation: `dm-${name}`,
		kind: "dm",
		with: [{ principal: `prn-${name}`, kind: "agent", agentId: `agent-${name}`, name }],
		newest: { seq: 1, atMs: NOW - minutes * 60_000, author: ME, text: words[lang], files: 0 },
		unread: 0,
		lastReadSeq: 1,
		notSent: false,
		...fact,
	})),
	sources: [{ profile: "local", state: "ready", notSent: [] }],
	unread: 0,
	asking: 0,
	more: false,
};
Object.assign(directConversations(), {
	getState: () => state,
	subscribe: () => () => {},
	watch: () => () => {},
	setSources: () => {},
	heardReadMark: () => {},
});

useStore.setState({
	projects: [],
	agents: TALKS.map(({ name }) => agentFixture({ id: `agent-${name}`, name, displayName: name, nameSupplied: true, sessionId: `session-${name}` })),
});
useAgentAttention.setState({ displayStates: Object.fromEntries(TALKS.map(({ name, state }) => [`agent-${name}`, state])) });
useWorkConversationStore.setState({ opening: null, all: true });

createRoot(document.getElementById("root")!).render(
	<TooltipProvider>
		<div className="flex h-screen bg-sidebar text-foreground" style={{ width: 304 }}>
			<WorkConversationList className="w-full pt-2" />
		</div>
	</TooltipProvider>,
);
