import { useCallback, useMemo, useSyncExternalStore } from "react";
import { useAgentRelations } from "@/components/agents/useAgentRelations";
import { useNeedsPerson } from "@/components/agents/useNeedsPerson";
import { useStableRows } from "@/components/common/useStableRows";
import { useInterfaceMode } from "@/components/workspace/useInterfaceMode";
import {
	isAgentUnread,
	useAgentAttention,
} from "@/lib/agents/agentAttentionStore";
import { agentNotificationsMuted } from "@/lib/agents/agentNotificationMute";
import { agentRecoveryNote } from "@/lib/agents/agentRowModel";
import {
	shellNodeKey,
	shellRelationNodeIndexOf,
} from "@/lib/agents/relations/shellRelationNodes";
import { presentedAgentDisplayState, restingMarkState, shownAgentState } from "@/lib/agents/agentStateModel";
import { needsPersonReason } from "@/lib/agents/needsPerson";
import {
	conversationActivityAt,
	conversationPresentationRevision,
	conversationPrompt,
	conversationTitle,
	subscribeConversationPresentation,
} from "@/lib/agents/chat/conversationPresentationState";
import { pathLastFolders } from "@/lib/files/paths";
import { hmuxManagedPromotionAvailability } from "@/lib/hmux/conversion/hmuxManagedPromotionEligibility";
import { hmuxSessionMetadataKey } from "@/lib/hmux/identity/hmuxSessionMetadata";
import { t } from "@/lib/i18n";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import { waitingProgramStatusNotice } from "@/lib/agents/programStatus";
import { sessionRuntimeDisplayState } from "@/lib/sessions/runtime/sessionRuntimeDisplayState";
import { hasSessionAgentRuntimeObservation } from "@/lib/sessions/runtime/sessionRuntimeStoreSlice";
import { paneHmuxSessionId } from "@/lib/spaces/hmuxSessionIdentity";
import { projectIndexFor } from "@/lib/spaces/projectIndex";
import {
	shellPaneMark,
	shellPaneSession,
	shellPaneTitle,
} from "@/lib/spaces/shellRow";
import { spaceRowDetail } from "@/lib/spaces/spaceRowDetail";
import {
	createSpacesPaneProjection,
	type SpacePane as Space,
} from "@/lib/spaces/spacesPaneProjection";
import {
	createSpacesAttentionSelector,
	createSpacesRuntimeSelector,
} from "@/lib/spaces/spacesRuntimeProjection";
import { createSpacesSessionMetadataSelector } from "@/lib/spaces/spacesSessionMetadata";
import {
	agentRowActivityAt,
	agentRowPrompt,
} from "@/lib/spaces/unopenedAgentPresentation";
import { dockPanelReference } from "@/lib/workspace/dock/dockPanelParameters";
import { getDockview } from "@/lib/workspace/dock/dockRegistry";
import { subscribeDockviewRegistration } from "@/lib/workspace/dock/dockviewRegistration";
import { useHiddenPanes } from "@/lib/workspace/pane/hiddenPanesStore";
import { paneShownInLayout } from "@/lib/workspace/pane/paneMaximize";
import {
	chosenAgentTitle,
	observedTitle,
	resolveAgentPaneTitle,
} from "@/lib/workspace/pane/paneTitle";
import { excludeHiddenAgentPanes } from "@/lib/workspace/pane/paneVisibility";
import { agentUsesBackendLogins } from "@/lib/agents/agentAccountChoices";
import { agentAccountName } from "@/lib/agents/agentLaunchCredential";
import { useStore } from "@/store";
import type { Provider } from "@/types";

const REMOTE_SESSION_KINDS = new Set(["ssh"]);

/** 열려 있는 패널을 데스크탑·프로젝트·에이전트 정보와 합쳐 한 줄짜리 스페이스로
 *  펼친다. 스페이스 목록의 표현이 갈라져도 이 파생은 하나만 유지한다. */
/** Pinned repositories lead the repository-first list — the one place the
 *  Location Manager's pin shows outside the dialog (2026-09-03). */
export function usePinnedProjectIds(): readonly string[] {
	return useStore((state) => state.pinnedProjects);
}

export function useSpaces() {
	// 기본 모드 간소화(2026-08-31): managed 승격은 pro 표면 — 프로젝션에서
	// hidden으로 강등해 행 방패·메뉴 항목이 한 권위로 함께 접힌다.
	const interfaceMode = useInterfaceMode();
	const titleRevision = useSyncExternalStore(
		subscribeConversationPresentation,
		conversationPresentationRevision,
		conversationPresentationRevision,
	);
	const agents = useStore((state) => state.agents);
	const spaces = useStore((state) => state.spaces);
	const projects = useStore((state) => state.projects);
	const sshHosts = useStore((state) => state.sshHosts);
	const accounts = useStore((state) => state.accounts);
	const {
		hostBuildByMetadataKey,
		sessionNameByMetadataKey,
		endedByMetadataKey,
	} = useStore(
		useMemo(createSpacesSessionMetadataSelector, []),
	);

	const agentById = useMemo(
		() => new Map(agents.map((agent) => [agent.id, agent])),
		[agents],
	);
	// Agents are appended as they start, so the store order is start order.
	const agentStartOrder = useMemo(
		() => new Map(agents.map((agent, index) => [agent.id, index])),
		[agents],
	);
	// Spaces nest one level: a row's lead is its display manager, an Agent or
	// a plain shell row.
	const relations = useAgentRelations();
	const shellNodes = useStore(shellRelationNodeIndexOf);
	const desktopOrder = useMemo(
		() => spaces.map((desktop) => desktop.id),
		[spaces],
	);

	const hiddenPanes = useHiddenPanes((state) => state.hidden);
	const projectPanes = useMemo(createSpacesPaneProjection, []);
	const activeSpaceId = useStore((state) => state.activeSpaceId);
	const readPanes = useCallback(() => {
		const state = useStore.getState();
		const dockview = getDockview(activeSpaceId);
		return projectPanes(
			state.layouts,
			activeSpaceId,
			desktopOrder,
			dockview?.panels.map((panel) => ({
				...dockPanelReference(panel),
				isVisible: paneShownInLayout(dockview, panel),
			})),
		);
	}, [activeSpaceId, desktopOrder, projectPanes]);
	// A move commits the durable layouts before projecting into Dockview. Observe
	// the subsequent Dockview publication too: a Zustand selector cannot observe
	// mutable live pane objects without another store update.
	const subscribePanes = useCallback(
		(listener: () => void) => {
			let layout: { dispose(): void } | undefined;
			const attach = () => {
				layout?.dispose();
				layout = getDockview(activeSpaceId)?.onDidLayoutChange(listener);
				listener();
			};
			const stopStore = useStore.subscribe(listener);
			const stopRegistration = subscribeDockviewRegistration((id) => {
				if (id === activeSpaceId) attach();
			});
			attach();
			return () => {
				stopStore();
				stopRegistration();
				layout?.dispose();
			};
		},
		[activeSpaceId],
	);
	const openPanes = useSyncExternalStore(subscribePanes, readPanes, readPanes);

	// All row runtime and watcher facts use the same open/hidden pane identity
	// walk. Rebinding refreshes the scope before reading current store values.
	const { sessionIds, agentIds } = useMemo(() => {
		const ids = new Set<string>();
		const agentsWithRows = new Set<string>();
		for (const space of openPanes) {
			if (space.agentId && agentById.has(space.agentId))
				agentsWithRows.add(space.agentId);
			const sessionId =
				space.kind === "agent"
					? space.agentId
						? agentById.get(space.agentId)?.sessionId
						: undefined
					: space.sessionId;
			if (sessionId) ids.add(sessionId);
		}
		for (const agentId of Object.keys(hiddenPanes)) {
			if (agentById.has(agentId)) agentsWithRows.add(agentId);
			const sessionId = agentById.get(agentId)?.sessionId;
			if (sessionId) ids.add(sessionId);
		}
		return {
			sessionIds: [...ids].sort(),
			agentIds: [...agentsWithRows].sort(),
		};
	}, [openPanes, hiddenPanes, agentById]);
	const {
		agentActivity: activity,
		sessionAgentRuntimeState,
		sessionAgentRuntimeObservers,
		sessionCwd,
		sessionTitle,
		sessionAgent,
		sessionActivity,
	} = useStore(
		useMemo(
			() => createSpacesRuntimeSelector(sessionIds, agentIds),
			[sessionIds, agentIds],
		),
	);
	// The watcher owns display state and unread results; only project its facts.
	const {
		displayStates,
		turns,
		readMarks,
		watchedFinishes,
		recoveryWaits,
		recoveryHeld,
		recoveryLimits,
		switchingAccount,
		restingSince,
		restingAfterFailure,
		waitsForLead,
	} = useAgentAttention(
			useMemo(() => createSpacesAttentionSelector(agentIds), [agentIds]),
		);
	const needsPerson = useNeedsPerson();

	const rows = useMemo(() => {
		// Sorted once per projects identity; shared with the unopened-agent
		// list (SpacesPane) through the WeakMap in projectIndexFor.
		const projectIndex = projectIndexFor(projects);
		const hostById = new Map(sshHosts.map((host) => [host.id, host]));
		const desktopById = new Map(spaces.map((desktop) => [desktop.id, desktop]));
		const openSpaces = excludeHiddenAgentPanes(openPanes, hiddenPanes);
		const openAgentIds = new Set(
			openSpaces
				.map((space) => space.agentId)
				.filter((agentId): agentId is string => Boolean(agentId)),
		);
		// 숨긴 에이전트는 원래 데스크탑 자리에 hidden 행으로 남는다 —
		// "안 연 에이전트"로 강등하지 않는다(사용자 지적 2026-08-01).
		// 기록 해제는 AgentPanel 마운트가 한다 — 렌더 중 store를 지우면
		// "기록 저장 → 다음 태스크에 pane 제거" 사이의 리렌더가 방금 숨긴
		// 기록을 자가치유로 삼켜 unopened로 떨어졌다(실제 재현 2026-08-01).
		const hiddenSpaces: Space[] = [];
		for (const [agentId, record] of Object.entries(hiddenPanes)) {
			if (openAgentIds.has(agentId)) continue;
			if (!agentById.has(agentId)) continue;
			if (!desktopOrder.includes(record.desktopId)) continue;
			hiddenSpaces.push({
				key: record.paneId,
				desktopId: record.desktopId,
				sessionId: "",
				kind: "agent",
				agentId,
				hidden: true,
			});
		}
		return [...openSpaces, ...hiddenSpaces].map((space) => {
			const agent = space.agentId ? agentById.get(space.agentId) : undefined;
			const sessionId =
				space.kind === "agent" ? (agent?.sessionId ?? "") : space.sessionId;
			// A plain shell pane's facts, read as every surface naming it reads
			// them.
			const shell =
				space.kind === "agent"
					? undefined
					: shellPaneSession(space, {
							sessionCwd,
							sessionAgent,
						});
			const cwd = shell
				? shell.cwd
				: sessionCwd[sessionId] || space.cwd || agent?.worktreePath || "";
			const provider: Provider | null = shell
				? shell.provider
				: (agent?.provider ?? null);
			const project = projectIndex.resolveByCwd(cwd);
			const agentProject = agent
				? projectIndex.byId.get(agent.projectId)
				: undefined;
			const repositoryProject = space.kind === "agent" ? agentProject : project;
			const repository =
				repositoryProject && projectIndex.copiesOf(repositoryProject.id)[0];
			const hostId =
				space.hostId ??
				(agent && REMOTE_SESSION_KINDS.has(agent.sessionKind)
					? agentProject?.sshHostId
					: undefined);
			const host = hostId ? hostById.get(hostId) : undefined;
			const hostLabel =
				host?.name ?? (hostId ? t("common.remote") : t("common.local"));
			// Where the pane sits inside its repository. The repository heading
			// already names the folder, so the root is "" (nothing to add), a
			// worktree or subfolder is its path below the root, and a cwd outside
			// every registered repository keeps its last two segments. With
			// another copy on the same computer the heading names neither folder,
			// so the path starts with those two segments of its own.
			const relativePath = project
				? [
						projectIndex.besideAnotherCopy(project.id)
							? pathLastFolders(project.path)
							: "",
						cwd
							.slice(project.path.length + 1)
							.replace(/^\.worktrees\//, "worktree/"),
					]
						.filter(Boolean)
						.join("/")
				: pathLastFolders(cwd);
			const runtimeTitle = agent
				? (conversationTitle(agent.id) ??
					observedTitle(sessionTitle[sessionId], agent.conversationId))
				: undefined;
			// Where a chosen title stands, the provider's moves to the info line.
			const explicitAgentTitle = agent ? chosenAgentTitle(agent) : undefined;
			// The row's node in the relation forest, and the node it nests under.
			// A shell's node is the Hmux Session its pane shows, once the saved
			// layout holds that pane.
			const shellKey =
				shell && space.hmuxIdentity
					? shellNodeKey(space.hmuxIdentity)
					: undefined;
			const relationKey = agent
				? agent.id
				: shellKey && shellNodes.byKey.has(shellKey)
					? shellKey
					: undefined;
			const leadKey = relationKey && relations.managerOf(relationKey);
			const title = agent
				? resolveAgentPaneTitle({
						agent,
						runtimeTitle,
						opaqueConversationId: agent.conversationId,
						directoryCandidates: [cwd, agent.worktreePath],
					})
				: shellPaneTitle(shell ?? { cwd, provider });
			// PaneChrome과 같은 제목 권위를 쓴다. 사용자가 지정한 이름이
			// 있으면 그 이름을, 없으면 provider conversation title을 첫 줄에
			// 둔다. 최근 prompt와 경로는 정보 줄에만 남는다.
			// 인덱스 접근은 undefined를 타입에 남기지 않는다(noUncheckedIndexedAccess
			// 미사용) — 초기값 캐스트여야 흐름 분석이 유니온을 다시 좁히지 못해
			// 행 스키마의 activityAt이 number로 굳지 않는다.
			const activityEntry = sessionActivity[sessionId] as
				| { text: string; at?: number }
				| undefined;
			const detail = spaceRowDetail({
				kind: space.kind,
				cwd,
				relativePath,
				activityText: agent
					? agentRowPrompt(
							activityEntry,
							conversationPrompt(agent.id, managedConversationId(agent)),
						)
					: undefined,
				// The provider-reported thread name when a chat session has observed
				// one; otherwise the OSC 0/2 title the CLI set, which the Host
				// projects into sessionTitle — the same source the pane header reads.
				conversationTitle: explicitAgentTitle ? runtimeTitle : undefined,
			});
			const sessionRuntime = sessionAgentRuntimeState[sessionId];
			const agentState =
				agent &&
				shownAgentState(
					presentedAgentDisplayState(displayStates[agent.id], activity[agent.id]),
					restingAfterFailure[agent.id],
				);
			// One that rests is marked, grouped and filtered as an idle one, or
			// as failed when its last turn did;
			// so is one whose request is still its lead's to answer.
			const displayState = agent && agentState
				? waitsForLead[agent.id] ? "waiting" : restingMarkState(agentState, restingSince[agent.id])
				: provider
					? sessionRuntimeDisplayState(sessionRuntime)
					: undefined;
			const programNotice = agent && waitsForLead[agent.id]
				? undefined
				: waitingProgramStatusNotice(
						sessionRuntime,
						hasSessionAgentRuntimeObservation(
							sessionRuntime,
							sessionAgentRuntimeObservers[sessionId],
						),
					);
			const metadataKey = space.hmuxIdentity
				? hmuxSessionMetadataKey(
						space.hmuxIdentity.workspaceId,
						space.hmuxIdentity.sessionId,
					)
				: undefined;
			const managedPromotion =
				interfaceMode === "basic"
					? ("hidden" as const)
					: hmuxManagedPromotionAvailability(
							{
								kind: space.kind,
								hostId,
								runtime: space.hmuxIdentity?.runtime,
								workspaceId: space.hmuxIdentity?.workspaceId,
								provider,
								displayState,
								busy: sessionRuntime?.activity === "working",
								cwd,
							},
							projects,
						);

			const shellMark = shell
				? shellPaneMark(space, {
						sessionAgent,
						sessionAgentRuntimeState,
						endedSessions: endedByMetadataKey,
					})
				: undefined;

			return {
				key: space.key,
				desktopId: space.desktopId,
				desktopName: desktopById.get(space.desktopId)?.name ?? "",
				sessionId,
				kind: space.kind,
				agentId: space.agentId,
				cwd,
				title,
				detail: detail.text,
				detailSource: detail.source,
				/** 최근 활동 시각 — 행 정보줄 오른쪽의 상대시간용. */
				activityAt: agentRowActivityAt(
					activityEntry,
					agent
						? conversationActivityAt(agent.id, managedConversationId(agent))
						: undefined,
				),
				/** 시안의 프로젝트 그룹 머리행에 쓰는 소속 프로젝트 */
				projectId: repositoryProject?.id,
				repositoryId: repository?.id,
				projectName: repository?.name ?? hostLabel,
				/** The server's name, where the repository's heading stands for
				 *  copies on several computers. */
				computer:
					hostId &&
					repositoryProject &&
					projectIndex.onSeveralComputers(repositoryProject.id)
						? hostLabel
						: undefined,
				relativePath,
				branch: agent?.branch,
				hostLabel,
				/** 원격 세션의 host id (로컬이면 undefined) — 추가 위치 목록용 */
				hostId,
				provider,
				hmuxRuntime: space.hmuxIdentity?.runtime,
				hmuxWorkspaceId: space.hmuxIdentity?.workspaceId,
				/** 이 줄이 가리키는 hmux 세션 id — 폰이 세션을 알아보는 유일한
				 *  값이다. 에이전트 pane 은 이것을 자기 안에 들고 있지 않아
				 *  규칙이 한 군데에 있다(`paneHmuxSessionId`). */
				hmuxSessionId: paneHmuxSessionId(space, agent),
				hmuxSessionName: metadataKey
					? sessionNameByMetadataKey[metadataKey]
					: undefined,
				/** A plain shell's mark, read as the rest watch reads it. */
				shellState: shellMark?.state,
				shellStateReported: shellMark?.reported,
				managedPromotion,
				/** hmux host 빌드(version+git12) — 다중 빌드 공존 가시화 (tooltip용) */
				hostBuild: metadataKey
					? hostBuildByMetadataKey[metadataKey]
					: undefined,
				// B2 표시 상태 — 에이전트는 watcher 해석값, 터미널은 프로바이더가
				// 붙었을 때만 legacy 활동값 그대로. (행의 상태 신호는 이것 하나다.)
				displayState,
				/** Why a person is needed: an Agent's entry in the needs-person
				 *  map the rail badge and Next up read; a provider found in a
				 *  plain shell, by the same rule over its display state. */
				needsPerson: agent
					? needsPerson.get(agent.id)?.reason
					: needsPersonReason({ displayState }),
				/** A program's own attributed report that it is waiting; presentation
				 *  only, never part of displayState. Flat, as rows compare by field. */
				programStatusKind: programNotice?.kind,
				programStatusApp: programNotice?.app,
				programStatusMessage: programNotice?.message,
				/** What the Agent's backend recovery does by itself, by the
				 *  rule every Agent row follows. */
				...(agent
					? agentRecoveryNote(
							{
								continuesAtMs: recoveryWaits[agent.id],
								heldReason: recoveryHeld[agent.id],
								heldAccount: agentAccountName(
									agent,
									accounts,
									agentUsesBackendLogins(
										agent,
										projectIndex.byId.get(agent.projectId),
									),
								),
								switchingAccount: switchingAccount[agent.id],
								limitResetsAtMs: recoveryLimits[agent.id],
								restingSinceMs: restingSince[agent.id],
							},
							agentState,
							needsPerson.has(agent.id),
						)
					: {}),
				unread: agent
					? isAgentUnread({ turns, readMarks, watchedFinishes }, agent.id)
					: false,
				/** The row's relation node, the lead node it nests under, and
				 *  its start order among that lead's workers. */
				relationKey,
				leadKey,
				workerOrder:
					leadKey && agent ? agentStartOrder.get(agent.id) : undefined,
				...(space.hidden ? { hidden: true as const } : {}),
				...(agent && agentNotificationsMuted(agent)
					? { notificationsMuted: true as const }
					: {}),
			};
		});
	}, [
		interfaceMode,
		spaces,
		hiddenPanes,
		openPanes,
		desktopOrder,
		titleRevision,
		agentById,
		agentStartOrder,
		relations,
		shellNodes,
		sessionCwd,
		sessionTitle,
		sessionAgent,
		projects,
		sshHosts,
		sessionActivity,
		activity,
		sessionAgentRuntimeState,
		sessionAgentRuntimeObservers,
		displayStates,
		needsPerson,
		turns,
		readMarks,
		watchedFinishes,
		recoveryWaits,
		recoveryHeld,
		recoveryLimits,
		accounts,
		switchingAccount,
		restingSince,
		restingAfterFailure,
		waitsForLead,
		hostBuildByMetadataKey,
		sessionNameByMetadataKey,
		endedByMetadataKey,
	]);

	return useStableRows(rows);
}

/** 화면에 그릴 준비가 끝난 스페이스 한 줄 (내부 분류 타입 `Space`와 구분) */
export type SpaceRow = ReturnType<typeof useSpaces>[number];
