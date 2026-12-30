// Work with a terminal agent whose answer a passing fault cut off (#4529),
// over the canned backend of `pnpm ui:capture`: its row in the list and the
// line over the message box. `?scene=` picks the state: `lost` (the default),
// `overloaded` and `server` by cause; `unknown` without one; `unreached` while
// nothing answers at the provider; `gave-up` once Dure stopped trying; `many`
// with every state in the list; `narrow` in a narrow column; `unheard`
// restarted after its limit while the message to go on didn't reach it (#4621).
//
// And a Claude agent at its limit that Codex can go on with (#2857): `limit`;
// `limit-corner` with a second Claude login and another agent's folder question;
// `unsent` and `unread` once a press was refused for unsent text in its
// terminal or a conversation Dure can't read, and `folder` for the folder
// Codex may not know, with the question that the move waits for; `untold` on Codex, not told what
// to go on with; `held` while its move by itself waits for unsent text; `moved`
// on Codex with the line of its move and its offer, `allowed` once that was
// pressed; `rule-chats`, `rule-terminals` and `rule-both` the settings' row by
// the kinds it is on for. `back-` before `limit`, `moving`, `unsent`, `folder`,
// `untold`, `arrived` and `both` is the same from Codex to Claude Code, `moving` while a
// press is on its way and `arrived` once it was. `both` with both at their limits
// and the other's reset first, `both-own` with its own first.
//
// And a Chat at rest that Codex can go on with, from Work's menus: `menu-title`
// and `menu-row` with the logins open, `menu-plan` where Plan keeps it from going, `menu-stop` with the question before
// a move stops its work, `menu-wait` where it can also wait until the turn ends, and `menu-project` before it leaves the project's accounts. Each takes `-narrow` and `-ko`.
import { createRoot } from "react-dom/client";
import { AgentProviderMoveDialogHost } from "@/components/agents/AgentProviderMoveDialogHost";
import { FolderQuestionCorner } from "@/components/agents/FolderQuestionCard";
import { TooltipProvider } from "@/components/ui/tooltip";
import { RecoveryRule } from "@/components/settings/AccountRecoverySettings";
import { useAccountRecoverySettings } from "@/components/settings/useAccountRecoverySettings";
import { WorkConversationList } from "@/components/work/WorkConversationList";
import { WorkMain } from "@/components/work/WorkMain";
import type { RecoveryFault } from "@/lib/agents/accountRecoveryContract";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { useAgentProviderMoveQuestion } from "@/lib/agents/agentProviderMoveRequest";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import { PROVIDERS } from "@/lib/agents/providerCatalog";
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
const back = scene.startsWith("back-");
const [source, target] = back ? (["codex", "claude"] as const) : (["claude", "codex"] as const);
const shown = scene.replace(/^back-/, "").replace(/-ko$/, "").replace(/-narrow$/, "").replace(/^(many|narrow)$/, "lost");
const REFUSALS: Record<string, { code: string; details: Record<string, unknown> } | undefined> = {
	unsent: { code: "agent_runtime_source_busy", details: { disposition: "retry_same", reasonCode: "controller_input_pending" } },
	unread: { code: "agent_runtime_provider_conversation_unavailable", details: { disposition: "terminal" } },
	folder: { code: "agent_spawn_waiting_for_folder_trust", details: { disposition: "retry_same" } },
};
const refusal = REFUSALS[shown];
const held = shown === "held";
const moving = shown === "moving";
const corner = shown === "limit-corner";
const both = shown === "both" || shown === "both-own";
const limited = shown === "limit" || both || corner || moving || held || refusal !== undefined;
const unheard = shown === "unheard";
const moved = shown === "moved" || shown === "allowed";
const onTarget = shown === "untold" || shown === "arrived" || moved;
const menu = shown.startsWith("menu-") ? shown.slice(5) : undefined;
const rule = shown.startsWith("rule-") ? shown.slice(5) : undefined;
const states = TALKS.map((_, at) => (at === 0 ? STATES[shown] : scene.startsWith("many") ? Object.values(STATES)[at] : undefined));
const agents = TALKS.map(({ name }) =>
	managedAgentFixture({
		id: `agent-${name}`, name, branch: name, worktreePath: `/repo/.worktrees/${name}`, provider: onTarget ? target : source, sessionId: `session-${name}`,
		runtimeBinding: managedBindingFixture({ sessionId: `session-${name}`, ...((limited || onTarget || unheard) && { stopFence: stopFenceFixture({ terminalEpoch: "terminal-1" }) }) }),
		...((limited || menu) && { credentialId: `${source}-work` }),
		...(menu && name === NAMES[0] && {
			runtimeBinding: undefined,
			interactionProfile: { schemaVersion: 1, kind: "structured_protocol", backendProfileId: "local", interactionSessionId: "interaction-1" },
		}),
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
const resetsAtMs = NOW + 3 * 3_600_000;
const otherResetsAtMs = resetsAtMs + (shown === "both" ? -2 : 2) * 3_600_000;
const read = (credentialId: string, usedPercent: number) => {
	const window = { usedPercent, resetsAtMs: both && credentialId.startsWith(target) ? otherResetsAtMs : resetsAtMs, capturedAtMs: NOW };
	return { credentialId, usage: { capturedAtMs: NOW, source: "check", fiveHour: window, weekly: window } };
};
const bridge = (window as unknown as { __TAURI_INTERNALS__: { invoke(command: string, args?: unknown): Promise<unknown> } }).__TAURI_INTERNALS__;
const original = bridge.invoke.bind(bridge);
const authority = testDureBackendRouteAuthority("backend", "generation");
const codexLogin = { profile: { schemaVersion: 1, providerId: "codex", referenceId: "codex-work", credentialGeneration: "generation-codex" }, name: "Work" };
let lists: { goOnWith: unknown; terminalsGoOnWith: unknown } = {
	goOnWith: rule === "chats" || rule === "both" ? [codexLogin] : [],
	terminalsGoOnWith: rule === "terminals" || rule === "both" ? [codexLogin] : [],
};
if (limited || onTarget || rule || menu) bridge.invoke = async (command, args) => {
	const request = args as { operation?: string; body?: Record<string, unknown> } | undefined;
	if (command === "usage_recent_snapshot") {
		const claudeLogins = [read("claude-work", back && !both ? 12 : 100)];
		if (corner) claudeLogins.push(read("claude-spare", 12));
		const report = { claude: {}, codex: {}, claudeLogins, codexLogins: [read("codex-work", back || both ? 100 : 12), ...(menu ? [read("codex-spare", 64)] : [])], antigravityLogins: [], codexAccounts: [] };
		return { fiveHours: report, twentyFourHours: report, telemetry: {} };
	}
	if (command === "dure_backend_profiles")
		return { schemaVersion: 1, profiles: [{ id: "local", default: true, kind: "local", target: { source: "local", hostId: "local" }, missingCapabilities: [], protocolSupported: true }] };
	if (command === "dure_backend_route_assert") return authority;
	if (command === "dure_backend_request" && refusal) throw { ...refusal, message: "refused" };
	if (command === "dure_backend_request" && moving && request?.operation?.startsWith("agent_runtime.")) return new Promise(() => {});
	if (command === "dure_backend_request" && request?.operation?.startsWith("provider_recovery.")) {
		const { operation, body } = request;
		const claude = body?.providerId === "claude";
		if (operation === "provider_recovery.put") lists = { goOnWith: body?.goOnWith ?? lists.goOnWith, terminalsGoOnWith: body?.terminalsGoOnWith ?? lists.terminalsGoOnWith };
		const revision = operation === "provider_recovery.put" ? 2 : 1;
		return {
			schemaVersion: 1, routeAuthority: authority, backendId: authority.backend.id, backendGeneration: authority.backend.generation,
			result: {
				schemaVersion: 1,
				policy: claude ? { schemaVersion: 1, providerId: "claude", revision, enabled: false, accounts: [], continueAfterReset: true, groups: [], activatedAtMs: 1, updatedAtMs: 1 } : null,
				profiles: [claude ? { ...codexLogin.profile, providerId: "claude", referenceId: "claude-work" } : codexLogin.profile],
				...(claude ? lists : { goOnWith: [], terminalsGoOnWith: [] }),
			},
		};
	}
	return original(command, args);
};
/** Opens the menu `trigger` finds, by `open`, and then the logins of the other provider. */
function openLogins(trigger: () => Element | null | undefined, open: (element: Element) => void) {
	const label = t("agents.chat.recovery.goOnWith", { provider: PROVIDERS[target].label });
	const step = () => {
		const entry = [...document.querySelectorAll("[role=menuitem]")].find((one) => one.textContent?.trim() === label);
		if (entry) return void (entry as HTMLElement).click();
		const element = document.querySelector("[role=menu]") ? null : trigger();
		if (element) open(element);
		setTimeout(step, 50);
	};
	step();
}
/** Presses the button named `name` once it shows. */
function press(name: string) {
	const button = [...document.querySelectorAll("button")].find((one) => one.textContent === name);
	if (button) button.click();
	else requestAnimationFrame(() => press(name));
}
if (menu) {
	const [agent] = agents;
	useStore.setState({
		accounts: [
			{ id: "claude-work", provider: "claude", name: "Work", dir: "/accounts/claude-work" },
			{ id: "codex-work", provider: "codex", name: "Work", dir: "/accounts/codex-work" },
			{ id: "codex-spare", provider: "codex", name: "Spare", dir: "/accounts/codex-spare" },
		],
		agentRuntimeLaunchPresentation: {
			[agent.id]: {
				ownerKey: agentRuntimePresentationOwnerKey(agent),
				routeAuthority: authority,
				selectionRevision: 1,
				launchSelection: { model: "claude-opus-5-6", effort: "high", permissionMode: menu === "plan" ? "plan" : "auto_edit" },
			},
		},
	});
	if (menu === "stop" || menu === "wait" || menu === "project") {
		const move = { agentId: agent.id, backendProfileId: "local", provider: target, credentialId: "codex-work", accountName: "Work" };
		useAgentProviderMoveQuestion.setState({
			question: { move, asks: menu === "project" ? "outsideProject" : "stop", agrees: {}, mayWait: menu === "wait" },
		});
	} else if (menu !== "row")
		openLogins(
			() => document.querySelector("h1 button"),
			(element) => element.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })),
		);
	else
		openLogins(
			() => [...document.querySelectorAll("button")].find((one) => one.textContent?.includes(TALKS[0].body)),
			(element) => element.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, clientX: 60, clientY: 60 })),
		);
}
if (limited) {
	const { id, sessionId } = agents[0];
	useStore.setState((state) => ({
		accounts: [
			{ id: "claude-work", provider: "claude", name: "Work", dir: "/accounts/claude-work" },
			...(corner ? [{ id: "claude-spare", provider: "claude" as const, name: "Spare", dir: "/accounts/claude-spare" }] : []),
			{ id: "codex-work", provider: "codex", name: "Work", dir: "/accounts/codex-work" },
		],
		sessionAgentRuntimeState: {
			...state.sessionAgentRuntimeState,
			[sessionId]: { ...state.sessionAgentRuntimeState[sessionId], attention: "error", attentionId: "limit-1", attentionSinceUnixMs: NOW - 60_000, turnFailure: "usage_limit" },
		},
		agentRuntimeLaunchPresentation: {
			[id]: {
				ownerKey: agentRuntimePresentationOwnerKey(agents[0]),
				routeAuthority: authority,
				selectionRevision: 1,
				launchSelection: { model: back ? "gpt-6.3-astra" : "claude-opus-5-6", effort: "high", permissionMode: "auto_edit" },
			},
		},
	}));
	useAgentAttention.setState(corner ? { displayStates: { [id]: "error" } } : held ? { displayStates: { [id]: "error" }, movesHeldForText: { [id]: true } } : {
		recoveryWaits: { [id]: shown === "both" ? otherResetsAtMs : resetsAtMs },
		...(shown === "both" && { recoveryResumesOn: { [id]: target } }),
		waitedLimits: { [id]: { agentId: id, terminalEpoch: "terminal-1", attentionId: "limit-1", resetsAtMs } },
	});
	if (refusal || moving) press(t("agents.chat.recovery.goOnWith", { provider: PROVIDERS[target].label }));
}
if (onTarget) {
	useStore.setState({
		sessionScheduleNotices: {
			[agents[0].sessionId]: {
				local: {
					ownerKey: agentRuntimePresentationOwnerKey(agents[0]),
					routeAuthority: authority,
					selectionRevision: 2,
					...(moved || shown === "arrived"
						? { state: "moved", revision: 0, from: source, to: target, stoppedBy: "usage_limit",
							executionProfile: { kind: "credential_reference", reference_id: `${target}-work`, credential_generation: `generation-${target}` } }
						: { state: "failed", revision: 1, handover: true }),
				},
			},
		},
	});
	if (shown === "allowed") press(t("agents.chat.notice.byItself.allow", { provider: "Codex" }));
}
useWorkConversationStore.setState({ selected: `local\n${agents[0].id}`, opening: null, all: true });

const narrow = /(^|-)narrow/.test(scene);
function Rule() {
	return <RecoveryRule state={useAccountRecoverySettings({ backendId: "local", provider: "claude" })} expanded />;
}
createRoot(document.getElementById("root")!).render(
	<TooltipProvider>
		{rule ? <main className={narrow ? "w-80 p-3 text-foreground" : "p-4 text-foreground"}><Rule /></main> : <div className="flex h-screen bg-background text-foreground">
			{!narrow && <WorkConversationList className="w-64 shrink-0 border-r border-glass-hairline bg-sidebar pt-2" />}
			<main className={narrow ? "relative w-80" : "relative min-w-0 flex-1"}>
				<WorkMain />
			</main>
			{shown === "folder" && <FolderQuestionCorner hidden={false} waiting={[{
				operationId: `move-${agents[0].id}`, folder: "/Users/dev/clients/northwind", provider: target, account: `${target}-work`,
				agentId: agents[0].id, agentName: agents[0].name, askedBy: null, schedule: null, moves: true, askedAtMs: NOW, accountGone: false,
			}]} />}
			{corner && <FolderQuestionCorner hidden={false} waiting={[{
				operationId: "start-review", agentName: "review", provider: "claude", folder: "/repo/.worktrees/review",
				account: null, askedBy: null, schedule: null, askedAtMs: NOW, accountGone: false,
			}]} />}
		</div>}
		<AgentProviderMoveDialogHost />
	</TooltipProvider>,
);
