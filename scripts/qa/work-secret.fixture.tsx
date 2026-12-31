// The card of a password, key or code an agent's command asks for (#2843),
// in a Work conversation, over the canned backend of `pnpm ui:capture`.
// `?scene=` picks what shows: `give` (the default) is the open card with its
// masked box; `short` is it with a value too short to give typed in;
// `held` is the value given and held, with Take it back; `used` is it once
// the approval was used; `gone` has no status left on this computer.
// `elsewhere` is the open card on a server's backend,
// with a directly paired phone allowed to answer in `phone`; `unnamed` is it where no name is known, as on
// this computer's backend from before the card; `declined` is the card the
// person declined. `kept` has the project's only kept value chosen (#4625),
// `kept-other` one with another name than the request's, `kept-two` two that fit, `kept-type` a value typed to be kept, `kept-locked`
// a store that can't be read, and `kept-ahead` the composer's dialog. `-ko`
// shows a scene in Korean, and `?lang=` chooses a desktop language (English by default).
import { useEffect, useMemo, useSyncExternalStore } from "react";
import { createRoot } from "react-dom/client";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { TooltipProvider } from "@/components/ui/tooltip";
import { WorkDirectConversation } from "@/components/work/WorkDirectConversation";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { ensureLangLoaded, langSettingFrom, resolveLang, setLang, t } from "@/lib/i18n";
import { exposeQaHarnessGlobals } from "@/lib/qa/qaHarnessGlobals";
import { channelsActions, channelsSnapshot } from "@/lib/team/client/channelsSource";
import { createFakeTeamHost, type FakeOrganization } from "@/lib/team/client/fakeTeamClient";
import { createTeamClientStore } from "@/lib/team/client/teamClientStore";
import type { KeptValue, TeamHeldSecret, TeamSecretActions } from "@/lib/team/teamModel";
import { withAppAgents } from "@/lib/work/directConversationView";
import { useStore } from "@/store";
import type { Agent, Project } from "@/types";
import "@/index.css";

const params = new URLSearchParams(location.search);
const asked = params.get("scene") ?? "give";
const scene = asked.replace(/-ko$/, "");
const lang = resolveLang(asked.endsWith("-ko") ? "ko" : langSettingFrom(params.get("lang")));
await ensureLangLoaded(lang);
setLang(lang);
document.documentElement.lang = lang;
exposeQaHarnessGlobals(window, useStore, undefined);

const ORG = "org-personal";
const NOW = Date.now();
const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const CONVERSATION = "dm-release-publish";
const AGENT_PRINCIPAL = "prn-release-publish";
const once = scene.startsWith("server-");
const LABEL = "Release key";

const project: Project = { id: "proj-atlas", name: "atlas", kind: "local", path: "/Users/dev/atlas", isRepo: true };
const agent: Agent = {
	id: "agent-release-publish",
	name: "release-publish",
	nameSupplied: true,
	provider: "claude",
	projectId: project.id,
	sessionId: "session-release-publish",
	sessionKind: "pty",
	worktreePath: "/Users/dev/atlas/.worktrees/release-publish",
	branch: "agent/release-publish",
};
useStore.setState({ sshHosts: [{ id: "stage", name: "Staging", host: "staging.example", user: "deploy", port: 22, auth: "auto" }], projects: [project], agents: [agent] });
useAgentAttention.setState({ displayStates: { [agent.id]: scene === "give" || scene === "short" ? "waiting" : "working" } });

/** The scenes where the person gave the value, or declined it. */
const given = scene === "server-retry" || scene === "held" || scene === "used" || scene === "gone";
const declined = scene === "declined";
const settled = given || declined;

const SEEDED: FakeOrganization = {
	workspace: { id: ORG, name: "Personal", principal: "prn-me", personal: true },
	granted: ["organization.read"],
	people: [
		{ kind: "person", id: "prn-me", name: "You", handle: "you" },
		{ kind: "agent", id: AGENT_PRINCIPAL, name: agent.name, handle: agent.name, owner: "prn-me", agentId: agent.id },
	],
	conversations: [
		{
			conversation: { id: CONVERSATION, kind: "dm", visibility: "private", name: agent.name, lastSeq: settled ? 3 : 2 },
			members: ["prn-me", AGENT_PRINCIPAL],
			messages: [
				{
					id: "m-1",
					conversation: CONVERSATION,
					seq: 1,
					author: AGENT_PRINCIPAL,
					createdAtMs: NOW - 6 * MINUTE,
					body: "The release notes and the version are ready. Publishing needs the release key.",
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
					createdAtMs: NOW - 5 * MINUTE,
					body: "May I have the release key?",
					mentions: [],
					clientId: "cid-2",
					replies: 0,
					reactions: [],
					ask: {
						response: {
							kind: "secret",
							label: LABEL,
							name: "RELEASE_KEY",
							command: "./publish --preview",
							folder: once ? "/srv/release" : agent.worktreePath!,
						},
						state: settled ? "answered" : "open",
						...(settled ? { settledBy: 3, settledAtMs: NOW - 4 * MINUTE } : {}),
					},
				},
				...(settled
					? [
							{
								id: "m-3",
								conversation: CONVERSATION,
								seq: 3,
								author: "prn-me",
								createdAtMs: NOW - 4 * MINUTE,
								body: `${LABEL}: ${given ? "given, once" : "not given"}`,
								mentions: [],
								clientId: "cid-3",
								replies: 0,
								reactions: [],
								answers: { seq: 2, value: { kind: "secret" as const, given } },
							},
						]
					: []),
			],
			lastReadSeq: settled ? 3 : 2,
			granted: ["conversation.read", "message.post"],
		},
	],
	unsent: [],
};

const ROW: WorkRow = {
	key: `local\n${agent.id}`,
	waits: !settled,
	agent: { id: agent.id, profile: "local", managed: false, leads: false, needsPerson: !settled, session: "live", app: agent },
	direct: {
		key: `local\n${CONVERSATION}`,
		conversation: CONVERSATION,
		kind: "dm",
		with: [{ principal: AGENT_PRINCIPAL, kind: "agent", agentId: agent.id, name: agent.name }],
		newest: settled
			? { seq: 3, atMs: NOW - 4 * MINUTE, author: "prn-me", text: `${LABEL}: ${given ? "given, once" : "not given"}`, files: 0 }
			: { seq: 2, atMs: NOW - 5 * MINUTE, author: AGENT_PRINCIPAL, text: "May I have the release key?", files: 0 },
		unread: 0,
		lastReadSeq: settled ? 3 : 2,
		source: { profile: "local" },
		notSent: false,
	},
};

/** What this computer's backend holds of the card, as `team.personal_secret`
 * answers it: the value stays in its memory, never here. */
const HELD: TeamHeldSecret[] =
	scene === "held"
		? [{ seq: 2, givenAtMs: NOW - 4 * MINUTE, untilMs: NOW - 4 * MINUTE + HOUR, state: "held" }]
		: scene === "used"
			? [{ seq: 2, givenAtMs: NOW - 4 * MINUTE, untilMs: NOW - 4 * MINUTE + HOUR, state: "used", endedAtMs: NOW - 3 * MINUTE }]
			: [];
const KEPT: KeptValue[] = [
	{ id: "a", label: scene === "kept-two" || scene === "kept-other" ? "Registry, publish only" : LABEL, project: "/Users/dev/atlas/.git", lastGiven: { atMs: NOW - 2 * HOUR, agent: "release-fix" } },
	{ id: "b", label: "Registry, read only", project: "/Users/dev/atlas/.git" },
];
const folder = "/srv/atlas";
const checked = {
	computer: "deploy@staging.example:22", user: "deploy", host: "staging.example", port: 22, project: folder,
	kept: { taken: true as const, project: folder, values: scene === "server-keep" ? [] : [{ ...KEPT[0], project: folder }] },
};
const secrets: TeamSecretActions = {
	release: "once",
	give: async () => ({ taken: true }),
	takeBack: async () => ({ taken: true }),
	held: async () => HELD,
	...(scene.startsWith("kept") ? {
		kept: async () => ({ taken: true as const, project: KEPT[0].project, values: scene === "kept-type" ? [] : scene === "kept-two" ? KEPT : [KEPT[0]] }),
		offer: async () => ({ taken: true as const, agent: agent.name, clock: { nowMs: NOW, received: NOW }, give: async () => ({ taken: true as const }) }),
	} : {}),
	...(scene === "kept-locked" ? { give: async () => ({ taken: false as const, notice: { reason: "hosting.kept_store" } }) } : {}),
};

const host = createFakeTeamHost([SEEDED]);
const store = createTeamClientStore(host.client);
await store.start();
store.show(ORG, CONVERSATION);
await new Promise((done) => setTimeout(done, 50));

/** Types `value` into the card's box once it is there, as a person would. */
function useTyped(value: string | undefined) {
	useEffect(() => {
		if (value === undefined) return;
		const timer = setInterval(() => {
			const box = document.querySelector<HTMLInputElement>('[data-slot="team-ask"] input[type="password"]');
			if (!box) return;
			clearInterval(timer);
			Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(box, value);
			box.dispatchEvent(new Event("input", { bubbles: true }));
		}, 40);
		return () => clearInterval(timer);
	}, [value]);
}

/** Presses each of `steps` once it is there and can be pressed. */
function usePresses(steps: readonly string[]) {
	useEffect(() => {
		let at = 0;
		const timer = setInterval(() => {
			if (at >= steps.length) return clearInterval(timer);
			const found = document.querySelector<HTMLElement>(steps[at]);
			if (!found || found.matches(":disabled")) return;
			found.click();
			at += 1;
		}, 60);
		return () => clearInterval(timer);
	}, [steps]);
}

const PRESSES: Record<string, readonly string[]> = {
	"server-lost": ['[data-slot="team-ask"] button[type="submit"]'],
	"server-retry": ['[data-slot="team-ask"] button'],
	"kept-locked": ['[data-slot="team-ask"] button[type="submit"]'],
	"kept-type": ['[data-slot="team-ask"] input[type="checkbox"]'],
	"kept-ahead": [`button[aria-label="${t("team.secret.sendFirst")}"]`, '[role="dialog"] [role="radio"]:last-of-type'],
};
PRESSES["server-ahead"] = PRESSES["kept-ahead"];
PRESSES["server-keep"] = PRESSES["kept-type"];
const NO_PRESSES: readonly string[] = [];

const server = once || scene === "elsewhere" || scene === "phone";
function watchAnsweringPhone(tell: (allowed: boolean) => void) {
	tell(scene === "phone");
	return () => {};
}

function WorkSecretFixture() {
	const state = useSyncExternalStore(
		(listener) => store.subscribe(listener),
		() => store.getState(),
	);
	const actions = useMemo(
		() => ({
			...channelsActions(store, host.client),
			...(scene === "server-ahead" ? { secrets: { ...secrets,
				offer: async () => ({ taken: true as const, agent: agent.name, server: checked, clock: { nowMs: NOW, received: NOW }, give: async () => ({ taken: true as const }) }),
			} } : {}),
			...(once ? { serverOnce: { profile: "staging", exchange: async (_card: unknown, action: object, binding?: string) => {
				if ("takeBack" in action || (binding && scene === "server-lost")) throw new Error("offline");
				return { binding: "example", server: scene === "server-kept" || scene === "server-keep" || scene === "server-ahead" ? checked : undefined, nowMs: NOW, ready: !given, held: given ? { seq: 2, givenAtMs: NOW, untilMs: NOW + HOUR, state: "held" as const } : undefined };
			} } } : server ? { watchAnsweringPhone } : scene === "unnamed" ? {} : { secrets }),
		}),
		[],
	);
	const appAgents = useMemo(() => new Map([[agent.id, { provider: agent.provider, title: agent.name }]]), []);
	const snapshot = useMemo(() => {
		const read = withAppAgents(channelsSnapshot(state, ORG, false), appAgents);
		// The agent's backend runs on a server, as the person calls it.
		if (!server) return read;
		return { ...read, organizations: read.organizations.map((each) => ({ ...each, server: once ? "Staging" : "build-mac" })) };
	}, [state, appAgents]);
	const source = useMemo(() => ({ snapshot, actions }), [snapshot, actions]);
	useTyped(scene === "short" ? "abc" : scene === "kept-type" || scene === "server-keep" || scene === "server-lost" ? "example-value" : undefined);
	usePresses(PRESSES[scene] ?? NO_PRESSES);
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
if (root) createRoot(root).render(<WorkSecretFixture />);
