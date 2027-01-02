/**
 * 사이드바 묶음을 허브에게 알려 주는 배선.
 *
 * 내용은 [`buildSidebarLayout`] 이 만들고, 여기는 무엇을 넘길지와 언제 보낼지만
 * 정한다.
 *
 * # 왜 앱 루트에 걸리나
 *
 * 사이드바 컴포넌트 안에 두면 사이드바를 접는 순간 갱신이 멈춘다. 그러면 접어 둔
 * 채로 세션을 옮긴 사람의 폰은 옛 묶음을 계속 보고, 그 화면은 폰이 낡은 것과
 * 구별되지 않는다. 이 훅은 화면에 아무것도 그리지 않으므로 언제나 살아 있는 곳에
 * 걸어 둔다.
 *
 * # 왜 값이 바뀔 때만 보내나
 *
 * store 는 자주 바뀐다 — 에이전트의 활동, 실행 위치, 열려 있는 pane 의 상태까지.
 * 그중 이 표를 바꾸는 것은 일부뿐이라, 매번 보내면 대부분이 같은 값을 다시 보내는
 * IPC 가 된다. 만든 표를 직전 것과 비교해서 다를 때만 보낸다.
 *
 * Live row presentation is included in the in-memory snapshot. The hub puts
 * it on catalog entries, separate from the durable placement projection, so
 * activity changes do not rewrite the phone's layout cache.
 *
 * The phone has no local conversation history. For agents without panes
 * it needs the live or provider title here, otherwise it shows a list of
 * worktree names such as codex-14.
 *
 * Titles change rarely — once when the conversation earns one — so carrying
 * them keeps to the change-only rule above.
 */

import { createChatTurnTimes } from "@/lib/agents/structuredAgentRuntime";
import { agentBackendProfileId, agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { phoneProviderMoveTarget } from "@/lib/agents/providerMove";
import { hasSessionAgentRuntimeObservation } from "@/lib/sessions/runtime/sessionRuntimeStoreSlice";
import { readerMessageUnanswered } from "@/lib/team/recentConversations";
import { agentNow, createReportedFailures } from "@/lib/work/agentNow";
import { directOfAgent } from "@/lib/work/conversationList";
import { missedNotice, surelyUntold, useDismissedNotices } from "@/lib/work/scheduleNotice";
import { agentNameGiven } from "@/lib/agents/agentNameGiven";
import { agentPinOrder } from "@/lib/agents/agentPin";
import { useContinuedConversations } from "@/lib/sessions/recovery/continuedConversations";
import { pendingApproval } from "@/lib/agents/approvalRequest";
import { pendingQuestion } from "@/lib/agents/questionRequest";
import { hostWaitOf } from "@/lib/agents/inputReason";
import { matchedLimitResetMs } from "@/lib/agents/terminalTurnFailure";
import { agentNotificationsMuted } from "@/lib/agents/agentNotificationMute";
import { agentUsesBackendLogins } from "@/lib/agents/agentAccountChoices";
import { agentAccountName } from "@/lib/agents/agentLaunchCredential";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentResultRead } from "@/lib/agents/agentReadMarks";
import { useEffect, useMemo, useRef, useSyncExternalStore } from "react";
import { agentIndexOf } from "@/components/agents/useAgentIndex";
import { useRecentSessionHistory } from "@/components/sessions/useRecentSessionHistory";
import { useSpaces } from "@/components/spaces/useSpaces";
import { useModelOffers, useUntoldAgents } from "@/lib/hub/modelOffers";
import { sessionAccountSummary } from "@/lib/hub/sessionAccount";
import {
	publishedWait,
	type SessionAgentRelation,
	sessionPresentation,
} from "@/lib/hub/sessionPresentation";
import { useAgentRelations } from "@/components/agents/useAgentRelations";
import type { AgentRelations } from "@/lib/agents/relations/agentRelations";
import {
	type ShellRelationNodeIndex,
	shellRelationNodeIndexOf,
} from "@/lib/agents/relations/shellRelationNodes";
import {
	isFailedDisplayState,
	presentedAgentDisplayState,
	shownAgentState,
} from "@/lib/agents/agentStateModel";
import { buildSidebarLayout, chatOwnedAgent, serverBoxes } from "@/lib/hub/sidebarLayout";
import { pathBasename } from "@/lib/files/paths";
import {
	conversationPresentationRevision,
	conversationTitle,
	conversationActivityAt,
	conversationPrompt,
	subscribeConversationPresentation,
} from "@/lib/agents/chat/conversationPresentationState";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import { paneHmuxSessionId } from "@/lib/spaces/hmuxSessionIdentity";
import { projectIndexFor } from "@/lib/spaces/projectIndex";
import { repositoryNameHint } from "@/lib/spaces/repositoryNameHint";
import { selectUnopenedAgents } from "@/lib/workspace/layout/agentPaneLocations";
import {
	agentRowActivityAt,
	agentRowPrompt,
	indexUnopenedAgentConversations,
	resolveUnopenedAgentTitle,
	unopenedAgentConversation,
} from "@/lib/spaces/unopenedAgentPresentation";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { isMainWindow } from "@/lib/workspace/window/windows";
import { isPanePinned, panePinKey } from "@/lib/workspace/pane/panePin";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { createSettledWorkTimes, settledWorkVerdicts, subscribeSettledWork } from "@/lib/work/workTurnReads";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** The row's Agent and its display manager, as the one relation owner says:
 * an Agent by its id, a plain shell by the Hmux Session its node is. The
 * phone builds its own forest from these, so it never names a manager the
 * desktop would not. */
function agentRelation(
	relations: AgentRelations,
	shells: ShellRelationNodeIndex,
	agentId: string,
): SessionAgentRelation {
	const manager = relations.managerOf(agentId);
	if (manager === undefined) return { agentId };
	const shell = shells.byKey.get(manager);
	return shell
		? { agentId, managerSessionId: shell.session.sessionId }
		: { agentId, managerAgentId: manager };
}

/** 허브에게 표를 넘기는 쪽. 시험이 진짜 IPC 없이 이 훅을 태울 수 있게 주입한다. */
export type LayoutSink = (layout: ReturnType<typeof buildSidebarLayout>) => void;

export function useHubSidebarLayout(send: LayoutSink): void {
	useHubSidebarLayoutForSpaces(send, useSpaces());
}

export function useHubSidebarLayoutForSpaces(
	send: LayoutSink,
	spaces: ReturnType<typeof useSpaces>,
): void {
	const desktops = useStore((state) => state.desktops);
	const agents = useStore((state) => state.agents);
	const continued = useContinuedConversations((state) => state.continued);
	const accounts = useStore((state) => state.accounts);
	const projects = useStore((state) => state.projects);
	const sshHosts = useStore((state) => state.sshHosts);
	const profiles = useBackendCompatibilityStore((state) => state.profiles);
	const sessionTitle = useStore((state) => state.sessionTitle);
	const pinnedPanes = useStore((state) => state.pinnedPanes);
	const relations = useAgentRelations();
	const shells = useStore(shellRelationNodeIndexOf);
	const sessionActivity = useStore((state) => state.sessionActivity);
	const displayStates = useAgentAttention((state) => state.displayStates);
	// Each Agent's backend wait to continue it after its usage limit resets:
	// the phone's needs-person authority reads it beside the display state.
	const recoveryWaits = useAgentAttention((state) => state.recoveryWaits);
	const recoveryFaults = useAgentAttention((state) => state.recoveryFaults);
	// Each Agent's reached model-group usage limit while recovery is off.
	const recoveryLimits = useAgentAttention((state) => state.recoveryLimits);
	// The limit that stopped each Chat agent, said only while it stands on it.
	const chatLimits = useAgentAttention((state) => state.chatLimits);
	// The model each of those can go on with (#4621).
	const modelOffers = useModelOffers();
	const untoldAgents = useUntoldAgents();
	const scheduleNotices = useStore((state) => state.sessionScheduleNotices);
	const dismissedNotices = useDismissedNotices();
	// Since when each agent rests (#3928), beside what its session does.
	const restingSince = useAgentAttention((state) => state.restingSince);
	const restingAfterFailure = useAgentAttention((state) => state.restingAfterFailure);
	// The agents whose open request is still their lead's to answer (#4149).
	const waitsForLead = useAgentAttention((state) => state.waitsForLead);
	// The agents recovery is moving to another account, read as connecting:
	// the phone's rows say so, as the desktop's do.
	const switchingAccount = useAgentAttention((state) => state.switchingAccount);
	// Why recovery keeps a waiting agent on its account, and each agent's
	// pin where its backend lists them: the phone's rows and switch.
	const recoveryHeld = useAgentAttention((state) => state.recoveryHeld);
	const recoveryKept = useAgentAttention((state) => state.recoveryKept);
	const heavyTurnWaits = useAgentAttention((state) => state.heavyTurnWaits);
	// How far the person has read each agent's turns, as its backend keeps
	// it: the phone's Has a result leaves out what was read here.
	const turns = useAgentAttention((state) => state.turns);
	const readMarks = useAgentAttention((state) => state.readMarks);
	const readMarksKnown = useAgentAttention((state) => state.readMarksKnown);
	const activity = useStore((state) => state.agentActivity);
	// The Host's runtime state, for the approval a row waits on, which the
	// phone's home answers beside the row's `displayState`, or its question.
	const runtimeStates = useStore((state) => state.sessionAgentRuntimeState);
	const tiers = useStore((state) => state.structuredAgentRuntimeTiers);
	const reportedFailures = useMemo(createReportedFailures, []);
	const failures = useMemo(() => reportedFailures(agents, {
		sessionAgentRuntimeState: runtimeStates, structuredAgentRuntimeTiers: tiers,
	}), [reportedFailures, agents, runtimeStates, tiers]);
	const chatTurnTimes = useMemo(createChatTurnTimes, []);
	const chatTimes = useMemo(
		() => chatTurnTimes(agents, tiers),
		[chatTurnTimes, agents, tiers],
	);
	const verdicts = useSyncExternalStore(subscribeSettledWork, settledWorkVerdicts);
	// Subscribe only to messages already read by the app. No new watch.
	const list = directConversations();
	const directs = useSyncExternalStore(list.subscribe, () => list.getState().rows);
	const settledWorkTimes = useMemo(createSettledWorkTimes, []);
	const settled = useMemo(() => settledWorkTimes(verdicts, agents, directs, {
		sessionAgentRuntimeState: runtimeStates, structuredAgentRuntimeTiers: tiers,
	}, { restingSince, turns }), [settledWorkTimes, verdicts, agents, directs, runtimeStates, tiers, restingSince, turns]);
	// The same history the Spaces pane reads for its unopened rows, and the
	// same live-title revision counter `useSpaces` subscribes to.
	const history = useRecentSessionHistory(sshHosts);
	const conversationIndex = useMemo(
		() => indexUnopenedAgentConversations(history.entries),
		[history.entries],
	);
	const titleRevision = useSyncExternalStore(
		subscribeConversationPresentation,
		conversationPresentationRevision,
		conversationPresentationRevision,
	);

	/**
	 * A session's branch: the one its Agent's record carries, as the desktop's
	 * rows show it. Without one the table carries no key; the phone's source
	 * control screen reads the live branch when it opens.
	 */
	const branchOf = useMemo(() => {
		const byAgent = new Map<string, string | undefined>();
		// 워크트리 경로로도 찾는다. 터미널/SSH pane 은 `agentId` 가 아예 없어서
		// (`useSpaces` 의 분류가 에이전트 pane 에만 붙인다) 에이전트 색인으로는
		// 영원히 못 찾고, 폰에서는 그 줄만 브랜치가 비어 보인다 — 같은 워크트리에
		// 에이전트가 서 있어도.
		const byPath = new Map<string, string>();
		for (const agent of agents) {
			const branch = agent.branch?.trim() || undefined;
			byAgent.set(agent.id, branch);
			if (branch && agent.worktreePath) byPath.set(agent.worktreePath, branch);
		}
		return (agentId: string | undefined, cwd?: string): string | undefined =>
			(agentId === undefined ? undefined : byAgent.get(agentId)) ??
			(cwd === undefined ? undefined : byPath.get(cwd));
	}, [agents]);
	const lastSent = useRef<{ encoded: string; state: string; at: number } | undefined>(undefined);

	const projectIndex = useMemo(() => projectIndexFor(projects), [projects]);
	const sshHostNameById = useMemo(
		() => new Map(sshHosts.map((host) => [host.id, host.name])),
		[sshHosts],
	);

	const serverLoginsOf = useMemo(
		() => (agent: Agent) =>
			agentUsesBackendLogins(
				agent,
				projectIndex.byId.get(agent.projectId),
			),
		[projectIndex],
	);

	const observers = useStore((state) => state.sessionAgentRuntimeObservers);
	/** What its session does, including a failure before rest, plus the
	 * same observations Work uses for a running turn. */
	const stateOf = useMemo(
		() => (agent: Agent) => {
			const displayState = shownAgentState(
				presentedAgentDisplayState(displayStates[agent.id], activity[agent.id]),
				restingAfterFailure[agent.id],
			);
			if (isFailedDisplayState(displayState)) {
				return { displayState, now: agentNow(displayState, { error: failures.get(agent.id) }) };
			}
			if (displayState !== "working" && displayState !== "waiting") return { displayState };
			const runtime = agent.interactionProfile?.kind === "structured_protocol" ? undefined : runtimeStates[agent.sessionId];
			const row = directOfAgent(directs, agentBackendProfileId(agent), agent.id);
			const now = agentNow(displayState, {
				runtime,
				chat: chatTimes.get(agent.id),
				heavyTurnWait: heavyTurnWaits[agent.id],
				observed: hasSessionAgentRuntimeObservation(runtime, observers[agent.sessionId]),
				askedAtMs: row && readerMessageUnanswered(row) ? row.newest.atMs : undefined,
				activityAtMs: sessionActivity[agent.sessionId]?.at,
			});
			return { displayState, now };
		},
		[
			displayStates,
			activity,
			restingAfterFailure,
			runtimeStates,
			failures,
			observers,
			directs,
			sessionActivity,
			chatTimes,
			heavyTurnWaits,
		],
	);

	/** What the agent's backend recovery does and keeps for it, as the
	 * desktop's rows read it: the backend's own wait, not the row's words. */
	const recoveryOf = useMemo(
		() => (agent: Agent) => {
			const { displayState } = stateOf(agent);
			const failed = isFailedDisplayState(displayState);
			// One that goes on by itself after its limit's reset can go on now too.
			const offered =
				failed ||
				(displayState === "waiting" && recoveryWaits[agent.id] !== undefined && recoveryFaults[agent.id] === undefined);
			return {
				...publishedWait(
					recoveryWaits[agent.id],
					recoveryFaults[agent.id],
					// A Chat's wait is listed only while its failure is the latest.
					agent.interactionProfile !== undefined || runtimeStates[agent.sessionId]?.attention === "error",
					Date.now(),
				),
				limitResetsAtMs:
					matchedLimitResetMs(displayState, runtimeStates[agent.sessionId], recoveryLimits[agent.id], Date.now()) ??
					(failed ? chatLimits[agent.id]?.resetsAtMs : undefined),
				goOnWithModel: offered ? modelOffers[agent.id]?.offer : undefined,
				modelChangeWaits: offered ? modelOffers[agent.id]?.waits : undefined,
				// One that ended is told nothing any more; one that rests wakes.
				goOnUntold: (untoldAgents[agent.id] || surelyUntold(missedNotice({ sessionScheduleNotices: scheduleNotices, sessionAgentRuntimeState: runtimeStates }, dismissedNotices, agent))) && (displayState !== "exited" || restingSince[agent.id] !== undefined),
				restingSinceMs: restingSince[agent.id],
				waitsForLead: waitsForLead[agent.id],
				switchingAccount: switchingAccount[agent.id],
				heldReason: recoveryHeld[agent.id],
				heldAccount: agentAccountName(agent, accounts, serverLoginsOf(agent)),
				recoveryPinned: recoveryKept[agent.id],
			};
		},
		[recoveryWaits, recoveryFaults, recoveryLimits, runtimeStates, chatLimits, modelOffers, untoldAgents, scheduleNotices, dismissedNotices, stateOf, restingSince, waitsForLead, switchingAccount, recoveryHeld, recoveryKept, accounts, serverLoginsOf],
	);

	/** Whether a phone may let the agent go on with another provider. */
	const movesOf = useMemo(
		() => (agent: Agent) => ({
			providerMove: phoneProviderMoveTarget(agent, agentManagerBackendProfileId(agent), profiles) !== undefined,
		}),
		[profiles],
	);

	/** The session's account line. */
	const accountOf = useMemo(
		() => (agent: Agent) =>
			sessionAccountSummary(agent, accounts, serverLoginsOf(agent)),
		[accounts, serverLoginsOf],
	);

	/** How far the person has read the agent's turns, once its backend's
	 * marks are known here and its runtime names its turn count. */
	const readOf = useMemo(
		() => (agent: Agent) => {
			const counted = turns[agent.id];
			return {
				settledAtMs: settled.finished.get(agent),
				stoppedAtMs: settled.stopped.get(agent),
				read: readMarksKnown[agent.id] && counted ? agentResultRead(counted, readMarks[agent.id]) : undefined,
			};
		},
		[turns, readMarks, readMarksKnown, settled],
	);

	/** The repository a project's rows are listed under, named as this
	 * computer's own lists head it: the phone groups by the ID and shows the
	 * name, so copies on several computers have one heading there too. */
	const listedUnder = useMemo(() => {
		return (id: string | undefined) => {
			const repository = projectIndex.byId.get(projectIndex.repositoryId(id ?? ""));
			if (!repository) return undefined;
			const hint = repositoryNameHint(repository.id, projects, sshHosts);
			return {
				projectId: repository.id,
				projectName: hint ? `${repository.name} · ${hint}` : repository.name,
			};
		};
	}, [projectIndex, projects, sshHosts]);

	const pinOf = useMemo(() => {
		const order = agentPinOrder(pinnedPanes);
		return (agent: Agent) => {
			const pinOrder = order(agent);
			return { pinned: pinOrder !== undefined, pinOrder };
		};
	}, [pinnedPanes]);

	const unopened = useMemo(() => {
		// 숨긴 pane 도 `spaces` 에 있으므로(원래 자리를 남긴다) 여기서 "열려 있다"
		// 로 세어진다. 사이드바가 같은 규칙을 쓴다 — 숨긴 에이전트는 데스크탑 그룹
		// 안에 이미 한 줄로 있고, 목록 아래에 또 나오면 안 된다.
		const open = new Set(
			spaces.flatMap((space) => (space.kind === "agent" && space.agentId ? [space.agentId] : [])),
		);
		return selectUnopenedAgents(agents, open).map((agent) => {
			const project = projectIndex.byId.get(agent.projectId);
			const repository = listedUnder(agent.projectId);
			return {
				hmuxSessionId: paneHmuxSessionId({ kind: "agent" }, agent),
				chatAgent: chatOwnedAgent(agent),
				branch: branchOf(agent.id),
				projectName: repository?.projectName ?? pathBasename(agent.worktreePath),
				title: resolveUnopenedAgentTitle({
					agent,
					liveConversationTitle: conversationTitle(agent.id),
					liveSessionTitle: sessionTitle[agent.sessionId],
					conversation: unopenedAgentConversation(conversationIndex, agent, project),
				}),
				hostId: project?.sshHostId,
				presentation: sessionPresentation({
					kind: "agent", provider: agent.provider,
					...repository,
					cwd: agent.worktreePath, hostId: project?.sshHostId,
					hostLabel: project?.sshHostId ? sshHostNameById.get(project.sshHostId) : undefined,
					...stateOf(agent),
					activityAt: agentRowActivityAt(sessionActivity[agent.sessionId], conversationActivityAt(agent.id, managedConversationId(agent))),
					detail: agentRowPrompt(sessionActivity[agent.sessionId], conversationPrompt(agent.id, managedConversationId(agent))),
					detailSource: "activity",
					approval: pendingApproval(runtimeStates[agent.sessionId]),
					question: pendingQuestion(runtimeStates[agent.sessionId]),
					notificationsMuted: agentNotificationsMuted(agent),
					titleGiven: agentNameGiven(agent, agents, continued),
					...pinOf(agent),
					...movesOf(agent),
					...recoveryOf(agent),
					...readOf(agent),
					hostWait: hostWaitOf(runtimeStates[agent.sessionId]),
				}, accountOf(agent), agentRelation(relations, shells, agent.id)),
			};
		});
		// `titleRevision` is not read; it is what makes a newly published live
		// title re-run this and reach the phone.
	}, [agents, accountOf, projectIndex, sshHostNameById, spaces, branchOf, sessionTitle, conversationIndex, titleRevision, stateOf, sessionActivity, runtimeStates, relations, shells, movesOf, recoveryOf, readOf, continued, listedUnder, pinOf]);

	// 브랜치는 space 자체의 값이 아니라 그 space 가 붙어 있는 에이전트의 값이라,
	// 표를 만들기 직전에 얹는다.
	const placed = useMemo(() => {
		const byAgentId = agentIndexOf(agents);
		return spaces.map((space) => {
			const agent = space.agentId === undefined
				? undefined
				: byAgentId.get(space.agentId);
			const listed = { ...space, ...listedUnder(space.projectId) };
			return {
				...listed,
				chatAgent: space.kind === "agent" && agent ? chatOwnedAgent(agent) : undefined,
				branch: branchOf(space.agentId, space.cwd),
				presentation: sessionPresentation({
					...listed,
					// What its session does: the row's own state marks a resting
					// agent idle, which the phone can't tell from a live one.
					...(agent && stateOf(agent)),
					...(agent ? pinOf(agent) : { pinned: isPanePinned(pinnedPanes, panePinKey(space.desktopId, space.key)) }),
					approval: agent && pendingApproval(runtimeStates[agent.sessionId]),
					question: agent && pendingQuestion(runtimeStates[agent.sessionId]),
					titleGiven: space.titleGiven || (agent && agentNameGiven(agent, agents, continued)),
					...(agent && movesOf(agent)),
					...(agent && recoveryOf(agent)),
					...(agent && readOf(agent)),
					hostWait: agent && hostWaitOf(runtimeStates[agent.sessionId]),
				}, agent && accountOf(agent),
				agent && agentRelation(relations, shells, agent.id)),
			};
		});
	}, [spaces, agents, stateOf, accountOf, branchOf, pinnedPanes, runtimeStates, relations, shells, movesOf, recoveryOf, readOf, continued, listedUnder, pinOf]);

	useEffect(() => {
		// Only the main window sends. A popout desktop window renders App too,
		// from its own store; a table it sent last would replace the hub's whole
		// layout, and the main window, its `lastSent` unchanged, would not send
		// again until something it reads changes.
		if (!isMainWindow()) return;
		const layout = buildSidebarLayout(
			desktops,
			placed,
			unopened,
			sshHosts,
			serverBoxes(profiles, sshHosts),
		);
		const encoded = JSON.stringify(layout);
		const last = lastSent.current;
		if (encoded === last?.encoded) return;
		// Only a report may wait. Keep the deadline relative to the last send
		// on a monotonic clock, so new reports or a wall clock step cannot postpone it.
		const state = JSON.stringify(layout, (key, value) =>
			key === "programReport" && typeof value === "string" ? undefined : value,
		);
		const publish = () => {
			lastSent.current = { encoded, state, at: performance.now() };
			send(layout);
		};
		const delay = state === last?.state ? last.at + 5_000 - performance.now() : 0;
		if (delay <= 0) return publish();
		const timer = setTimeout(publish, delay);
		return () => clearTimeout(timer);
	}, [desktops, placed, unopened, sshHosts, profiles, send]);
}
