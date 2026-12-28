// The person's first message to an agent that never got it, or may not have
// (#4363), in its Work conversation, over the canned backend of
// `pnpm ui:capture`. `?scene=` picks why: `person-prompt` (the default),
// `agent-exited`, `write-failed`, or `unconfirmed` where nobody can tell.
// `again` is it once Send again was pressed. `-ko` shows a scene in Korean.
// For #4872, edit-box shows the hint, edit-saved and edit-read show the
// revised receipt, and edit-delete shows the warning before deletion.
// edit-telling and edit-told show the retraction before and after delivery.
import { useMemo, useSyncExternalStore } from "react";
import { createRoot } from "react-dom/client";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { TooltipProvider } from "@/components/ui/tooltip";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { WorkDirectConversation } from "@/components/work/WorkDirectConversation";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { ensureLangLoaded, setLang, t } from "@/lib/i18n";
import { exposeQaHarnessGlobals } from "@/lib/qa/qaHarnessGlobals";
import { channelsActions, channelsSnapshot } from "@/lib/team/client/channelsSource";
import { createFakeTeamHost, type FakeOrganization } from "@/lib/team/client/fakeTeamClient";
import { createTeamClientStore } from "@/lib/team/client/teamClientStore";
import { conversationKey } from "@/lib/team/teamModel";
import { withAppAgents } from "@/lib/work/directConversationView";
import { useStore } from "@/store";
import type { Agent, Project } from "@/types";
import "@/index.css";

const asked = new URLSearchParams(location.search).get("scene") ?? "person-prompt";
const lang = asked.endsWith("-ko") ? "ko" : "en";
const scene = asked.replace(/-ko$/, "");
await ensureLangLoaded(lang);
setLang(lang);
document.documentElement.lang = lang;
exposeQaHarnessGlobals(window, useStore, undefined);

const REASON: Readonly<Record<string, string>> = {
	"agent-exited": "delivery.agent_exited",
	"write-failed": "delivery.write_failed",
	unconfirmed: "delivery.unconfirmed",
};
const ORG = "org-personal";
const NOW = Date.now();
const MINUTE = 60_000;
const CONVERSATION = "dm-login-fix";
const AGENT_PRINCIPAL = "prn-login-fix";
const BRIEF =
	lang === "ko"
		? "로그인 화면이 오래된 토큰에서 멈춥니다. 원인을 찾아 고치고 테스트를 추가해 주세요."
		: "Signing in hangs on an expired token. Find out why, fix it and add a test.";

const project: Project = { id: "proj-atlas", name: "atlas", kind: "local", path: "/Users/dev/atlas", isRepo: true };
const agent: Agent = {
	id: "agent-login-fix",
	name: "login-fix",
	nameSupplied: true,
	provider: "claude",
	projectId: project.id,
	sessionId: "session-login-fix",
	sessionKind: "pty",
	worktreePath: "/Users/dev/atlas/.worktrees/login-fix",
	branch: "agent/login-fix",
};
useStore.setState({ projects: [project], agents: [agent] });
useAgentAttention.setState({ displayStates: { [agent.id]: scene === "agent-exited" ? "exited" : "waiting" } });

const SEEDED: FakeOrganization = {
	workspace: { id: ORG, name: "Personal", principal: "prn-me", personal: true },
	granted: ["organization.read"],
	people: [
		{ kind: "person", id: "prn-me", name: "You", handle: "you" },
		{ kind: "agent", id: AGENT_PRINCIPAL, name: agent.name, handle: agent.name, owner: "prn-me", agentId: agent.id },
	],
	conversations: [
		{
			conversation: { id: CONVERSATION, kind: "dm", visibility: "private", name: agent.name, lastSeq: 1 },
			members: ["prn-me", AGENT_PRINCIPAL],
			messages: [
				{
					id: "m-1",
					conversation: CONVERSATION,
					seq: 1,
					author: "prn-me",
					createdAtMs: NOW - 6 * MINUTE,
					body: BRIEF,
					mentions: [],
					clientId: "cid-1",
					replies: 0,
					reactions: [],
					...(scene.startsWith("edit-")
						? {
								...(scene === "edit-saved" || scene === "edit-read" ? { editedAtMs: NOW - MINUTE } : {}),
								...(scene === "edit-telling" || scene === "edit-told"
									? { deletedAtMs: NOW, body: "", agentDelivery: { previouslyTaken: true, retractionTaken: scene === "edit-told" } }
									: {
											agentDelivery: { previouslyTaken: scene === "edit-saved" || scene === "edit-read" },
											receipt: scene === "edit-saved" ? "sent" as const : "read" as const,
										}),
							}
						: { notDelivered: [{ agent: AGENT_PRINCIPAL, reason: REASON[scene] ?? "delivery.person_prompt" }] }),
				},
			],
			lastReadSeq: 1,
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
		newest: { seq: 1, atMs: NOW - 6 * MINUTE, author: "prn-me", text: BRIEF, files: 0 },
		unread: 0,
		lastReadSeq: 1,
		source: { profile: "local" },
		notSent: false,
	},
};

const host = createFakeTeamHost([SEEDED]);
const store = createTeamClientStore(host.client);
await store.start();
store.show(ORG, CONVERSATION);
await new Promise((done) => setTimeout(done, 50));
const actions = channelsActions(store, host.client);
if (scene === "again") await actions.sendAgain?.(conversationKey(ORG, CONVERSATION), 1, AGENT_PRINCIPAL);

function WorkNotDeliveredFixture() {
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
if (root) createRoot(root).render(<WorkNotDeliveredFixture />);

if (root && (scene === "edit-box" || scene === "edit-delete")) {
	const label = t(scene === "edit-box" ? "team.message.edit" : "team.message.delete");
	const observer = new MutationObserver(() => {
		const button = root.querySelector<HTMLButtonElement>(`[data-slot="team-message"] button[aria-label="${label}"]`);
		if (!button) return;
		observer.disconnect();
		button.click();
	});
	observer.observe(root, { childList: true, subtree: true });
}
