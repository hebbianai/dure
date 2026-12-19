// 에이전트 추가 다이얼로그의 상태 묶음.
//
// 컴포넌트는 렌더와 배선만 맡는다는 규약(AGENTS.md 프런트엔드 관례)에 따라
// 상태·비동기 조회를 여기로 뺀다. 계산 자체는 addAgentForm/gh/setupRun의
// 순수 함수가 하고, 이 훅은 그것들을 시간축에 붙일 뿐이다.

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
	useAvailableProviders,
	useVisibleProviders,
} from "@/lib/agents/agentInstalls";
import { resolveDefaultProvider } from "@/lib/agents/defaultProvider";
import { useStore } from "@/store";
import type { Project, Provider } from "@/types";
import {
  DEFAULT_WORKTREE_ROOT,
  hostOptions,
  modeChoiceForTab,
  projectsForHost,
  recentProjectChips,
  type AgentPermission,
  type WorktreeRoot,
  type WorktreeTab,
} from "@/lib/agents/addAgentForm";
import { branchNameForWorkItem, parseWorkItemRef, type GhWorkItem } from "@/lib/github/gh";
import { ghAuthState, ghWorkItem, ghWorkItems } from "@/lib/ipc/github";
import { authRemediation, type GhAuthState } from "@/lib/github/gh";
import { probeSetupCommand } from "@/lib/agents/setupRun";
import { listDir, listRemoteDir } from "@/lib/ipc";
import { t } from "@/lib/i18n";
import {
  accountChoiceLabel,
  appAccountChoices,
  backendAddLoginCommand,
  registryLoginChoices,
} from "@/lib/agents/agentAccountChoices";
import { initialAgentLaunchAccountId } from "@/lib/agents/agentLaunchCredential";
import { useBackendLogins } from "@/lib/agents/backendLoginRegistry";
import { providerSupportsAccountProfiles } from "@/lib/agents/providerCredentials";
import { supportsStructuredChat } from "@/lib/agents/providers";
import { useRegisteredAccountSync } from "@/lib/agents/registeredAccountSync";
import {
  hostLaunchFeatureLine,
  useBackendLaunchFeature,
} from "@/lib/settings/backendLaunchFeatures";
import {
  CODE_MODE_FEATURE,
  providerLaunchFeaturesTurnedOn,
} from "@/lib/settings/providerLaunchFeatures";
import { useOfferedLaunchFeatures } from "@/lib/settings/useOfferedLaunchFeatures";
import { projectAtPath } from "@/lib/spaces/projectAdd";
import { useHostBackend } from "./useHostBackend";

/** gh 인증이 준비되지 않았을 때 Github 탭에 띄울 안내. 번역은 여기서 건다 —
 *  gh.ts는 키만 주고 완성된 문장을 만들지 않는다(기본 언어가 영어다). */
function ghHint(tab: WorktreeTab, state: GhAuthState | null) {
  if (tab !== "github" || !state || state.kind === "ready") return null;
  const remediation = authRemediation(state);
  if (!remediation) return null;
  return { text: t(remediation.key, remediation.params), tone: "warn" as const };
}

export function useAddAgentForm(
  initialHostId: string | null,
  initialProvider?: Provider,
  /** Local Home inspection. It remains ephemeral until the user submits. */
  defaultProject?: Project | null,
  /** 호출부가 방금 확보한 프로젝트 — 목록에 나타나는 대로 이걸 고른다.
   *  initialPath로 열었거나 사용자가 폴더를 새로 고른 경우다. seq는 요청마다
   *  증가해, 같은 폴더를 다시 골라도 선택이 무시되지 않게 한다. */
  selection?: { projectId: string; seq: number } | null,
) {
  const projects = useStore((state) => state.projects);
  const sshHosts = useStore((state) => state.sshHosts);
  const accounts = useStore((state) => state.accounts);
  // The picker offers the logins registered from the CLI too.
  useRegisteredAccountSync();

  const [hostId, setHostId] = useState<string | null>(initialHostId);
  const [project, setProject] = useState<Project | null>(null);
  const [tab, setTab] = useState<WorktreeTab>("smart");
  const [query, setQuery] = useState("");
  // An explicit initialProvider (e.g. "new agent like this one") wins; otherwise
  // the stored default-agent preference, resolved against what is installed.
  const availableProviders = useAvailableProviders();
  const visibleProviders = useVisibleProviders();
  const preferredProvider = useStore((s) => s.uiPrefs.defaultProvider);
  const resolvedInitialProvider =
    initialProvider && visibleProviders.includes(initialProvider)
      ? initialProvider
      : resolveDefaultProvider(preferredProvider, availableProviders);
  const [provider, setProvider] = useState<Provider>(resolvedInitialProvider);
  const [selectedAccountId, setAccountId] = useState<string | null>(() => {
    const state = useStore.getState();
    const selectedProvider = resolvedInitialProvider;
    return initialAgentLaunchAccountId(
      selectedProvider,
      state.accounts,
      state.activeAccounts[selectedProvider],
    );
  });
  // Whether the person chose the account, rather than it being preselected.
  const [accountChosen, setAccountChosen] = useState(false);
  const chooseAccount = useCallback((id: string | null) => {
    setAccountId(id);
    setAccountChosen(true);
  }, []);
  // Until the person opens or closes Advanced, it is open only when the
  // account the dialog would use was skipped as signed out (below).
  const [advancedChoice, setAdvancedOpen] = useState<boolean | null>(null);
  const [worktreeRoot, setWorktreeRoot] = useState<WorktreeRoot>(DEFAULT_WORKTREE_ROOT);
  const [permission, setPermission] = useState<AgentPermission>("inherit");
  const choosePermission = useCallback((next: AgentPermission) => {
    setPermission(next);
  }, []);
  const chooseProvider = useCallback((next: Provider) => {
    setProvider(next);
    setAccountChosen(false);
    const state = useStore.getState();
    setAccountId(
      initialAgentLaunchAccountId(
        next,
        state.accounts,
        state.activeAccounts[next],
      ),
    );
  }, []);
  if (!visibleProviders.includes(provider)) {
    chooseProvider(resolveDefaultProvider(preferredProvider, availableProviders));
  }
  // Setup needs a terminal, so it starts off where the agent can open as Chat:
  // a backend runs it and its provider has Chat.
  const hostBackend = useHostBackend(hostId);
  const hostRunsBackend = hostBackend.runs;
  const opensAsChat = hostRunsBackend && supportsStructuredChat(provider);
  // A Host's backend starts its agents by its own Code Mode setting, not
  // this computer's (#2263): the dialog says which applies, and offers to
  // turn it on there when it is on here. Only where the app offers Code Mode
  // at all, as Settings does.
  const codeModeHere = useStore((state) =>
    providerLaunchFeaturesTurnedOn(provider, state).includes(CODE_MODE_FEATURE),
  );
  const codeModeOffered = useOfferedLaunchFeatures().some(
    (offered) => offered.provider === provider && offered.feature === CODE_MODE_FEATURE,
  );
  const hostCodeModeShown = hostId !== null && hostRunsBackend && codeModeOffered;
  const hostCodeMode = useBackendLaunchFeature(
    hostCodeModeShown ? hostBackend.profileId : undefined,
    provider,
    CODE_MODE_FEATURE,
  );
  const hostCodeModeLine = hostCodeModeShown
    ? hostLaunchFeatureLine(
        codeModeHere,
        // A Host whose backend can't be used has no setting to read.
        hostBackend.profileId ? hostCodeMode.state : "unreadable",
      )
    : null;
  const [runSetup, setRunSetup] = useState(!opensAsChat);
  const [ghState, setGhState] = useState<GhAuthState | null>(null);
  const [ghItems, setGhItems] = useState<GhWorkItem[]>([]);
  const [setupCommand, setSetupCommand] = useState<string | null>(null);

  useEffect(() => {
    setRunSetup(!opensAsChat);
  }, [hostId, provider, opensAsChat]);

  const hosts = useMemo(() => hostOptions(projects, sshHosts), [projects, sshHosts]);
  const hostProjects = useMemo(() => {
    const registered = projectsForHost(projects, hostId);
    if (hostId !== null || !defaultProject) return registered;
    const existing = projectAtPath(projects, defaultProject.path);
    return existing ? registered : [...registered, defaultProject];
  }, [projects, hostId, defaultProject]);
  const recents = useMemo(
    // 사용 시각을 따로 보관하지 않으므로 목록 순서를 최근 순의 근사로 쓴다.
    () => recentProjectChips(projects, hostId, {}, 4),
    [projects, hostId],
  );
  // On an SSH Host's backend a new agent starts on that backend's own
  // logins (#1432), observed while the dialog is open; elsewhere on this
  // computer's accounts, which a Host without a backend is given a copy of,
  // with what this computer's backend observed of each (#2658). Until a Host
  // has said which it is, nothing is offered.
  const onHostBackend =
    hostId !== null && (!hostBackend.known || hostRunsBackend);
  const logins = useBackendLogins(
    onHostBackend ? hostBackend.profileId : "local",
    provider,
    { open: true, observe: true },
  );
  const credentialAccounts = useMemo(
    () =>
      !providerSupportsAccountProfiles(provider)
        ? undefined
        : !onHostBackend
          ? appAccountChoices(provider, accounts, logins.registry).choices
          : logins.registry
            ? registryLoginChoices(provider, logins.registry).choices
            : [],
    [accounts, provider, onHostBackend, logins.registry],
  );
  // A deleted or provider-mismatched profile immediately falls back to the
  // explicit default. The store repeats authoritative validation at launch.
  // A login its backend found signed out is never preselected; a person may
  // still choose it.
  const offeredAccount = credentialAccounts?.find(
    (account) => account.id === selectedAccountId,
  );
  const accountId =
    offeredAccount &&
    (accountChosen || offeredAccount.reading?.signedIn !== false)
      ? offeredAccount.id
      : null;
  // The skipped account and the login used instead are shown in every mode.
  const accountSkipped = !!offeredAccount && accountId === null;
  const advancedOpen = advancedChoice ?? accountSkipped;
  const credentialOptions = useMemo(
    () =>
      credentialAccounts?.map((account) => ({
        value: account.id,
        label: accountChoiceLabel(account),
        ...(account.reading?.signedIn === false
          ? { trailing: t("agents.status.signedOut") }
          : {}),
      })),
    [credentialAccounts],
  );
  // This computer's account the launch takes along; none to a Host's backend.
  const selectedAccount = onHostBackend
    ? undefined
    : accounts.find(
        (account) => account.id === accountId && account.provider === provider,
      );
  const backendHostName = sshHosts.find((host) => host.id === hostId)?.name;
  // What the picker says of a Host backend's logins it could not offer.
  const hostLoginsNote =
    onHostBackend && hostBackend.profileId && backendHostName
      ? {
          host: backendHostName,
          failed: logins.failed,
          retry: logins.retry,
          empty: !!logins.registry && credentialAccounts?.length === 0,
          addLogin: backendAddLoginCommand(provider, hostBackend.profileId),
        }
      : undefined;

  // 호스트를 바꾸면 이전 호스트의 프로젝트가 선택으로 남으면 안 된다.
  useEffect(() => {
    setProject((current) =>
      hostProjects.find((candidate) => candidate.id === current?.id) ??
      // A folder shown before it was registered gets its ID when it is.
      (current && projectAtPath(hostProjects, current.path, current.sshHostId)) ??
      hostProjects[0] ??
      null,
    );
  }, [hostProjects]);

  // 호출부가 확보한 프로젝트를 고른다.
  //
  // 위 효과가 이미 hostProjects[0]을 넣어 둔 뒤에 목록이 갱신되므로, "현재 선택이
  // 유효하면 둔다"만으로는 이 선택이 절대 반영되지 않는다. 요청 일련번호마다 한
  // 번만 적용해 사용자가 그 뒤에 다른 걸 고르면 덮어쓰지 않게 한다. id가 아니라
  // 일련번호로 세는 이유: 같은 폴더를 다시 고르면 id가 그대로라 무시돼 버린다.
  //
  // 전체 projects에서 찾아 호스트까지 함께 옮긴다 — hostProjects 안에서만 찾으면
  // 원격 폴더를 골랐을 때 레일이 로컬에 남아 선택이 영영 반영되지 않는다.
  const appliedSelectionRef = useRef(-1);
  useEffect(() => {
    if (!selection || appliedSelectionRef.current === selection.seq) return;
    const match = projects.find((candidate) => candidate.id === selection.projectId);
    if (!match) return;
    appliedSelectionRef.current = selection.seq;
    setHostId(match.kind === "ssh" ? (match.sshHostId ?? null) : null);
    setProject(match);
  }, [selection, projects]);

  // Github 탭에 들어갈 때만 인증을 확인한다 — 다른 탭에서 gh를 부르면
  // 쓰지도 않을 조회로 다이얼로그 열기가 느려진다.
  useEffect(() => {
    if (tab !== "github" || ghState) return;
    let disposed = false;
    void ghAuthState().then((state) => {
      if (!disposed) setGhState(state);
    });
    return () => {
      disposed = true;
    };
  }, [tab, ghState]);

  // Github 탭 조회 — 번호/URL이면 단건, 아니면 검색.
  useEffect(() => {
    if (tab !== "github" || !project || ghState?.kind !== "ready") {
      setGhItems([]);
      return;
    }
    let disposed = false;
    const timer = setTimeout(() => {
      const ref = parseWorkItemRef(query);
      // 이슈와 PR을 함께 본다 — PR만 검색에서 빠지면 headRefName으로 그 PR
      // 브랜치를 이어받는 길이 번호를 정확히 아는 경우에만 열린다.
      const load = ref
        ? Promise.all([
            ghWorkItem(project.path, "issue", ref),
            ghWorkItem(project.path, "pr", ref),
          ]).then((found) => found.filter((item): item is GhWorkItem => item !== null))
        : Promise.all([
            ghWorkItems(project.path, "issue", query),
            ghWorkItems(project.path, "pr", query),
          ]).then(([issues, prs]) => [...prs, ...issues]);
      void load.then((items) => {
        if (!disposed) setGhItems(items);
      });
    }, 250);
    return () => {
      disposed = true;
      clearTimeout(timer);
    };
  }, [tab, project, query, ghState]);

  // 이 워크트리에서 실제로 돌 setup 명령. 없으면 스위치가 잠긴다.
  // The judgment itself (what to look at, what to pick) now lives in
  // setupRun's probeSetupCommand; only the local-vs-remote list function
  // choice and state wiring stay here.
  // 원격은 반드시 listRemoteDir로 가야 한다:
  // list_dir는 std::fs::read_dir라 이 머신을 본다. 원격 경로로 부르면 대개
  // 실패해 "돌릴 것 없음"이 되고, 하필 같은 경로가 로컬에도 있으면 로컬
  // 락파일을 보고 정한 명령을 원격에서 돌리게 된다.
  useEffect(() => {
    if (!project) {
      setSetupCommand(null);
      return;
    }
    const host =
      project.kind === "ssh"
        ? sshHosts.find((candidate) => candidate.id === project.sshHostId)
        : undefined;
    if (project.kind === "ssh" && !host) {
      setSetupCommand(null);
      return;
    }
    let disposed = false;
    const base = project.path.replace(/\/+$/, "");
    const list = (path: string) =>
      host ? listRemoteDir(host, path, true) : listDir(path, true);
    void probeSetupCommand(list, base).then((command) => {
      if (!disposed) setSetupCommand(command);
    });
    return () => {
      disposed = true;
    };
  }, [project, sshHosts]);

  /** Github 항목을 고르면 브랜치 이름으로 바꿔 검색창에 넣는다 — 사용자가
   *  무엇이 만들어질지 보고 고칠 수 있어야 한다. */
  const pickSuggestion = (value: string | GhWorkItem) => {
    setQuery(typeof value === "string" ? value : branchNameForWorkItem(value));
  };

  return {
    hosts,
    hostId,
    setHostId,
    hostProjects,
    project,
    setProject,
    recents,
    tab,
    setTab,
    query,
    setQuery,
    provider,
    setProvider: chooseProvider,
    accountId,
    setAccountId: chooseAccount,
    credentialOptions,
    selectedAccount,
    hostLoginsNote,
    /** The account the dialog would use was skipped as signed out. */
    accountSkipped,
    advancedOpen,
    setAdvancedOpen,
    worktreeRoot,
    setWorktreeRoot,
    permission,
    setPermission: choosePermission,
    /** What the dialog says of Code Mode on the chosen Host's backend. */
    hostCodeMode: hostCodeModeLine && {
      line: hostCodeModeLine,
      writing: hostCodeMode.writing,
      writeFailed: hostCodeMode.writeFailure !== undefined,
      turnOn: () => hostCodeMode.set(true),
    },
    /** The chosen Host has said whether a backend runs its agents. */
    hostBackendKnown: hostBackend.known,
    runSetup,
    setRunSetup,
    setupCommand,
    modeChoice: modeChoiceForTab(tab),
    ghItems,
    ghHint: ghHint(tab, ghState),
    pickSuggestion,
  };
}
