import { supportsSkipPermissions } from "@/lib/agents/providerPermissions";
import { normalizeAgentUpdateNotNow } from "@/lib/agents/agentUpdateNotNow";
import { normalizeAppUpdateReminder } from "@/lib/updates/appUpdateReminder";
import { normalizeAgentUpdateAsks } from "@/lib/agents/agentUpdateAsk";
// 영속 슬라이스와 그 정규화 — store에서 추출(god-file 다이어트).
//
// localStorage 내용은 신뢰하지 않는 입력으로 다룬다: 손으로 고쳤을 수도,
// 구버전 스키마일 수도 있다. 여기서 한 번 걸러 store가 항상 온전한 모양으로
// 시작하게 한다. zustand·Tauri를 몰라 vitest에서 그대로 검증할 수 있다.

import {
  DEFAULT_SPACE,
  hasRegularSpace,
  migrateLegacyDesktopName,
} from "@/lib/workspace/desktop/desktopNames";
import { detectDesktopPlatform } from "@/lib/workspace/desktop/desktopPlatform";
import {
  normalizePersistedAccountsToForget,
  normalizePersistedActiveAccounts,
} from "@/lib/persistence/persistedAccounts";
import { normalizePersistedAgents } from "@/lib/persistence/persistedAgents";
import type { KeyChord, ShortcutOverride } from "@/lib/settings/shortcutBindings";
import { systemShortcutFrom } from "@/lib/quickMessage/systemShortcut";
import { normalizeSessionsViewOptions } from "@/lib/sessions/sessionsViewOptions";
import { normalizeQuickCommands } from "@/lib/workspace/pane/quickCommands";
import {
  normalizedNotifyPrefs,
  type NotifyPrefs,
} from "@/lib/settings/notifyPrefs";
import {
  DEFAULT_TERMINAL_FONT_SIZE,
  normalizeTerminalLineHeight,
} from "@/lib/terminal/renderer/terminalFont";
import {
  normalizeTerminalPrefs,
  type TerminalPrefs,
} from "@/lib/terminal/terminalPrefs";
import { DEFAULT_UI_PREFS, type UiPrefs } from "@/lib/settings/uiPrefs";
import { normalizeStarterBuildUuid } from "@/lib/settings/localNetworkNotice";
import { seenFirstStartHints } from "@/lib/onboarding/firstStartHistory";
import {
  RAIL_VIEWS_EXPLICIT_VERSION,
  normalizeRailViewMarks,
} from "@/lib/sidebar/railViews";
import { parseThemeDefinition, type ThemeDefinition } from "@/lib/theme/themeDefinition";
import { normalizePersistedThemeScheme } from "@/lib/theme/themeIdCompatibility";
import { normalizePersistedPaneLayouts } from "@/lib/workspace/layout/persistedPaneLayout";
import { locateSavedGitPanes } from "@/lib/scm/gitPaneTarget";
import {
  normalizeSshHostCredential,
} from "@/lib/ssh/sshCredentialClaim";
import {
  normalizeSavedPortForwards,
  type SavedPortForwards,
} from "@/lib/ssh/savedPortForwards";
import { type LangSetting, langSettingFrom } from "@/lib/i18n";
import {
  type AccountProfile,
  type Agent,
  type Desktop,
  PROVIDERS,
  type Project,
  type Provider,
  type Space,
  type SshHostConfig,
} from "@/types";

/**
 * 재시작 뒤에도 살아남아야 하는 상태.
 *
 * AppState에서 Pick 하지 않고 독립 선언한다 — store.ts가 이 모듈을 import
 * 하므로 반대 방향 의존이 생기면 순환이 된다. AppState가 구조적으로 이
 * 필드들을 포함하므로 persistedSlice(state)는 그대로 통한다.
 */
// interface가 아니라 type 별칭이다 — interface에는 암묵적 인덱스 시그니처가
// 없어서 zustand persist의 Record<string, unknown> 제약을 만족하지 못한다.
export type PersistedAppState = {
  spaces: Space[];
  spaceVisits: Record<string, number>;
  pinnedPanes: Record<string, boolean>;
  shortcutOverrides: Record<string, ShortcutOverride>;
  /** The quick message box's system-wide key; null when none is set. */
  quickMessageShortcut: string | null;
  layouts: Record<string, unknown>;
  fileTreeSelected: Record<string, string>;
  terminalFontSize: number;
  terminalPrefs: TerminalPrefs;
  uiPrefs: UiPrefs;
  defaultProviderUpgrade?: "pending" | "moved";
  notifyPrefs: NotifyPrefs;
  projects: Project[];
  pinnedProjects: string[];
  agents: Agent[];
  sshHosts: SshHostConfig[];
  /** Absent before forwards were kept across launches (#1944). */
  savedPortForwards?: SavedPortForwards;
  accounts: AccountProfile[];
  activeAccounts: Partial<Record<Provider, string>>;
  /** Removed accounts whose ID the backend is still to forget (#3202). */
  accountsToForget: Pick<AccountProfile, "id" | "provider">[];
  customThemes: ThemeDefinition[];
  /** Legacy migration input only. Backend projections are never persisted. */
  skipPermissions?: Partial<Record<Provider, boolean>>;
  language: LangSetting;
};

/** persist의 partialize — 런타임 전용 필드를 빼고 저장 대상만 고른다. */
export function persistedSlice(
  state: PersistedAppState & {
    legacySkipPermissions?: Partial<Record<Provider, boolean>>;
  },
): PersistedAppState {
  return {
    spaces: state.spaces,
    spaceVisits: state.spaceVisits,
    pinnedPanes: state.pinnedPanes,
    shortcutOverrides: state.shortcutOverrides,
    quickMessageShortcut: state.quickMessageShortcut,
    layouts: normalizePersistedPaneLayouts(state.layouts),
    fileTreeSelected: state.fileTreeSelected,
    terminalFontSize: state.terminalFontSize,
    terminalPrefs: state.terminalPrefs,
    uiPrefs: state.uiPrefs,
    ...(state.defaultProviderUpgrade ? { defaultProviderUpgrade: state.defaultProviderUpgrade } : {}),
    notifyPrefs: state.notifyPrefs,
    projects: state.projects,
    pinnedProjects: state.pinnedProjects,
    agents: state.agents,
    sshHosts: state.sshHosts,
    ...(state.savedPortForwards
      ? { savedPortForwards: state.savedPortForwards }
      : {}),
    accounts: state.accounts,
    activeAccounts: state.activeAccounts,
    accountsToForget: state.accountsToForget,
    customThemes: state.customThemes,
    ...(state.legacySkipPermissions
      ? { skipPermissions: state.legacySkipPermissions }
      : {}),
    language: state.language,
  };
}

function recordValue(value: unknown): Record<string, unknown> {
  return value && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};
}

/** 문자열 키 → 숫자 값만 남긴다 (Space 방문 시각). */
function numberRecord(value: unknown): Record<string, number> {
  return Object.fromEntries(
    Object.entries(recordValue(value)).flatMap(([key, at]) =>
      typeof at === "number" && Number.isFinite(at) ? [[key, at] as const] : [],
    ),
  );
}

/** true인 항목만 남긴다 (고정된 pane). false 찌꺼기는 버린다. */
function trueRecord(value: unknown): Record<string, boolean> {
  return Object.fromEntries(
    Object.entries(recordValue(value)).flatMap(([key, on]) =>
      on === true ? [[key, true] as const] : [],
    ),
  );
}

/** 단축키 재지정 — 저장분이 손상됐을 수 있으니 모양이 맞는 항목만 남긴다.
 *  null은 "일부러 비운 할당"이라 유효한 값이므로 그대로 통과시킨다. */
function shortcutOverrideRecord(value: unknown): Record<string, ShortcutOverride> {
  const entries: [string, ShortcutOverride][] = [];
  for (const [id, chord] of Object.entries(recordValue(value))) {
    if (chord === null) {
      entries.push([id, null]);
      continue;
    }
    const candidate = chord as Partial<KeyChord> | null;
    if (
      candidate &&
      typeof candidate.key === "string" &&
      candidate.key !== "" &&
      typeof candidate.mod === "boolean" &&
      typeof candidate.shift === "boolean" &&
      typeof candidate.alt === "boolean"
    ) {
      entries.push([id, candidate as KeyChord]);
    }
  }
  return Object.fromEntries(entries);
}

function owns(raw: Record<string, unknown>, key: string): boolean {
  return Object.getOwnPropertyDescriptor(raw, key) !== undefined;
}

function normalizeSpaces(raw: Record<string, unknown>): Space[] {
  // canonical key가 존재하면 legacy 복사본은 보지 않는다. 두 mutable authority가
  // 생기지 않도록 mixed snapshot의 우선순위를 필드별로 고정한다.
  const value = owns(raw, "spaces") ? raw.spaces : raw.desktops;
  const spaces = Array.isArray(value)
    ? value.flatMap((entry) => {
        const candidate = recordValue(entry);
        const legacyCandidate = candidate as Partial<Desktop>;
        if (
          typeof candidate.id !== "string" ||
          typeof candidate.name !== "string"
        ) {
          return [];
        }
        const originSpaceId =
          typeof candidate.originSpaceId === "string"
            ? candidate.originSpaceId
            : typeof legacyCandidate.originDesktopId === "string"
              ? legacyCandidate.originDesktopId
              : undefined;
        const space: Space = {
          id: candidate.id,
          name: candidate.name,
          ...(candidate.kind === "popout" ? { kind: "popout" } : {}),
          ...(originSpaceId ? { originSpaceId } : {}),
          ...(owns(candidate, "returnLayout")
            ? { returnLayout: candidate.returnLayout }
            : {}),
        };
        return [space];
      })
    : [];
  // The main window needs a Space it can show, and a popout Space is not one.
  return hasRegularSpace(spaces) ? spaces : [...spaces, DEFAULT_SPACE];
}

export type HydratedPersistedAppState = PersistedAppState & {
  savedPortForwards: SavedPortForwards;
  skipPermissions: Partial<Record<Provider, boolean>>;
  legacySkipPermissions?: Partial<Record<Provider, boolean>>;
};

function providerBooleanRecord(
  value: unknown,
): Partial<Record<Provider, boolean>> {
  return Object.fromEntries(
    Object.entries(recordValue(value)).flatMap(([provider, enabled]) =>
      provider in PROVIDERS && typeof enabled === "boolean"
        ? [[provider, enabled && supportsSkipPermissions(provider)] as const]
        : [],
    ),
  ) as Partial<Record<Provider, boolean>>;
}

const LEGACY_MODE_KEY = "interfaceMode";

function normalizeCanonicalPersistedState(
  value: unknown,
): HydratedPersistedAppState {
  const raw = recordValue(value);
  const spaces = normalizeSpaces(raw);

  const projects = Array.isArray(raw.projects) ? (raw.projects as Project[]) : [];
  const accounts = Array.isArray(raw.accounts) ? (raw.accounts as AccountProfile[]) : [];
  const activeAccounts = normalizePersistedActiveAccounts(raw.activeAccounts, accounts);
  // 저장분은 신뢰하지 않는 입력으로 취급한다 — parseThemeDefinition을 다시
  // 통과시켜, localStorage를 손으로 건드렸거나 스키마가 바뀐 구버전 항목이
  // 검증 없이 활성 스킴으로 쓰이는 일을 막는다.
  const customThemes = Array.isArray(raw.customThemes)
    ? raw.customThemes.flatMap((entry) => {
        const parsed = parseThemeDefinition(entry);
        return parsed.theme ? [parsed.theme] : [];
      })
    : [];
  const uiPrefs = { ...recordValue(raw.uiPrefs) };
  if (uiPrefs.firstStartHintsSeen !== undefined)
    uiPrefs.firstStartHintsSeen = seenFirstStartHints({ firstStartHintsSeen: uiPrefs.firstStartHintsSeen, onboardingDismissed: uiPrefs.onboardingDismissed === true });
  uiPrefs.railViews = normalizeRailViewMarks(
    uiPrefs.railViews,
    uiPrefs.railViewsVersion,
  );
  uiPrefs.railViewsVersion = RAIL_VIEWS_EXPLICIT_VERSION;
  // Preferences of features that are gone.
  delete uiPrefs[LEGACY_MODE_KEY];
  delete uiPrefs.surfaceOpacity;
  delete uiPrefs.slackTeamProfileId;
  const agentUpdateNotNow = normalizeAgentUpdateNotNow(uiPrefs.agentUpdateNotNow);
  if (agentUpdateNotNow) uiPrefs.agentUpdateNotNow = agentUpdateNotNow;
  else delete uiPrefs.agentUpdateNotNow;
  if (typeof uiPrefs.localNetworkNoticeAnswered !== "boolean") delete uiPrefs.localNetworkNoticeAnswered;
  const starterBuild = normalizeStarterBuildUuid(
    uiPrefs.localNetworkNoticeStarterBuild,
  );
  if (starterBuild) uiPrefs.localNetworkNoticeStarterBuild = starterBuild;
  else delete uiPrefs.localNetworkNoticeStarterBuild;
  if (typeof uiPrefs.agentUpdateAutomatic !== "boolean") delete uiPrefs.agentUpdateAutomatic;
  if (typeof uiPrefs.appUpdateBeta !== "boolean") delete uiPrefs.appUpdateBeta;
  const reminder = normalizeAppUpdateReminder(uiPrefs.appUpdateReminder);
  if (reminder) uiPrefs.appUpdateReminder = reminder;
  else delete uiPrefs.appUpdateReminder;
  const agentUpdateAsks = normalizeAgentUpdateAsks(uiPrefs.agentUpdateAsks);
  if (agentUpdateAsks) uiPrefs.agentUpdateAsks = agentUpdateAsks;
  else delete uiPrefs.agentUpdateAsks;
  uiPrefs.terminalLineHeight = normalizeTerminalLineHeight(uiPrefs.terminalLineHeight);
  Reflect.deleteProperty(uiPrefs, "spacesViewOptions");
  uiPrefs.quickCommands = normalizeQuickCommands(uiPrefs.quickCommands);
  uiPrefs.sessionsViewOptions = normalizeSessionsViewOptions(
    uiPrefs.sessionsViewOptions,
  );
  delete uiPrefs.spacesGroupBy;
  // Until 0.4.0: each ring had a preference of its own before this list (#2859).
  if (!Array.isArray(uiPrefs.hiddenUsageProviders)) {
    uiPrefs.hiddenUsageProviders = [
      ...(uiPrefs.showClaudeUsage === false ? ["claude"] : []),
      ...(uiPrefs.showCodexUsage === false ? ["codex"] : []),
    ];
  }
  delete uiPrefs.showClaudeUsage;
  delete uiPrefs.showCodexUsage;
  const themeScheme = normalizePersistedThemeScheme(uiPrefs.themeScheme);
  if (themeScheme) uiPrefs.themeScheme = themeScheme;
  else delete uiPrefs.themeScheme;

  const sshHosts = Array.isArray(raw.sshHosts)
    ? (raw.sshHosts as SshHostConfig[]).map(normalizeSshHostCredential)
    : [];
  const choice = uiPrefs.defaultProvider;
  const legacySkipPermissions = owns(raw, "skipPermissions")
    ? providerBooleanRecord(raw.skipPermissions)
    : undefined;
  return {
    spaces,
    layouts: locateSavedGitPanes(
      normalizePersistedPaneLayouts(recordValue(raw.layouts)),
      projects,
    ),
    spaceVisits: numberRecord(
      owns(raw, "spaceVisits") ? raw.spaceVisits : raw.desktopVisits,
    ),
    pinnedPanes: trueRecord(raw.pinnedPanes),
    shortcutOverrides: shortcutOverrideRecord(raw.shortcutOverrides),
    // Absent before #3098, and none then. Text this desktop's recorder never
    // writes is none, so a key it can't hold never reaches the native side.
    quickMessageShortcut: systemShortcutFrom(raw.quickMessageShortcut, detectDesktopPlatform()),
    fileTreeSelected: Object.fromEntries(
      Object.entries(recordValue(raw.fileTreeSelected)).flatMap(([root, path]) =>
        typeof path === "string" ? [[root, path] as const] : [],
      ),
    ),
    terminalFontSize: typeof raw.terminalFontSize === "number"
      ? raw.terminalFontSize
      : DEFAULT_TERMINAL_FONT_SIZE,
    terminalPrefs: normalizeTerminalPrefs(raw.terminalPrefs),
    uiPrefs: { ...DEFAULT_UI_PREFS, ...uiPrefs } as UiPrefs,
    defaultProviderUpgrade: raw.defaultProviderUpgrade === "pending" && choice === undefined
      ? "pending"
      : raw.defaultProviderUpgrade === "moved" && typeof choice === "string" && owns(PROVIDERS, choice)
        ? "moved"
        : undefined,
    notifyPrefs: normalizedNotifyPrefs(recordValue(raw.notifyPrefs)),
    projects,
    pinnedProjects: Array.isArray(raw.pinnedProjects)
      ? raw.pinnedProjects.filter((id): id is string => typeof id === "string")
      : [],
    agents: normalizePersistedAgents(raw.agents, projects),
    sshHosts,
    savedPortForwards: normalizeSavedPortForwards(raw.savedPortForwards, sshHosts),
    accounts,
    activeAccounts,
    accountsToForget: normalizePersistedAccountsToForget(raw.accountsToForget),
    customThemes,
    skipPermissions: legacySkipPermissions ?? {},
    ...(legacySkipPermissions ? { legacySkipPermissions } : {}),
    language: langSettingFrom(raw.language),
  };
}

/** Hydrates canonical or legacy durable state into the Space-native store. */
export function normalizePersistedState(value: unknown): HydratedPersistedAppState {
  return normalizeCanonicalPersistedState(value);
}

export function migratePersistedState(
  value: unknown,
  fromVersion: number,
): HydratedPersistedAppState {
  const wired = migrateWiredUiDefaults(value, fromVersion);
  const sized = migrateSplitterSize(wired, fromVersion);
  const paned = migrateDefaultAgentPane(sized, fromVersion);
  const raw = migrateTabOrder({ ...recordValue(paned) }, fromVersion) as Record<string, unknown>;
  if (fromVersion < 2) {
    const identityKey = owns(raw, "spaces") ? "spaces" : "desktops";
    const identities = raw[identityKey];
    if (Array.isArray(identities)) {
      raw[identityKey] = identities.map((identity) => {
        if (!identity || typeof identity !== "object") return identity;
        const candidate = identity as { name?: unknown };
        return typeof candidate.name === "string"
          ? { ...candidate, name: migrateLegacyDesktopName(candidate.name) }
          : candidate;
      });
    }
  }
  // v12 changed Auto. Keep the old choice until the local login list is complete.
  // New installations never run this migration.
  if (fromVersion < 12 && recordValue(raw.uiPrefs).defaultProvider === undefined)
    raw.defaultProviderUpgrade = "pending";
  return normalizeCanonicalPersistedState(raw);
}

/**
 * v5: 배선되면서 비로소 의미가 생긴 uiPrefs 값들을 저장분에서도 옮긴다.
 *
 * 셋 다 "읽는 곳이 없던 시절의 기본값"이 그대로 저장돼 있을 뿐이라 사용자가
 * 고른 값이 아니다. 그냥 기본값만 바꾸면 uiPrefs를 통째로 저장하는 기존
 * 설치에는 도달하지 않아, 배선과 동시에 모든 사용자가 원치 않는 동작을 받는다
 * (자동 디스크 쓰기가 켜지고, diff 줄바꿈이 꺼진다).
 *
 * (paneInactiveOpacity도 여기서 옮겼었으나 비활성 흐리기 자체가 제거됐다 —
 * 소유자 요청 2026-08-01. 저장에 남은 키는 읽는 곳이 없어 무해하다.)
 */
function migrateWiredUiDefaults(value: unknown, fromVersion: number): unknown {
  if (fromVersion >= 5) return value;
  const raw = recordValue(value);
  const uiPrefs = recordValue(raw.uiPrefs);
  const next = { ...uiPrefs };
  let changed = false;
  if (next.autoSaveFiles === true) {
    next.autoSaveFiles = DEFAULT_UI_PREFS.autoSaveFiles;
    changed = true;
  }
  if (next.diffWordWrap === false) {
    next.diffWordWrap = DEFAULT_UI_PREFS.diffWordWrap;
    changed = true;
  }
  return changed ? { ...raw, uiPrefs: next } : value;
}

/**
 * v9 retired the briefly shipped 6px default. v10 replaces the former 2px
 * default with 4px. Move those old defaults once; preserve other saved widths
 * and any width explicitly chosen after the migration.
 */
function migrateSplitterSize(value: unknown, fromVersion: number): unknown {
  const raw = recordValue(value);
  const uiPrefs = recordValue(raw.uiPrefs);
  const retiredDefault =
    (fromVersion < 9 && uiPrefs.splitterSize === 6) ||
    (fromVersion < 10 && uiPrefs.splitterSize === 2);
  if (!retiredDefault) return value;
  return {
    ...raw,
    uiPrefs: { ...uiPrefs, splitterSize: DEFAULT_UI_PREFS.splitterSize },
  };
}

/**
 * v11: new agents default to Chat in both interface modes (#552). uiPrefs is
 * stored whole, so a stored "terminal" is usually the former default, not a
 * choice. The choice was shown and took effect only in the Beta interface, so
 * a stored "terminal" next to a stored Beta mode may be explicit and is kept.
 * Everywhere else it moves to Chat once; a stored "chat" is always kept.
 */
function migrateDefaultAgentPane(value: unknown, fromVersion: number): unknown {
  if (fromVersion >= 11) return value;
  const raw = recordValue(value);
  const uiPrefs = recordValue(raw.uiPrefs);
  if (uiPrefs.defaultAgentPane !== "terminal" || uiPrefs[LEGACY_MODE_KEY] === "pro") return value;
  return {
    ...raw,
    uiPrefs: { ...uiPrefs, defaultAgentPane: DEFAULT_UI_PREFS.defaultAgentPane },
  };
}

/**
 * v4: 탭 순서 기본값을 recent -> manual로 내리면서, 이미 저장된 "recent"도 함께
 * 내린다.
 *
 * 저장된 "recent"는 사용자가 고른 값이 아니다 — 그 설정은 여태 아무 동작도 하지
 * 않았고(읽는 곳이 없었다) 기본값이 recent였을 뿐이다. 그대로 두면 이번 배선과
 * 동시에 모든 기존 사용자의 탭 스트립이 말없이 최근순으로 재정렬된다.
 * 명시적으로 "manual"을 저장해 둔 사람은 그대로 둔다.
 */
function migrateTabOrder(value: unknown, fromVersion: number): unknown {
  if (fromVersion >= 4) return value;
  const raw = recordValue(value);
  const uiPrefs = recordValue(raw.uiPrefs);
  if (uiPrefs.tabOrder !== "recent") return value;
  return { ...raw, uiPrefs: { ...uiPrefs, tabOrder: "manual" } };
}
