import { pageWork } from "@/lib/workspace/performance/pageWork";
import { create } from "zustand";
import {
  createAgentChatDraftStoreSlice,
  type AgentChatDraftStoreSlice,
} from "@/lib/agents/chat/agentChatDraftStoreSlice";
import { persist } from "zustand/middleware";
import { track } from "@/lib/ipc/telemetry";
import { reorderDesktopItems } from "@/lib/workspace/desktop/desktopOrder";
import { recordDesktopVisit } from "@/lib/workspace/desktop/desktopTabOrder";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { dropPinnedPanesForDesktop, togglePinnedPane } from "@/lib/workspace/pane/panePin";
import { isAgentPinned, withAgentPanePinsMoved, withAgentPinned } from "@/lib/agents/agentPin";
import { capFileTreeRoots } from "@/lib/persistence/storeCollections";
import {
  migratePersistedState,
  normalizePersistedState,
  persistedSlice,
  type PersistedAppState,
} from "@/lib/persistence/persistedAppState";
import { nanoid } from "nanoid";
import type { Space } from "@/types";
import { createReferenceAwareLocalStorage } from "@/lib/persistence/persistStorage";
import { convergePersistedAppState } from "@/lib/persistence/persistedAppStateConvergence";
import { publishDurableStoreChanged } from "@/lib/workspace/window/durableStoreBroadcast";
import { requestSpaceWindow, thisWindowShows } from "@/lib/workspace/window/spaceWindow";
import {
  DEFAULT_SPACE,
  hasRegularSpace,
  nextSpaceName,
} from "@/lib/workspace/desktop/desktopNames";
import { withDesktopStateCompatibility } from "@/lib/workspace/desktop/desktopStateCompatibility";
import { normalizePersistedPaneLayout } from "@/lib/workspace/layout/persistedPaneLayout";
import type {
  AddDesktopOptions,
  AddSpaceOptions,
  SpaceDesktopCompatibilitySlice,
} from "@/lib/workspace/desktop/desktopStateCompatibilityTypes";
export type { AddDesktopOptions, AddSpaceOptions };
import {
  createProviderLaunchDefaultsStoreSlice,
  type ProviderLaunchDefaultsStoreSlice,
} from "@/lib/settings/providerLaunchDefaultsStoreSlice";
import {
  createSessionRuntimeStoreSlice,
  type SessionRuntimeStoreSlice,
} from "@/lib/sessions/runtime/sessionRuntimeStoreSlice";
import {
  createScmReviewStoreSlice,
  type ScmReviewStoreSlice,
} from "@/lib/scm/review/scmReviewStoreSlice";
import {
  createSshHostsStoreSlice,
  type SshHostsStoreSlice,
} from "@/lib/ssh/sshHostsStoreSlice";
import {
  createAccountProfilesStoreSlice,
  type AccountProfilesStoreSlice,
} from "@/lib/agents/accountProfilesStoreSlice";
import {
  createAgentRegistryStoreSlice,
  type AgentRegistryStoreSlice,
} from "@/lib/agents/agentRegistryStoreSlice";
import {
  createAppPrefsStoreSlice,
  type AppPrefsStoreSlice,
} from "@/lib/settings/appPrefsStoreSlice";
import {
  createProjectsStoreSlice,
  type ProjectsStoreSlice,
} from "@/lib/spaces/projectsStoreSlice";
import { applyProjectRepositoryObservation, planProjectRegistration } from "@/lib/spaces/projectAdd";

/** 왼쪽 아이콘 레일에서 고를 수 있는 사이드바 패널. */
export type { SidebarTab } from "@/lib/sidebar/sidebarTabs";

// 외관 설정은 lib/uiPrefs로 추출 — 기존 import 경로 호환을 위해 재노출한다.
import { DEFAULT_UI_PREFS, type UiPrefs } from "@/lib/settings/uiPrefs";
import {
  type FocusContext,
  sameFocusContext,
} from "@/lib/workspace/focusContext";
export { DEFAULT_UI_PREFS, type UiPrefs };

// 알림 설정·누적 통계는 lib/notifyPrefs로 추출 — 기존 import 경로 호환을 위해 재노출.
import {
  DEFAULT_NOTIFY_PREFS,
  type AppStats,
  type NotifyPrefs,
} from "@/lib/settings/notifyPrefs";
export { DEFAULT_NOTIFY_PREFS, type AppStats, type NotifyPrefs };

export interface AppState
  extends SpaceDesktopCompatibilitySlice,
    AgentChatDraftStoreSlice,
    ProviderLaunchDefaultsStoreSlice,
    SessionRuntimeStoreSlice,
    ScmReviewStoreSlice,
    SshHostsStoreSlice,
    AccountProfilesStoreSlice,
    AppPrefsStoreSlice,
    ProjectsStoreSlice,
    AgentRegistryStoreSlice {
  chatSubmissions?: PersistedAppState["chatSubmissions"];
  /** 고정된 pane (panePinKey → true) — 닫기 전 확인 (lib/panePin) */
  pinnedPanes: Record<string, boolean>;
  togglePanePin: (paneId: string) => void;
  /** Pins an agent, or unpins it (lib/agents/agentPin): by the backend that
   *  runs it and its id there, as its row in the Work list is named. */
  setAgentPinned: (profile: string, agentId: string, pinned: boolean) => void;
  layouts: Record<string, unknown>;
  /** 현재 포커스한 패널의 작업 폴더 컨텍스트 (오른쪽 파일 트리 루트) */
  focusCtx: FocusContext | null;
  /** 파일 트리에서 마지막으로 연 파일 — 트리 키별. 돌아왔을 때 보던 파일을 표시한다.
   *  펼침은 별도 스토어(`useFileTreeExpansion`)가 소유한다. */
  fileTreeSelected: Record<string, string>;
  // runtime (not persisted) — 세션 런타임 캐시·액션은 SessionRuntimeStoreSlice
  // (lib/sessions/runtime/sessionRuntimeStoreSlice)가 소유한다.
  /** 저장하지 않은 파일 편집 내용. 키는 `source:hostId:path`.
   *  dockview에 탭 닫기를 막는 훅이 없어서, 닫아도 초안을 여기 남겨두고
   *  같은 파일을 다시 열면 복구한다. persist 제외(앱 재시작하면 사라짐). */
  fileDrafts: Record<string, string>;

  setFocusCtx: (c: AppState["focusCtx"]) => void;
  /** 파일 트리에서 연 파일 기억 — 트리 키별. */
  setFileTreeSelected: (rootKey: string, path: string) => void;
  /** null이면 초안을 버린다(저장 완료·되돌리기). */
  setFileDraft: (key: string, content: string | null) => void;
}

// 4: tabOrder 기본값 recent -> manual. 기존 설치는 uiPrefs를 통째로 저장하고
//    있어서 기본값만 바꾸면 저장분이 이겨 아무에게도 도달하지 않는다.
// 5: 배선된 uiPrefs 기본값도 저장분과 함께 옮긴다; 6은 durable Desktop vocabulary를
//    canonical Space schema로 옮긴다.
// 11: defaultAgentPane default terminal -> chat (migrateDefaultAgentPane).
import { DURABLE_APP_STORE_NAME, PERSIST_VERSION } from "@/lib/persistence/durableAppStoreName";
export { DURABLE_APP_STORE_NAME, PERSIST_VERSION };

export const durableAppStorage =
  createReferenceAwareLocalStorage<PersistedAppState>({
    convergeState: convergePersistedAppState,
    onCommitted: (name) => void publishDurableStoreChanged(name),
  });

/** What was kept, as this app reads pins: a pin on an agent's pane is the
 *  agent's (#2651). The same step at every load, so a pin an app from before
 *  agent pins made moves too, and nothing waits on a version step. */
function withAgentPinsLoaded<Kept extends Pick<PersistedAppState, "pinnedPanes" | "layouts" | "agents">>(
  kept: Kept,
): Kept {
  return {
    ...kept,
    pinnedPanes: withAgentPanePinsMoved(kept.pinnedPanes, kept.layouts, kept.agents),
  };
}

/** The Space a window goes to when the one it shows is removed: the last one
 *  it can show. Removal keeps a regular Space, which every window can show. */
function lastSpaceShownHere(spaces: Space[]): Space {
  const shown = spaces.filter(thisWindowShows);
  return shown[shown.length - 1];
}

const INITIAL_SPACES: Space[] = [DEFAULT_SPACE];
const INITIAL_SPACE_VISITS: Record<string, number> = {};

export const useStore = create<AppState>()(
  withDesktopStateCompatibility<Space, AppState, [["zustand/persist", PersistedAppState]]>(persist(
    (set, get) => ({
      spaces: INITIAL_SPACES,
      activeSpaceId: DEFAULT_SPACE.id,
      spaceVisits: INITIAL_SPACE_VISITS,
      desktops: INITIAL_SPACES,
      activeDesktopId: DEFAULT_SPACE.id,
      desktopVisits: INITIAL_SPACE_VISITS,
      pinnedPanes: {},
      chatSubmissions: {},
      layouts: {},
      focusCtx: null,
      fileTreeSelected: {},
      ...createAgentRegistryStoreSlice(set),
      ...createAgentChatDraftStoreSlice(set),
      ...createProjectsStoreSlice(set, get, async (candidate) => {
        const registration = await durableAppStorage.transact(DURABLE_APP_STORE_NAME, (current) => {
          const state = normalizePersistedState(current?.state ?? persistedSlice(get()));
          const registered = planProjectRegistration(state.projects, candidate);
          return {
            value: { version: PERSIST_VERSION, state: persistedSlice({ ...state, projects: registered.projects }) },
            result: registered,
          };
        });
        // Project the committed list; names and IDs are decided inside the
        // existing cross-window storage transaction, before any UI update.
        set({ projects: registration.projects });
        return registration.project;
      }, async (project, isRepo) => {
        const projects = await durableAppStorage.transact(DURABLE_APP_STORE_NAME, (current) => {
          const state = normalizePersistedState(current?.state ?? persistedSlice(get()));
          const projects = applyProjectRepositoryObservation(state.projects, project, isRepo);
          return {
            value: { version: PERSIST_VERSION, state: persistedSlice({ ...state, projects }) },
            result: projects,
          };
        });
        set({ projects });
      }),
      ...createAppPrefsStoreSlice(set),
      ...createAccountProfilesStoreSlice(set, get),
      ...createProviderLaunchDefaultsStoreSlice<AppState>(set),

      ...createSessionRuntimeStoreSlice(set),
      ...createScmReviewStoreSlice(set),
      ...createSshHostsStoreSlice(set, get),
      fileDrafts: {},

      setFocusCtx: (c) =>
        set((state) =>
          sameFocusContext(state.focusCtx, c) ? state : { focusCtx: c },
        ),

      setFileTreeSelected: (rootKey, path) =>
        set((s) => ({
          fileTreeSelected: capFileTreeRoots(s.fileTreeSelected, rootKey, path),
        })),

      addSpace: (opts) => {
        const space: Space = {
          id: `desk-${nanoid(6)}`,
          name: opts?.name?.trim() || nextSpaceName(get().spaces),
        };
        if (opts?.kind) space.kind = opts.kind;
        if (opts?.originSpaceId) space.originSpaceId = opts.originSpaceId;
        if (opts?.returnLayout !== undefined) space.returnLayout = opts.returnLayout;
        // Making the new Space active is a reveal, like setActiveSpace's, and
        // like it never of a Space this window cannot show.
        const activate = opts?.activate !== false && thisWindowShows(space);
        if (activate) useWindowSidebarStore.getState().showSpaces();
        // Space creation can carry one atomic set of initial layout updates.
        // Popout stages an empty Space; its move commits after native creation.
        set((s) => ({
          spaces: [...s.spaces, space],
          ...(activate ? { activeSpaceId: space.id } : {}),
          ...(opts?.initialLayout !== undefined || opts?.layoutUpdates
            ? {
                layouts: {
                  ...s.layouts,
                  ...opts?.layoutUpdates,
									...(opts?.initialLayout !== undefined
										? { [space.id]: opts.initialLayout }
										: {}),
                },
              }
            : {}),
        }));
        if (!opts?.kind) track("space_created");
        return space.id;
      },

      removeSpace: (id) => {
        set((s) => {
          const spaces = s.spaces.filter((d) => d.id !== id);
          // The main window needs a Space it can show, and a popout Space
          // is not one.
          if (!hasRegularSpace(spaces)) {
            spaces.push({ ...DEFAULT_SPACE, id: `desk-${nanoid(6)}` });
          }
          const layouts = { ...s.layouts };
          delete layouts[id];
          return {
            spaces,
            layouts,
            // 이 데스크탑 pane들의 고정 기록도 함께 거둔다 (유령 고정 방지).
            pinnedPanes: dropPinnedPanesForDesktop(s.pinnedPanes, id),
            activeSpaceId:
							s.activeSpaceId === id
								? lastSpaceShownHere(spaces).id
								: s.activeSpaceId,
          };
        });
      },

      renameSpace: (id, name) =>
        set((s) => ({
          spaces: s.spaces.map((d) => (d.id === id ? { ...d, name } : d)),
        })),

      reorderSpace: (sourceId, targetId, position) =>
        set((s) => {
          const spaces = reorderDesktopItems(
            s.spaces,
            sourceId,
            targetId,
            position,
          );
          return spaces ? { spaces } : {};
        }),

      togglePanePin: (paneId) =>
        set((s) => ({ pinnedPanes: togglePinnedPane(s.pinnedPanes, paneId) })),
      setAgentPinned: (profile, agentId, pinned) =>
        set((s) =>
          isAgentPinned(s.pinnedPanes, profile, agentId) === pinned
            ? {}
            : { pinnedPanes: withAgentPinned(s.pinnedPanes, profile, agentId, pinned) },
        ),

      // 최근순 정렬일 때만 기록한다 — 수동에서도 쓰면 전환마다 영속 슬라이스 전체가 직렬화된다.
      // A reveal is a person going to the Space, so it also brings the Spaces
      // deck forward from Work, even for the Space already active; a mount
      // only makes the Space's Dockview exist and leaves the view alone.
      // A Space that only another window shows (thisWindowShows) stays there:
      // a person who goes to it from this window is taken to that window.
      setActiveSpace: (id, intent) => {
        const space = get().spaces.find((candidate) => candidate.id === id);
        if (space && !thisWindowShows(space)) {
          if (intent === "reveal") requestSpaceWindow(id);
          return;
        }
        if (intent === "reveal") useWindowSidebarStore.getState().showSpaces();
        set((s) =>
          (s.uiPrefs?.tabOrder ?? DEFAULT_UI_PREFS.tabOrder) !== "recent"
            ? s.activeSpaceId === id
              ? s
              : { activeSpaceId: id }
            : {
                activeSpaceId: id,
                spaceVisits: recordDesktopVisit(s.spaceVisits, id, Date.now(), s.spaces.map((d) => d.id)),
              },
        );
      },

      saveLayout: (spaceId, layout) =>
        set((s) => ({
          layouts: {
            ...s.layouts,
            [spaceId]: normalizePersistedPaneLayout(layout),
          },
        })),

      addDesktop: (opts) =>
        get().addSpace({
          ...opts,
          originSpaceId: opts?.originDesktopId,
        }),
      removeDesktop: (id) => get().removeSpace(id),
      renameDesktop: (id, name) => get().renameSpace(id, name),
      reorderDesktop: (sourceId, targetId, position) =>
        get().reorderSpace(sourceId, targetId, position),
      setActiveDesktop: (id, intent) => get().setActiveSpace(id, intent),

      setFileDraft: (key, content) =>
        set((st) => {
          if (content === null) {
            if (!(key in st.fileDrafts)) return st;
            const next = { ...st.fileDrafts };
            delete next[key];
            return { fileDrafts: next };
          }
          if (st.fileDrafts[key] === content) return st;
          return { fileDrafts: { ...st.fileDrafts, [key]: content } };
        }),
    }),
    {
      name: DURABLE_APP_STORE_NAME,
      version: PERSIST_VERSION,
      storage: durableAppStorage,
      // 화살표로 감싼다 — persistedSlice의 매개변수 타입(PersistedAppState)이
      // 그대로 들어가면 zustand가 스토어 타입을 그쪽으로 좁혀 버린다.
      partialize: (state) => persistedSlice(state),
      migrate: (persistedState, fromVersion) =>
        migratePersistedState(persistedState, fromVersion),
      merge: (persistedState, currentState) => ({
        ...currentState,
        ...withAgentPinsLoaded(normalizePersistedState(persistedState)),
        // Rehydration restores client data, not the backend-owned launch policy.
        // SSH registration rehydrates before consuming this projection.
        ...(currentState.providerLaunchDefaults === null
          ? {}
          : {
              skipPermissions: currentState.skipPermissions,
              legacySkipPermissions: undefined,
            }),
      }),
      onRehydrateStorage: () => {
        return (state, error) => {
          if (error) {
            console.error("[store] Hydration failed:", error);
            // zustand swallows a migrate/merge failure and keeps the defaults;
            // without the quarantine the next update would write them over
            // every saved space and pane. It also reports the localized error.
            durableAppStorage.quarantineHydrationFailure(
              DURABLE_APP_STORE_NAME,
              error,
            );
          } else {
            if (!state) {
              console.warn("[store] Hydration returned null state");
            } else {
              console.log("[store] Hydration completed successfully");
            }
          }
        };
      },
    },
  )),
);

/** Reconcile this realm's dirty projection before replacing it from storage. */
export async function rehydrateAppStoreFromDurableStorage(): Promise<void> {
	let previousPendingId: number | null = null;
	for (;;) {
		await durableAppStorage.reconcile(DURABLE_APP_STORE_NAME);
		const pendingId = durableAppStorage.pendingProjectionId?.() ?? null;
		if (pendingId === null || pendingId === previousPendingId) break;
		previousPendingId = pendingId;
	}
	const persistence = useStore as unknown as {
		persist: { rehydrate: () => Promise<void> | void };
	};
	await Promise.resolve(persistence.persist.rehydrate());
}

useStore.subscribe(() => {
	pageWork.counts["write.app"]++;
});
