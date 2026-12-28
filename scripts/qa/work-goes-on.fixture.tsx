// Work with a terminal agent whose answer a passing fault cut off (#4529),
// over the canned backend of `pnpm ui:capture`: its row in the list and the
// line over the message box. `?scene=` picks the state: `lost` (the default),
// `overloaded` and `server` by cause; `unknown` without one; `unreached` while
// nothing answers at the provider; `gave-up` once Dure stopped trying; `many`
// with every state in the list; `narrow` in a narrow column; `unheard`
// restarted after its limit while the message to go on didn't reach it (#4621).
//
// And a Claude agent at its limit that Codex can go on with (#2857): `limit`;
// `unsent` and `unread` once a press was refused for unsent text in its
// terminal or a conversation Dure can't read; `untold` on Codex, not told what
// to go on with. Each takes `-narrow` and `-ko`.
import { createRoot } from "react-dom/client";
import { TooltipProvider } from "@/components/ui/tooltip";
import { WorkConversationList } from "@/components/work/WorkConversationList";
import { WorkMain } from "@/components/work/WorkMain";
import type { RecoveryFault } from "@/lib/agents/accountRecoveryContract";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import { ensureLangLoaded, setLang, t } from "@/lib/i18n";
import { createFakeTeamHost, type FakeOrganization } from "@/lib/team/client/fakeTeamClient";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import type { DirectConversationsState } from "@/lib/team/direct/directConversations";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useStore } from "@/store";
import { managedAgentFixture, managedBindingFixture, stopFenceFixture } from "@/test/agentFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import "@/index.css";

const scene = new URLSearchParams(location.search).get("scene") ?? "lost";
const lang = scene.endsWith("-ko") ? "ko" : "en";
await ensureLangLoaded(lang);
setLang(lang);
document.documentElement.lang = lang;
const ORG = "org-personal";
const ME = "prn-me";
const NOW = Date.now();
const NAMES = ["improve-the-sign-in", "release-notes", "ci-speed", "search-speed", "phone-layout", "weekly-report"];
const TALKS = NAMES.slice(0, scene.startsWith("many") ? 6 : 3).map((name, at) => ({
	name,
	mine: false,
	minutes: 2 + at * 9,
	body: ["I’m changing the page now. The tests come next.", "The notes are ready to read.", "The slow checks now run only before a merge."][at % 3],
}));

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
		conversation: { id: `dm-${name}`, kind: "dm", visibility: "private", parties: [ME, `prn-${name}`], name, lastSeq: 1 },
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
	workspaceOf: () => ({ organization: ORG, person: ME, client: host.client }),
	heardReadMark: () => {},
});

const STATES: Record<string, Partial<RecoveryFault> | "failed" | undefined> = {
	lost: { cause: "connection_lost" },
	overloaded: { cause: "overloaded" },
	server: { cause: "server_error" },
	unknown: {},
	unreached: { cause: "connection_lost", unreached: true },
	"gave-up": "failed",
};
const shown = scene.replace(/-ko$/, "").replace(/-narrow$/, "").replace(/^(many|narrow)$/, "lost");
const REFUSALS: Record<string, { code: string; details: Record<string, unknown> } | undefined> = {
	unsent: { code: "agent_runtime_source_busy", details: { disposition: "retry_same", reasonCode: "controller_input_pending" } },
	unread: { code: "agent_runtime_provider_conversation_unavailable", details: { disposition: "terminal" } },
};
const refusal = REFUSALS[shown];
const limited = shown === "limit" || refusal !== undefined;
const untold = shown === "untold";
const unheard = shown === "unheard";
const states = TALKS.map((_, at) => (at === 0 ? STATES[shown] : scene.startsWith("many") ? Object.values(STATES)[at] : undefined));
const agents = TALKS.map(({ name }) =>
	managedAgentFixture({
		id: `agent-${name}`, name, branch: name, worktreePath: `/repo/.worktrees/${name}`, provider: untold ? "codex" : "claude", sessionId: `session-${name}`,
		runtimeBinding: managedBindingFixture({ sessionId: `session-${name}`, ...((limited || untold || unheard) && { stopFence: stopFenceFixture({ terminalEpoch: "terminal-1" }) }) }),
		...(limited && { credentialId: "claude-work" }),
	}),
);
const each = <T,>(value: (at: number) => T | undefined) =>
	Object.fromEntries(agents.flatMap(({ id }, at) => (value(at) === undefined ? [] : [[id, value(at) as T]])));
useStore.setState({
	projects: [],
	agents,
	sessionAgentRuntimeState: Object.fromEntries(agents.map(({ sessionId }, at) => [sessionId, {
		terminalEpoch: "terminal-1", revision: "3", observedThroughOutputSeq: "9", lifecycle: "running", activity: "waiting",
		source: "provider_event", turnCompletedCount: unheard && at === 0 ? "0" : "1",
		...(states[at]
			? { attention: "error", attentionId: "cut-1", attentionSinceUnixMs: NOW - 60_000, turnFailure: "provider_error" }
			: { attention: "none" }),
	} as const])),
	sessionScheduleNotices: unheard ? { [agents[0].sessionId]: { local: {
		state: "failed", revision: 2, turn: true, selectionRevision: 2,
		ownerKey: agentRuntimePresentationOwnerKey(agents[0]), routeAuthority: testDureBackendRouteAuthority("backend", "generation"),
	} } } : {},
	sessionAgentRuntimeObservers: Object.fromEntries(agents.map(({ sessionId }) => [sessionId, { stream: "terminal-1" }])),
});
useAgentAttention.setState({
	displayStates: each((at) => (states[at] === "failed" ? "error" : "waiting")),
	recoveryWaits: each((at) => (states[at] && states[at] !== "failed" ? NOW + (at + 1) * 60_000 : undefined)),
	recoveryFaults: each((at) => {
		const state = states[at];
		return state && state !== "failed" ? { agentId: agents[at].id, attemptId: "attempt-1", ...state } : undefined;
	}),
});
if (limited) {
	const { id, sessionId } = agents[0];
	const resetsAtMs = NOW + 3 * 3_600_000;
	const read = (credentialId: string, usedPercent: number) => {
		const window = { usedPercent, resetsAtMs, capturedAtMs: NOW };
		return { credentialId, usage: { capturedAtMs: NOW, source: "check", fiveHour: window, weekly: window } };
	};
	const bridge = (window as unknown as { __TAURI_INTERNALS__: { invoke(command: string, args?: unknown): Promise<unknown> } }).__TAURI_INTERNALS__;
	const original = bridge.invoke.bind(bridge);
	bridge.invoke = async (command, args) => {
		if (command === "usage_recent_snapshot") {
			const report = { claude: {}, codex: {}, claudeLogins: [read("claude-work", 100)], codexLogins: [read("codex-work", 12)], antigravityLogins: [], codexAccounts: [] };
			return { fiveHours: report, twentyFourHours: report, telemetry: {} };
		}
		if (command === "dure_backend_profiles")
			return { schemaVersion: 1, profiles: [{ id: "local", default: true, kind: "local", target: { source: "local", hostId: "local" }, missingCapabilities: [], protocolSupported: true }] };
		if (command === "dure_backend_route_assert") return testDureBackendRouteAuthority("backend", "generation");
		if (command === "dure_backend_request" && refusal) throw { ...refusal, message: "refused" };
		return original(command, args);
	};
	useStore.setState((state) => ({
		accounts: [
			{ id: "claude-work", provider: "claude", name: "Work", dir: "/accounts/claude-work" },
			{ id: "codex-work", provider: "codex", name: "Work", dir: "/accounts/codex-work" },
		],
		sessionAgentRuntimeState: {
			...state.sessionAgentRuntimeState,
			[sessionId]: { ...state.sessionAgentRuntimeState[sessionId], attention: "error", attentionId: "limit-1", attentionSinceUnixMs: NOW - 60_000, turnFailure: "usage_limit" },
		},
		agentRuntimeLaunchPresentation: {
			[id]: {
				ownerKey: agentRuntimePresentationOwnerKey(agents[0]),
				routeAuthority: testDureBackendRouteAuthority("backend", "generation"),
				selectionRevision: 1,
				launchSelection: { model: "claude-opus-5-6", effort: "high", permissionMode: "auto_edit" },
			},
		},
	}));
	useAgentAttention.setState({
		recoveryWaits: { [id]: resetsAtMs },
		waitedLimits: { [id]: { agentId: id, terminalEpoch: "terminal-1", attentionId: "limit-1", resetsAtMs } },
	});
	const press = () => {
		const name = t("agents.chat.recovery.goOnWith", { provider: "Codex" });
		const button = [...document.querySelectorAll("button")].find((one) => one.textContent === name);
		if (button) button.click();
		else requestAnimationFrame(press);
	};
	if (refusal) requestAnimationFrame(press);
}
if (untold) {
	useStore.setState({
		sessionScheduleNotices: {
			[agents[0].sessionId]: {
				local: {
					ownerKey: agentRuntimePresentationOwnerKey(agents[0]),
					routeAuthority: testDureBackendRouteAuthority("backend", "generation"),
					selectionRevision: 2, state: "failed", revision: 1, handover: true,
				},
			},
		},
	});
}
useWorkConversationStore.setState({ selected: `local\n${agents[0].id}`, opening: null, all: true });

const narrow = /(^|-)narrow/.test(scene);
createRoot(document.getElementById("root")!).render(
	<TooltipProvider>
		<div className="flex h-screen bg-background text-foreground">
			{!narrow && <WorkConversationList className="w-64 shrink-0 border-r border-glass-hairline bg-sidebar pt-2" />}
			<main className={narrow ? "relative w-80" : "relative min-w-0 flex-1"}>
				<WorkMain />
			</main>
		</div>
	</TooltipProvider>,
);
