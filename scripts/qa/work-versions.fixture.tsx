// A picture an agent sent again because it changed (#4573), in its Work
// conversation, over the canned backend of `pnpm ui:capture`. `?scene=` picks:
// `three` (the default) has two earlier versions folded, `one` has one,
// `open` shows both, `answered` has one the person wrote back to, which
// stays, and `none` is a picture sent once. `-ko` shows a scene in Korean.
import { useMemo, useSyncExternalStore } from "react";
import { createRoot } from "react-dom/client";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { TooltipProvider } from "@/components/ui/tooltip";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { WorkDirectConversation } from "@/components/work/WorkDirectConversation";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { ensureLangLoaded, setLang } from "@/lib/i18n";
import { exposeQaHarnessGlobals } from "@/lib/qa/qaHarnessGlobals";
import { channelsActions, channelsSnapshot } from "@/lib/team/client/channelsSource";
import { createFakeTeamHost, type FakeOrganization } from "@/lib/team/client/fakeTeamClient";
import { createTeamClientStore } from "@/lib/team/client/teamClientStore";
import type { TeamMessage } from "@/lib/team/teamModel";
import { withAppAgents } from "@/lib/work/directConversationView";
import { useStore } from "@/store";
import type { Agent, Project } from "@/types";
import "@/index.css";

const asked = new URLSearchParams(location.search).get("scene") ?? "three";
const lang = asked.endsWith("-ko") ? "ko" : "en";
const scene = asked.replace(/-ko$/, "");
await ensureLangLoaded(lang);
setLang(lang);
document.documentElement.lang = lang;
exposeQaHarnessGlobals(window, useStore, undefined);

const ORG = "org-personal";
const NOW = Date.now();
const MINUTE = 60_000;
const CONVERSATION = "dm-pricing";
const AGENT_PRINCIPAL = "prn-pricing";
const WORDS =
	lang === "ko"
		? {
				ask: "가격 페이지 시안을 그림으로 보내 주세요.",
				versions: ["첫 시안입니다.", "가운데 요금제를 강조했습니다.", "연간 가격을 더하고 버튼을 맞췄습니다."],
				answer: "가운데 요금제를 더 눈에 띄게 해 주세요.",
			}
		: {
				ask: "Send me a picture of the new pricing page.",
				versions: ["A first draft.", "The middle plan stands out now.", "Added yearly prices and lined up the buttons."],
				answer: "Make the middle plan stand out more.",
			};

/** The pricing page as version `at` draws it. */
function picture(at: number): string {
	const canvas = document.createElement("canvas");
	canvas.width = 720;
	canvas.height = 400;
	const pen = canvas.getContext("2d");
	if (!pen) throw new Error("no canvas");
	pen.fillStyle = "#f6f4ef";
	pen.fillRect(0, 0, 720, 400);
	pen.fillStyle = "#2b2a27";
	pen.font = "600 26px sans-serif";
	pen.fillText("Pricing", 40, 56);
	for (const [index, price] of ["$0", "$12", "$30"].entries()) {
		const strong = at > 0 && index === 1;
		pen.fillStyle = strong ? "#2f5d50" : "#ffffff";
		pen.fillRect(40 + index * 220, strong ? 80 : 96, 200, strong ? 280 : 248);
		pen.fillStyle = strong ? "#ffffff" : "#2b2a27";
		pen.font = "600 30px sans-serif";
		pen.fillText(price, 60 + index * 220, 150);
		pen.font = "15px sans-serif";
		if (at > 1) pen.fillText("billed yearly", 60 + index * 220, 178);
		pen.fillStyle = strong ? "#dfe9e4" : "#d8d3c7";
		pen.fillRect(60 + index * 220, at > 1 ? 296 : 270 + index * 12, 160, 32);
	}
	return canvas.toDataURL("image/png").split(",")[1];
}

const project: Project = { id: "proj-atlas", name: "atlas", kind: "local", path: "/Users/dev/atlas", isRepo: true };
const agent: Agent = {
	id: "agent-pricing",
	name: "pricing",
	nameSupplied: true,
	provider: "claude",
	projectId: project.id,
	sessionId: "session-pricing",
	sessionKind: "pty",
	worktreePath: "/Users/dev/atlas/.worktrees/pricing",
	branch: "agent/pricing",
};
useStore.setState({ projects: [project], agents: [agent] });
useAgentAttention.setState({ displayStates: { [agent.id]: "waiting" } });

const base = { conversation: CONVERSATION, mentions: [], replies: 0, reactions: [] };
/** Version `at` of the picture, as message `seq`. */
const version = (at: number, seq: number, minutesAgo: number, chain: Partial<TeamMessage>): TeamMessage => ({
	...base,
	id: `m-${seq}`,
	seq,
	author: AGENT_PRINCIPAL,
	createdAtMs: NOW - minutesAgo * MINUTE,
	body: WORDS.versions[at],
	clientId: `cid-${seq}`,
	attachments: [{ id: `v${at}`, name: "pricing.png", mediaType: "image/png", bytes: 18_000 + at * 700, sha256: "" }],
	...chain,
});
const mine = (seq: number, minutesAgo: number, body: string): TeamMessage => ({
	...base,
	id: `m-${seq}`,
	seq,
	author: "prn-me",
	createdAtMs: NOW - minutesAgo * MINUTE,
	body,
	clientId: `cid-${seq}`,
});
const THREE = [
	version(0, 2, 21, { replacedBy: 3 }),
	version(1, 3, 14, { replaces: { first: 2 }, replacedBy: 4 }),
	version(2, 4, 3, { replaces: { first: 2 } }),
];
const SENT: Readonly<Record<string, readonly TeamMessage[]>> = {
	none: [version(0, 2, 21, {})],
	one: [version(0, 2, 21, { replacedBy: 3 }), version(1, 3, 14, { replaces: { first: 2 } })],
	answered: [
		version(0, 2, 21, { replacedBy: 4 }),
		mine(3, 18, WORDS.answer),
		version(1, 4, 14, { replaces: { first: 2 } }),
	],
};
const MESSAGES = [mine(1, 30, WORDS.ask), ...(SENT[scene] ?? THREE)];
const LAST = MESSAGES[MESSAGES.length - 1];

const SEEDED: FakeOrganization = {
	workspace: { id: ORG, name: "Personal", principal: "prn-me", personal: true },
	granted: ["organization.read"],
	people: [
		{ kind: "person", id: "prn-me", name: "You", handle: "you" },
		{ kind: "agent", id: AGENT_PRINCIPAL, name: agent.name, handle: agent.name, owner: "prn-me", agentId: agent.id },
	],
	conversations: [
		{
			conversation: { id: CONVERSATION, kind: "dm", visibility: "private", name: agent.name, lastSeq: LAST.seq },
			members: ["prn-me", AGENT_PRINCIPAL],
			messages: MESSAGES,
			lastReadSeq: LAST.seq,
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
		newest: { seq: LAST.seq, atMs: LAST.createdAtMs, author: LAST.author, text: LAST.body, files: 1 },
		unread: 0,
		lastReadSeq: LAST.seq,
		source: { profile: "local" },
		notSent: false,
	},
};

const host = createFakeTeamHost([SEEDED]);
const store = createTeamClientStore(host.client);
await store.start();
store.show(ORG, CONVERSATION);
await new Promise((done) => setTimeout(done, 50));
const actions = {
	...channelsActions(store, host.client),
	readAttachment: async (_key: unknown, attachment: { id: string; mediaType: string }) => ({
		mime: attachment.mediaType,
		dataB64: picture(Number(attachment.id.slice(1))),
	}),
};

function WorkVersionsFixture() {
	const state = useSyncExternalStore(
		(listener) => store.subscribe(listener),
		() => store.getState(),
	);
	const source = useMemo(() => {
		const agents = new Map([[agent.id, { provider: agent.provider, title: agent.name }]]);
		return { snapshot: withAppAgents(channelsSnapshot(state, ORG, false), agents), actions };
	}, [state]);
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
if (root) createRoot(root).render(<WorkVersionsFixture />);
if (scene === "open") {
	for (let tries = 0; tries < 50; tries += 1) {
		const line = document.querySelector<HTMLElement>("[data-slot=team-versions] summary");
		if (line) {
			line.click();
			break;
		}
		await new Promise((done) => setTimeout(done, 50));
	}
}
