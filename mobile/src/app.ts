import { notificationPermission, sendLocalNotification } from "./notificationDelivery";
import { createPhoneAlerts } from "./phoneAlerts";
import { pushSyncNote, type PushSyncState } from "./pushNotifications";
import { createAlertTaps } from "./alertTaps";
import { syncAlertActions } from "./pushActivation";
import { conversationOf, loadLastConversation, type LastConversation, saveLastConversation, sameConversation, shownConversation } from "./lastConversation";
import { showRemoval } from "./workFailedStart";
import { projectWork, type WorkSearch, workItems } from "./workList";
import { createIncomingBanner } from "./incomingBanner";
import { countListBack } from "./listBack";
import type { SwipeAction } from "./swipeToList";
import { preserveHomeScroll } from "./homeScroll";
import {
  type RememberedListing,
  type ServerReport,
  emptyMessage,
  failures,
} from "./census";
import { createSessionCensus } from "./sessionCensus";
import { createNativeBack } from "./nativeBack";
import {
  type HubSessions,
  type UnifiedSource,
  allSessionRows,
  flattenRows,
  hubKnowing,
  mergeLayouts,
  notificationsMutedFor,
  type SessionSource,
  sessionOrigin,
  sourceOpenable,
} from "./allSessions";
import { renderHomeScreen } from "./censusView";
import { t } from "./i18n";
import { describeError, hubTerminalFailure, isCommandError } from "./commandError";
import {
  type AttachedSession,
  type HubLayout,
  type HubOfferPreview,
  type HubProbe,
  type HubProbeSession,
  type HubRow,
  type KeyRole,
  type PairingOutcome,
  type ScmWriteAction,
  type ServerRow,
  ipc,
} from "./ipc";
import { createHomeListing } from "./homeListing";
import {
  computerListItems, forgetQuestion, hubListing, hubTitle, reachOf, shownEndpoint, sortHubs, unreadHubs,
} from "./hubs";
import { newActionId } from "./actionId";
import { createNewAgentView, opensOnNew } from "./newAgentView";
import { NEW_CAPABILITY } from "./newAgent";
import type { PersonalTalk } from "./personalCommands";
import {
  accountHub,
  accountPress,
  refusalText,
  retryKeepsPress,
} from "./accountSwitch";
import { type AccountSheet, renderAccountSheet } from "./accountSwitchView";
import type { SessionAccountChoice } from "./sessionAccountWire";
import { type AgentSettingAction, agentSettingActions, agentSettingMenuItem, executeAgentSetting } from "./agentSettings";
import { type RemoveConfirmState, createAgentRemover, removeAgentMenuItem } from "./agentRemove";
import { describePairingError, pairedNotice } from "./pairingCopy";
import { forgetEverything } from "./phoneForget";
import {
  renderCodeEntry,
  renderConfirm,
  renderFirstRun,
  renderPaste,
  renderScan,
} from "./pairingScreens";
import { type ScanOutcome, type ScannerBridge, scanPairingCode } from "./scanner";
import {
  type DraftFieldError,
  type ServerDraft,
  confinementNote,
  draftToEntry,
  entryToDraft, serverLabelEdit,
  formatEndpoint,
  sortServers,
} from "./servers";
import { type RemoteSession, currentSession, sessionTitle } from "./sessions";
import { type StructuredTerminalSurface, mountStructuredTerminal } from "./structuredTerminal";
import { stagePastedImage } from "./terminalPaste";
import type { ApprovalGate } from "./approvalGate";
import { ownerGate } from "./ownerGate";
import { createHomeAsks } from "./homeAsks";
import { folderCards, showFolderQuestion } from "./homeFolderQuestion";
import {
  type BiometricBridge,
  type BiometryKind,
  confirmOwner,
  probeBiometry,
} from "./biometricLock";
import { keyTapFeedback } from "./haptics";
import {
  type NotificationPermission,
  createNotificationObserver,
} from "./notificationPolicy";
import { type SshHostForm, EMPTY_SSH_HOST_FORM, sshHostFields } from "./sshHostDraft";
import { renderSshHostAddScreen } from "./sshHostAddView";
import {
  type SessionPanel,
  closeTrayDrawer,
  lowerKeyboard,
  paintArmedKey,
  paintSessionState,
  renderConnectingHeader,
  renderFailedTerminal,
  renderSessionScreen,
  showTrackpadDirection,
  yieldTrayDrawer,
} from "./sessionScreen";
import type { AgentRuntimeState } from "./agentRuntimeState";
import { CHAT_TRANSCRIPT_LIMIT, defaultSessionView, hubChatOffers, offersServerChat, opensChatOnly, type SessionView } from "./chat";
import { serverChatChannel } from "./serverChatChannel";
import { FALLBACK_TEXT } from "./chatCopy";
import { queueKey, serverQueueKey } from "./chatQueue";
import { type ChatController, type ChatViewOptions, chatSession, createChatView } from "./chatView";
import { createChatOnlyScreens } from "./chatOnlyScreen";
import { publishTranscriptLift } from "./transcriptLift";
import {
  type SourceControlChanges,
  changesFromOutcome,
  renderSourceControl,
} from "./sourceControlView";
import { type FilePatch, patchFromOutcome, renderFileDiff } from "./fileDiffView";
import { renderCommitSheet } from "./scmSheets";
import * as commandHistory from "./commandHistory";
import { type KeyPress, pressKey } from "./terminalKeys";
import * as keyTray from "./keyTray";
import { renderKeyStripScreen } from "./keyStripView";
import { hubChatAnswers } from "./chatAnswers";
import { answerHomeApproval, type HomeAnswer, type HomeApprovalAnswers } from "./homeApprovalAnswer";
import { type NeedsYouCard, sessionLimitResetMs } from "./homeProjection";
import { createSharedSeenResults } from "./sharedReadMarks";
import { footComputers, hostDown, renderComputersSheet, sheetComputers } from "./computersSheetView";
import { renderAgentChatScreen } from "./agentChatView";
import { createTerminalPicture } from "./terminalPicture";
import { behindKey, conversationBehind, createDrawerSlide, createListingRedraw, createWorkspace, mountComposer, waitingElsewhere, wideWorkspace } from "./workDrawer";
import iconArrowUpRight from "./assets/icon-arrow-up-right.svg";
import iconRefreshCw from "./assets/icon-refresh-cw.svg";
import iconInfo from "./assets/icon-info.svg";
import { secretMenu } from "./secretCards";
import iconKey from "./assets/icon-key.svg";
import { type RowMenuItem, renderSessionRowMenu } from "./sessionRowMenu";
import {
  type AttachFailures,
  sessionInfoFacts,
  sessionInfoText,
  withAttachFailure,
  withoutAttachFailure,
} from "./sessionInfo";
import { renderSessionInfoSheet } from "./sessionInfoView";
import type { MenuAnchor } from "./sessionRowMenuPlacement";
import { element } from "./dom";
import { openExternal } from "./openExternal";
import { watchAppStore } from "./appStore";
import { savePhoneUpdateDismissal } from "./phoneUpdate";
import { languageName, renderSettingsScreen } from "./settingsView";
import { renderSettingsChoiceScreen } from "./settingsChoiceView";
import {
  renderComputerListScreen,
  renderHostDetailScreen,
  renderHostListScreen,
} from "./hostSettingsView";
import {
  EMPTY_HOST_KEYS_DRAFT,
  type HostKeysDraft,
  clearDraft,
  keysScreenModel,
  withDraft,
} from "./hostKeys";
import { renderHostKeysScreen } from "./hostKeysView";
import { renderConfirmDialog } from "./confirmDialog";
import { asNotice, type Notice, renderToast } from "./toast";
import { createKeyboardHeightRecorder } from "./keyboardHeight";
import { EMPTY_LEDGER, markEntrances, type MotionLedger } from "./enterMotion";
import {
  DEFAULT_SETTINGS_PREFERENCES,
  type SettingsPreferences,
  loadSettingsPreferences,
  resolveSettingsLanguage,
  saveSettingsPreferences,
} from "./settingsPreferences";

/**
 * 첫 화면은 서버 목록이 아니라 **모든 서버의 세션**이다.
 *
 * 페어링이 끝나면 노트북은 사라진다. 폰은 서버 목록을 들고 각 서버에 직접
 * 물어보고, 사용자가 찾는 것은 "어느 서버"가 아니라 "어제 남겨둔 그 에이전트"다.
 * 서버 화면은 설정으로 물러난다.
 */
/**
 * 소스 컨트롤 화면이 여는 시트 하나. Figma 3050:81250, 3048:81145.
 *
 * 화면이 아니라 소스 컨트롤 화면의 **필드**인 이유: 둘 다 그 화면 위에 그려지고,
 * 아래 목록이 계속 보이는 것이 시안의 요점이다 — 커밋 시트는 어떤 파일에 대한
 * 것인지 말하고, 확인은 무엇을 버리는지 말한다.
 */
type ScmSheet =
  | { kind: "commit"; message: string; error?: string }
  /** 되돌릴 수 없는 일 앞의 확인. 무엇을 되돌리는지 경로로 말한다. */
  | { kind: "discard"; paths: readonly string[]; error?: string };

/** One open row menu. See `State.rowMenu`. */
interface RowMenu {
  readonly rowKey: string;
  readonly anchor: MenuAnchor;
}

/** The info sheet a row menu opened. See `State.rowInfo`. */
interface RowInfo {
  readonly sessionId: string;
  /** The copy button has put the lines on the clipboard. */
  readonly copied?: true;
}

type Screen =
  // 홈이 첫 화면이다. 세션 전체 목록(`sessions`)은 홈에서 서버를 고르기 전
  // 단계가 아니라, 서버를 가로질러 훑고 싶을 때 가는 곳으로 남는다.
  | { kind: "home" }
  | { kind: "sessions" }
  /**
   * Choosing the strip's keys. Figma 3272:85021.
   *
   * Edits the live strip — there is no draft and no 저장, because the screen's
   * own preview is the strip. `added` is the key the last press put in, which
   * is what lets that chip pop in and the row scroll to it; `scrollTop` is
   * where the page stands, kept current by the screen's own scroll so a redraw
   * nobody asked for does not throw somebody back to where they last tapped.
   *
   * `confirm` is 기본값으로 재설정 waiting for an answer (Figma 3202:81879).
   */
  | {
      kind: "key-strip";
      returnTo: Screen;
      added?: string;
      scrollTop?: number;
      confirm?: true;
    }
  | {
      kind: "source-control";
      title: string;
      /**
       * Who to ask, and about what. Both sides resolve `sessionId` against
       * their own catalog, so it must be the id that catalog gave — one the
       * phone made up comes back as "그 세션을 찾지 못했습니다".
       *
       * A paired computer answers when one knows the session; otherwise the box
       * itself does, over the SSH connection this phone already holds. Which
       * one it is has nothing to do with which list the row came from.
       */
      hubId?: string;
      /**
       * 이 세션을 직접 아는 상자. `label` 은 사람에게 보여주기 위한 것이다 —
       * 짝을 안 지은 상자라고 말할 때 `host-GQqGGxKN` 을 내밀면 사용자는 어느
       * 기계인지 알 수 없고, 할 수 있는 일도 없다.
       */
      ask?: { serverId: string; workspaceId: string; label: string };
      sessionId: string;
      changes: SourceControlChanges;
      /**
       * 다음 커밋에 넣으려고 고른 파일들.
       *
       * 화면 상태다 — 커밋이 실제로 돌기 전에는 git 의 index 에 아무것도
       * 올라가지 않는다. 화면을 떠나면 선택이 사라지고 저장소는 그대로다.
       * 그게 요점이다: 폰이 반쯤 스테이징해 둔 index 는 누군가의 책상 위에서
       * 발견되는 놀라움이 된다.
       */
      selection?: ReadonlySet<string>;
      /** 지금 열려 있는 시트. 하나뿐이다. */
      sheet?: ScmSheet;
      /** 요청이 나가 있다. 두 번째를 시작할 수 있는 컨트롤은 죽는다. */
      busy?: boolean;
      returnTo: Screen;
    }
  /**
   * 파일 하나의 패치. 변경 목록의 줄을 누르면 열린다. Figma 3048:81027.
   *
   * 누구에게 물을지는 소스 컨트롤 화면에서 그대로 받는다 — 여기서 다시
   * 정하면 목록과 패치가 다른 컴퓨터에서 올 수 있고, 그 화면은 정상으로
   * 보인다.
   */
  | {
      kind: "file-diff";
      hubId?: string;
      ask?: { serverId: string; workspaceId: string; label: string };
      sessionId: string;
      /** 목록이 준 경로 그대로. 폰이 짓지 않는다. */
      path: string;
      /**
       * 이 파일에 아직 커밋되지 않은 변경이 있나.
       *
       * 목록이 말해 준 값을 그대로 들고 온다 — 여기서 다시 물으면 목록과 이
       * 화면이 서로 다른 순간을 말하게 되고, 버튼은 그 차이만큼 거짓말을 한다.
       */
      uncommitted?: boolean;
      /** 커밋의 파일 목록에서 왔으면 그 짧은 sha. */
      commit?: string;
      patch: FilePatch;
      returnTo: Screen;
    }
  | { kind: "new" }
  | { kind: "pair"; stage: PairStage; busy: boolean }
  | { kind: "settings"; reset?: "confirm" | "busy"; clearCommands?: "confirm" }
  /**
   * 설정 › 컴퓨터. `forget` is the 잊기 waiting for an answer, then running.
   * Not "hubs": `hub` below is one computer's own screen and differs by a letter.
   */
  | { kind: "computers"; forget?: { id: string; busy: boolean } }
  | {
      kind: "settings-choice";
      page: "language" | "notifications" | "font-size" | "scroll";
    }
  | { kind: "servers" }
  /**
   * A new or edited SSH host.
   *
   * `returnTo` because the form has two doors now: 설정 → 직접 추가, and the
   * home screen's 추가 sheet. Sending both back to 설정 drops somebody who came
   * from the session list onto a screen they never opened.
   */
  | {
      kind: "form";
      draft: ServerDraft;
      returnTo?: Screen;
      /** 호스트 제거 on a paired entry, asking and then running. */
      remove?: "confirm" | "busy";
    }
  /**
   * Adding an SSH host by hand. Figma 3177:82034.
   *
   * Its own screen rather than the `form` above, which edits a saved entry: the
   * two ask for different things. `form` still owns the host-key fingerprint,
   * because an entry that came from pairing has one and it can be read there;
   * this one has no such field at all, and the key is learned on save.
   */
  | {
      kind: "ssh-host-add";
      form: SshHostForm;
      saving?: boolean;
      failure?: { title: string; detail: string };
      returnTo?: Screen;
    }
  /**
   * 설정 › 호스트 › SSH 키. The public key is read back when the screen opens
   * and lands here; the pasted drafts live here too, so a redraw the host
   * check causes puts them back into the textareas.
   *
   * `returnTo` is where the host detail behind this screen goes back to: the
   * screen is reached from the detail (which has a `returnTo` of its own) and
   * from a device-key add, which started at home or in 설정. Back goes to the
   * detail, and the detail back to where the add began.
   */
  | {
      kind: "keys";
      serverId: string;
      publicKey?: string;
      publicKeyFailure?: string;
      copied?: boolean;
      drafts: HostKeysDraft;
      returnTo?: Screen;
    }
  | { kind: "terminal-failed"; source: SessionSource; session: RemoteSession; returnTo: Screen; detail: string }
  | {
      kind: "terminal";
      source: SessionSource;
      session: RemoteSession;
      attached: AttachedSession;
      returnTo: Screen;
      /** 왜 보기만 되는지. 쓰기가 거부된 뒤의 관찰 attach 에만 있다. */
      watchReason?: string;
      /**
       * Chat or Terminal, when the computer serves this session's
       * conversation (#361). Absent: the terminal only.
       */
      view?: SessionView;
    }
  /** A chat-owned agent (#562): its chat only. It has no terminal to attach. */
  | { kind: "agent-chat"; source: Extract<SessionSource, { kind: "hub" }>; session: RemoteSession; returnTo: Screen }
  /** A conversation with an agent that said something to the person (#2824). */
  | { kind: "talk"; talk: PersonalTalk; returnTo: Screen };

/**
 * Where the person came from, so cancelling gives their input back.
 *
 * A confirm screen reached from a pasted code has to return to that code, not
 * to an empty field: a fingerprint that did not match is a reason to look
 * again, not a reason to retype.
 */
type PairOrigin = { kind: "scan" } | { kind: "paste"; deviceLabel: string; payload: string };

type PairStage =
  /** The camera, with the mockup's overlay drawn over it. Figma 2865:76794. */
  | { kind: "scan"; notice?: string }
  /** The same path typed instead of scanned. Figma 2863:76554. */
  | { kind: "paste"; deviceLabel: string; payload: string; notice?: string }
  /**
   * The fingerprint, before anything connects. Figma 2865:77049.
   *
   * Holds the scanned string because this screen is the authorisation: the
   * connection happens on "연결" and nowhere earlier.
   */
  | {
      kind: "confirm";
      scanned: string;
      deviceLabel: string;
      offer: HubOfferPreview;
      origin: PairOrigin;
      notice?: Notice;
    }
  /**
   * v2: the QR is in hand and only the code is missing.
   *
   * It holds the scanned payload because reopening the camera to type a code
   * would point it at a screen that has already moved on. A v2 payload does not
   * expire, so holding it costs nothing — and without the code it is nothing.
   */
  | {
      kind: "code";
      payload: string;
      code: string;
      notice?: Notice;
      origin: PairOrigin;
    }
  | { kind: "done"; outcome: PairingOutcome };

interface State {
  screen: Screen;
  settings: SettingsPreferences;
  /**
   * 페어링한 컴퓨터. Rust가 붙는 데 성공한 뒤에 저장한 것이고, 앱을 켤 때
   * `hub_list`로 복원한다 — 이게 없으면 저장은 되는데 화면이 읽지 않아서
   * 사용자는 켤 때마다 다시 스캔한다.
   */
  hubs: HubRow[];
  /**
   * 폰이 기억하고 있는 묶음. 허브 id → 그 컴퓨터의 사이드바 모양.
   *
   * 노트북에 붙지 않고 읽는다. 노트북을 막 켜면 카탈로그는 오는데 묶음은 아직 안
   * 오고(화면이 뜨기 전이다), 그때 이것이 없으면 목록이 몇 초 동안 다른 축으로
   * 섰다가 제자리로 돌아간다.
   */
  hubLayouts: Record<string, HubLayout>;
  /**
   * 컴퓨터별로 마지막에 받은 세션 목록.
   *
   * "세션" 화면이 SSH 인구조사와 이것을 한 목록으로 합친다. 화면을 열 때마다 다시
   * 묻지 않는 이유는 인구조사와 같다 — 그 화면의 새로고침이 둘을 함께 갱신한다.
   */
  hubSessions: Record<string, HubSessions>;
  hubErrors: Record<string, string>;
  servers: ServerRow[];
  /** 홈과 세션 목록이 같은 인구조사를 쓴다 — 화면을 옮길 때마다 다시 묻지 않게. */
  reports?: ServerReport[];
  /**
   * What each SSH server last listed, kept across a census it fails.
   *
   * The mirror of `hubSessions` for the other transport, and it exists for the
   * same reason: a server that stops answering must leave its sessions on the
   * screen, dimmed, rather than deleting them. Deleted rows read as dead
   * agents. `census.rememberListings` owns the merge.
   */
  serverListings: Record<string, RememberedListing>;
  hostChecks: Record<string, { reachable: boolean; checkedAt: number }>;
  checkingHost?: string;
  /**
   * 세션을 시작하는 중인 서버.
   *
   * 화면이 아니라 앱의 상태다: 생성은 상자에 프로세스를 하나 띄우는 일이라,
   * 두 번 눌리면 유령 세션이 하나 더 남는다.
   */
  startingServer?: string;
  /** 조사가 도는 중. 화면이 아니라 앱의 상태다 — 홈과 목록이 같은 조사를 본다. */
  censusBusy: boolean;
  /** 이 폰에서 보낸 명령. 세션 화면의 "최근" 서랍이 읽는다. */
  commands: commandHistory.SentCommand[];
  /** 세션 화면에서 열려 있는 서랍. */
  panel: SessionPanel;
  /**
   * Ctrl 이 다음 키를 기다리는 중인가.
   *
   * 손가락은 Ctrl 을 누른 채 C 를 못 누른다. 그래서 한 번 걸어 두고 다음
   * 누름에만 붙는다 — 계속 켜 두면 마음을 바꿔 누른 평범한 키가 파괴적인
   * 것이 된다.
   */
  /** The modifier waiting for the next tray press, by id. */
  armed?: string;
  /** The tray this phone has saved. */
  tray: keyTray.KeyGroup;
  /**
   * The computers sheet is open over the list.
   *
   * Lives beside `banner` rather than inside `Screen` because the Work list's
   * foot that opens it is drawn over two screen kinds, and a sheet that belongs
   * to one of them would vanish on the other while its own button stayed.
   */
  computersSheet: boolean;
  /**
   * The menu a long press opened, over one session row. Figma 3356:85254.
   *
   * Identity and geometry, never a node: `render()` replaces the whole tree and
   * a census does that several times a minute, so the element the finger landed
   * on is gone long before the menu is next drawn. The key distinguishes
   * rows on different Hosts that share a session id.
   */
  rowMenu?: RowMenu;
  /**
   * The info sheet over one session row, opened from its menu (#227).
   *
   * A session id for the same reason as `rowMenu`: the sheet is drawn from the
   * current listing on every render, so its lines follow the census, and a row
   * that left the listing takes its sheet with it.
   */
  rowInfo?: RowInfo;
  failedStartKey?: string;
  /**
   * The account sheet over one session row (#287). Held by session id like
   * `rowInfo`, but it keeps its own title: the switch it sends may replace the
   * session, and its answer must still be readable afterwards.
   */
  accountSheet?: AccountSheet;
  removeConfirm?: RemoveConfirmState;
  /**
   * The last refused attach per session, as this phone saw it.
   *
   * In memory only. It is what the info sheet's last error line reads, and a
   * reason kept across launches would describe an attempt nobody remembers
   * making.
   */
  attachFailures: AttachFailures;
  /** Search over the Work list, while it is open. Presentation state. */
  workSearch?: WorkSearch;
  /** The conversation last open (`lastConversation.ts`): home stands over it, and the app opens on it. */
  lastConversation?: LastConversation;
  /**
   * The session this phone is attaching to right now.
   *
   * Every list that can open a session reads it, so the row that was tapped is
   * the thing that says the tap landed — one fact, one owner, four screens
   * projecting it.
   */
  opening?: string;
  /**
   * Which sensor this phone has, once the settings screen has asked. Unset
   * until then; the row draws as unavailable until the answer lands, so the
   * desktop shell and jsdom — where the plugin does not exist — never show a
   * switch that cannot work.
   */
  biometry?: BiometryKind;
  /**
   * What the system has decided about this app's notifications, as last read
   * from the plugin. Unset until the settings screen or a choice asks; the
   * row and the choice note say when it is missing. Sending never reads this —
   * it asks the plugin at the moment it sends.
   */
  notificationPermission?: NotificationPermission;
  pushSync?: PushSyncState;
  /**
   * Projection of the current terminal surface's failure, not a session
   * runtime fact. `connectionLost` marks a failure the app reconnects from by
   * itself (`reconnectLostTerminal`).
   */
  terminalUnavailable?: { attachmentId: string; detail: string; connectionLost: boolean; unconfirmed: boolean };
  /** Host runtime projection, replaced by each observation and scoped to its attachment. */
  terminalRuntime?: { attachmentId: string; runtime: AgentRuntimeState };
  /**
   * This phone's answers to home's Needs you approvals, by the attention id
   * each answers. In memory only: an answer belongs to the approval it names,
   * and a new approval comes with a new id.
   */
  homeApprovals: HomeApprovalAnswers;
  /** A failure, shown as a destructive toast until it is closed. */
  banner?: string | Notice;
  /** A plain report, shown as a neutral toast for the desktop's 2.5 seconds. */
  report?: string | Notice;
}

const DRAFT_ERROR_TEXT: Record<DraftFieldError["code"], string> = {
  empty: "",
  port_not_a_number: "포트는 숫자여야 합니다",
  port_out_of_range: "포트는 1–65535 범위여야 합니다",
  port_zero: "포트 0은 쓸 수 없습니다",
  fingerprint_shape: "지문은 SHA256:로 시작하는 값이어야 합니다",
};

const EMPTY_FIELD_TEXT: Record<Extract<DraftFieldError, { code: "empty" }>["field"], string> = {
  label: "이름을 입력하세요",
  host: "호스트를 입력하세요",
  username: "계정을 입력하세요",
};

function errorText(error: DraftFieldError): string {
  return error.code === "empty"
    ? t(EMPTY_FIELD_TEXT[error.field])
    : t(DRAFT_ERROR_TEXT[error.code]);
}

/**
 * 쓰기가 거부됐지만 보기로는 붙었을 때, 그 이유를 사람이 읽는 말로.
 *
 * 세션 화면의 읽기 전용 줄이 이 문장을 들고 간다. 위쪽 빨간 배너가 아닌 이유는
 * 세션이 **열렸기** 때문이다 — 열리지 않은 것처럼 읽히는 자리에 두면 잘 열린
 * 화면 위에 실패가 얹힌다. 그 줄은 이미 "입력 켜기" 버튼을 달고 있어서, 다음에
 * 할 일도 그 옆에 있다.
 *
 * 코드마다 그 다음 일이 다르다: 남이 잡고 있으면 입력 켜기가 언젠가 되고, 보기
 * 전용으로 짝지어졌으면 영원히 안 된다. 모르는 코드는 원문을 남긴다 — 지어낸
 * 설명보다 낫다.
 */
export function watchingBecause(refusal: string | undefined): string | undefined {
  if (refusal === undefined) return undefined;
  if (refusal.includes("hmux_controller_conflict")) {
    return t("읽기 전용 — 다른 곳에서 입력 중입니다");
  }
  if (refusal.includes("hmux_authorization_denied")) {
    return t("읽기 전용 — 이 연결은 보기 전용으로 짝지어졌습니다");
  }
  return t("읽기 전용 — {reason}", { reason: refusal });
}

/**
 * 카메라 플러그인은 필요할 때만 불러온다.
 *
 * 정적 import를 하지 않는 이유: 이 플러그인은 Android/iOS 전용이고, 데스크탑
 * 빌드와 jsdom 테스트에서는 존재하지 않는 명령을 가리킨다. 화면을 여는 것만으로
 * 그 모듈이 평가되면, 카메라를 쓰지도 않는 경로가 없는 것 때문에 무너진다.
 */
async function cameraBridge(): Promise<ScannerBridge> {
  const plugin = await import("@tauri-apps/plugin-barcode-scanner");
  return {
    checkPermissions: () => plugin.checkPermissions(),
    requestPermissions: () => plugin.requestPermissions(),
    scan: (options) =>
      plugin.scan({
        formats: options.formats as never,
        windowed: options.windowed,
      }),
    cancel: () => plugin.cancel(),
  };
}

/** The biometric plugin, loaded only when the screen needs it — same reason as `cameraBridge`. */
async function biometricBridge(): Promise<BiometricBridge> {
  const plugin = await import("@tauri-apps/plugin-biometric");
  return {
    checkStatus: () => plugin.checkStatus(),
    authenticate: (reason, options) => plugin.authenticate(reason, options),
  };
}

/**
 * Below this, the difference between the two viewports is something other than
 * a keyboard — a browser toolbar sliding, or rounding. Every software keyboard
 * on a phone is far taller.
 */
const KEYBOARD_MIN_HEIGHT = 120;
/** How long a plain report stays up: the desktop toast's own clock. */
const REPORT_MS = 2500;
/** The least time between two reconnects a lost connection starts on its own (`reconnectLostTerminal`). */
const AUTOMATIC_RECONNECT_SPACING_MS = 10_000;
/** What leaving a conversation or opening one writes, and the list doesn't show. */
const OFF_THE_LIST: ReadonlySet<string> = new Set<keyof State>(["screen", "panel", "armed", "terminalRuntime", "terminalUnavailable", "banner", "report"]);
/** The state home's list is read from (`homeListing`). */
const HOME_LISTING_KEYS = ["reports", "serverListings", "hubSessions", "hubLayouts"] as const satisfies readonly (keyof State)[];

/**
 * How much of the window the OS keyboard is covering, or 0 when it is down.
 *
 * # Why the keyboard is read from the viewport and not from focus
 *
 * Tapping the transcript raises the keyboard too — that field belongs to the
 * terminal, and it is the one somebody uses to answer an agent. Keying the
 * layout off our own input's focus left the message row standing in front of
 * the keys in exactly that case. The layout viewport does not shrink for the
 * keyboard on iOS and the visual one does, so the gap between them is the
 * keyboard, whoever put it there.
 *
 * One reader for two publishers: the viewport listener that raises the flag,
 * and the render that has to reserve room whether or not a keyboard event just
 * fired. Two would drift, and the number is what the terminal is sized from.
 */
function keyboardCoverage(): number {
  const viewport = window.visualViewport;
  if (!viewport) return 0;
  const covered = window.innerHeight - viewport.height;
  if ((viewport.scale ?? 1) > 1.01 || covered <= KEYBOARD_MIN_HEIGHT) return 0;
  return covered;
}

export function startApp(root: HTMLElement): () => void {
  let disposed = false;
  const nativeBack = createNativeBack();
  // What the keyboard covers, kept for the drawers that stand in for it.
  const keyboardHeight = createKeyboardHeightRecorder(document.documentElement);
  // What the last render showed, so the next knows what is new (#851).
  let motion: MotionLedger = EMPTY_LEDGER;
  const slide = createDrawerSlide<Screen>();
  const afterSlide = (navigate: SwipeAction) => slide.wrap(() => state.screen, navigate, () => setState({}));
  let state: State = {
    screen: { kind: "home" },
    settings: loadSettingsPreferences(),
    hubs: [],
    hubLayouts: {},
    hubSessions: {},
    hubErrors: {},
    servers: [],
    serverListings: {},
    hostChecks: {},
    censusBusy: false,
    commands: commandHistory.load(),
    panel: "none",
    tray: keyTray.load(),
    computersSheet: false,
    attachFailures: {},
    homeApprovals: {},
    lastConversation: loadLastConversation(),
  };
  let surface: StructuredTerminalSurface | undefined;
  const alerts = createPhoneAlerts({
    settings: () => state.settings,
    asked: (settings, permission) => setState({ settings, notificationPermission: permission }),
    changed: (pushSync) => {
      if (disposed) return;
      writeState({ pushSync });
      if (state.screen.kind === "settings-choice" && state.screen.page === "notifications") {
        const note = view.querySelector(".settings-choice__note");
        if (note) note.textContent = notificationNote();
      }
    },
  });
  function notificationNote(): string {
    return pushSyncNote(state.pushSync,
      state.settings.notifications === "off" ? "granted" : state.notificationPermission);
  }
  const syncPush = alerts.sync;
  const stopAppStore = watchAppStore(() => publishHome({}, true, homeVisible()));
  /**
   * Reconnects the terminal on screen whose connection was lost, exactly as
   * "Reconnect now" does, once the phone can reach the computer again: at
   * once when the loss lands with the app in front and online, otherwise when
   * the app returns to the foreground or the network comes back. A phone in
   * the background loses its SSH connection as a matter of course, and the
   * loss usually surfaces only after the app is back in front.
   *
   * One attempt per signal, never a loop: a failed attempt makes no new
   * attachment to lose, and leaves the button. A foreground or network event
   * is a fresh sign the way back may be open; a loss alone is not, so a
   * connection that drops again as soon as it is made is not redialled more
   * than once per `AUTOMATIC_RECONNECT_SPACING_MS`.
   */
  let lastAutomaticReconnectAt = Number.NEGATIVE_INFINITY;
  const reconnectLostTerminal = (signal?: Event) => {
    const screen = state.screen;
    const lost = state.terminalUnavailable;
    if (disposed || slide.from(screen) || screen.kind !== "terminal" || !lost?.connectionLost ||
      lost.attachmentId !== screen.attached.terminal.attachment_id ||
      state.opening === screen.session.session_id ||
      document.visibilityState !== "visible" || !navigator.onLine) return;
    const now = Date.now();
    if (signal === undefined && now - lastAutomaticReconnectAt < AUTOMATIC_RECONNECT_SPACING_MS) return;
    lastAutomaticReconnectAt = now;
    void openSession(screen.source, screen.session, screen.returnTo, "reconnect");
  };
  document.addEventListener("visibilitychange", reconnectLostTerminal);
  window.addEventListener("online", reconnectLostTerminal);
  // Phone-local input history, scoped to the attachment rather than its renders.
  // ponytail: this records typed attempts, not the provider's line editor state.
  let commandDraft = "";
  /** The Face ID gate on `surface`'s input; lives and dies with the attachment, like the surface. */
  let approvalGate: ApprovalGate | undefined;
  /** The same gate for home's Needs you cards, which name the approval they answer. */
  let homeApprovalGate: ApprovalGate | undefined;
  const homeGate = () => (homeApprovalGate ??= newApprovalGate());
  const say = (banner: string) => setState({ banner });
  // A key's accept and a folder's Trust ask for the owner every time, whatever the setting.
  const asks = createHomeAsks({
    changed: () => !disposed && setState({}),
    approvalGate: homeGate,
    owner: (words) => ownerGate({ enabled: () => true, bridge: biometricBridge, say, ...words }),
    report,
    readAgain: () => void (!disposed && readHubs({ fresh: true })),
  });
  /**
   * The node the transcript is drawn into, and which attach it belongs to.
   *
   * # Why the screen does not own this
   *
   * Every `setState` re-renders, and re-rendering used to dispose the surface
   * and build a fresh host: arming Ctrl, opening a drawer, or toggling the
   * arrow pad tore down the terminal and re-primed it from scratch. Reattaching
   * is not free and it is not invisible — the transcript blanks and rebuilds
   * under whoever is reading it.
   *
   * So the surface's life is tied to the *attachment*, not to a render. The
   * screen asks for this node and places it; nothing else creates or destroys
   * it. One authority, one state path.
   */
  let transcriptNode: HTMLElement | undefined;
  let transcriptAttachment: string | undefined;
  /**
   * The chat of the session on screen, and whose it is (`chatQueue.queueKey`).
   *
   * Tied to the session rather than the attachment: reconnecting the terminal
   * must not lose the draft or a prompt on its way. It goes when the screen no
   * longer holds that session.
   */
  let chat: ChatController | undefined;
  let chatKey: string | undefined;
  const openFromTalk = (source: UnifiedSource, intent?: "terminal") =>
    actionsOpenSession(source, intent, state.screen.kind === "talk" && !opensChatOnly(source.session) ? state.screen : undefined);
  const chatOnly = createChatOnlyScreens({ copyText, openLink: (url) => void openLink(url), holdBack: nativeBack.hold,
    place: (id) => home.reach().find((place) => place.id === id),
    write: async (id, agentId, target) => {
      const here = trackScreen("session"), talk = await home.openWith(id, agentId, target);
      if (!here()) return;
      if ("problem" in talk) return talk.problem;
      openTalk(talk);
    },
    resume: { trackScreen: () => trackScreen("session"), refresh: () => readHubs({ fresh: true }), leave: () => setState({ screen: { kind: "home" } }) },
    agent: (id, place) => home.agentWay(id, place, openFromTalk), talking: (hubId) => home.showTalk(hubId), approvalGate: homeGate,
    removeAgent: (target) => setState({ rowMenu: undefined, removeConfirm: target }),
    asks: { listing: () => home.current(), answers: () => state.homeApprovals, chatAnswers: () => home.chatAnswers(),
      open: openFromTalk, answer: answerHomeCard, answerChat: (card, id, answer) => home.answerChat(card, id, answer), retryTurn: (card) => home.retryTurn(card),
      switchAccount: ({ view: { row } }) => accountSwitch(row), modelOffer: (card) => home.modelOffer(card), faultChoices: () => home.faultChoices } });
  let transcriptScroll = { scrollTop: 0, scrollLeft: 0 };
  let sessionOpenGeneration = 0;
  let pendingHubAttach: number | undefined;
  /**
   * Which change request the source-control screen is waiting on.
   *
   * Two refreshes are two independent round trips, each able to take the full
   * 20-second deadline; without this, the slower one wins by arriving last.
   */
  let changesGeneration = 0;
  /**
   * Which patch request the file screen is waiting on.
   *
   * Its own counter, not the change list's: a person can open a file, go back,
   * and open another before the first answers, and sharing one counter would
   * make a refresh of the *list* silently discard a patch that is still coming.
   */
  let patchGeneration = 0;
  // Editing a field keeps the pending answer. Leaving the stage or
  // starting a new scan makes it stale, even if the person comes back.
  let screenGeneration = 0;
  function trackScreen(scope?: "session"): () => boolean {
    const generation = screenGeneration, from = state.screen, opened = sessionOpenGeneration;
    return () => !disposed && generation === screenGeneration && (!scope || (state.screen === from && opened === sessionOpenGeneration));
  }

  let hostRetryTimer: number | undefined;
  let connectionEpoch = 0;

  const view = element("div", "view");
  /** Which conversation home was last drawn over (`behindKey`). */
  let drawnBehind: string | undefined;
  const workspace = createWorkspace();
  const terminalPicture = createTerminalPicture();
  const listingRedraw = createListingRedraw(workspace.sliding,
    (scope) => { if (disposed) return; if (scope === "screen") setState({}); else publishHome({}, true, true); });
  root.replaceChildren(view);

  function setState(next: Partial<State>): void {
    if (disposed) return;
    writeState(next);
    preserveHomeScroll(view, render);
    sessionCensus.sync();
  }

  /** What home lists, and what this phone remembers of it (`homeListing.ts`). */
  const home = createHomeListing(() => state, (hubId) => {
    publishHome({}, true, homeVisible()); chatOnly.told(hubId); incoming.heard();
  }, { visible: () => homeVisible(), changed: () => { if (disposed) return; if (state.screen.kind === "talk" || state.screen.kind === "agent-chat") { publishHome({}, true, true); chatOnly.listed(); } else if (!listingRedraw.defer("screen")) setState({}); }, approvalGate: homeGate, readAgain: async () => { if (!disposed) await readHubs({ fresh: true }); } });
  const homeListing = home.current;
  const currentItems = () => workItems(projectWork(homeListing()).list);
  /** A message from another conversation, over the one open (`incomingBanner.ts`). */
  const incoming = createIncomingBanner({ root: view, items: currentItems,
    open: () => conversationOf(state.screen), over: () => (listBeside() ? undefined : shownConversation(state.screen)), openTalk: (talk) => openTalk(talk) });
  /** The results the person saw on their agent's screen, or dismissed: Has a result leaves them out, and their computer hears (#2056). */
  const seenResults = createSharedSeenResults(home.rows, home.heldAgent);

  /**
   * State without the redraw — for the one caller that must not redraw.
   *
   * A render replaces the whole tree, so it blurs whatever holds focus. That
   * is fine on every path somebody took deliberately, and wrong on the one
   * that runs *because* the keyboard came up: see `publishViewport`.
   */
  function writeState(next: Partial<State>): void {
    const prior = state.screen;
    // An empty change says something the list shows changed outside the state.
    const changed = Object.keys(next);
    if (workspace.sliding() && (!changed.length || changed.some((key) => !OFF_THE_LIST.has(key) && next[key as keyof State] !== state[key as keyof State])))
      listingRedraw.defer("list");
    if (next.screen && next.screen !== prior && pendingHubAttach === sessionOpenGeneration) void leaveTerminal();
    const nextStage = prior.kind === "pair" && next.screen?.kind === "pair" && next.screen.stage.kind !== prior.stage.kind;
    if (next.screen && (next.screen.kind !== prior.kind || nextStage)) {
      screenGeneration += 1;
      if (prior.kind === "pair" && prior.stage.kind === "scan") stopScan();
    }
    state = { ...state, ...next };
    // Every write of what home lists or of the screen passes here, with or without a redraw,
    // so this is where the phone notes which result the person sees.
    const listed = HOME_LISTING_KEYS.some((key) => key in next);
    if (listed) { home.landed(); chatOnly.listed(); seenResults.readMarks(); }
    if (listed || "screen" in next || "opening" in next) seenResults.look(state.screen, state.opening);
    if (!("screen" in next)) return;
    // Search and a failed start's sheet close with the list, and the conversation now open is the one the app opens on next time.
    if (!toList(state.screen)) state = { ...state, workSearch: undefined, ...(toList(prior) ? { failedStartKey: undefined } : {}) };
    const open = conversationOf(state.screen);
    if (open && !sameConversation(open, state.lastConversation)) {
      state = { ...state, lastConversation: open };
      saveLastConversation(open);
    }
  }

  const refreshWork = (failedStartHub?: string) => failedStartHub
    ? home.readTalks(failedStartHub) : readHubs({ fresh: true });
  const newAgent = createNewAgentView({
    storage: localStorage,
    computers: () => sortHubs(state.hubs).map((hub) => ({
      id: hub.id, label: hubTitle(hub), server: !!hub.account, reachable: !!state.hubSessions[hub.id]?.reachable && !state.hubErrors[hub.id],
      offered: state.hubSessions[hub.id]?.agentSpawn?.capabilities.includes(NEW_CAPABILITY) === true,
    })),
    refresh: refreshWork, browse: ipc.hubBrowseFolder, createFolder: ipc.hubCreateFolder,
    offer: ipc.hubAgentSpawnOffer, start: ipc.hubAgentSpawnStart, status: ipc.hubAgentSpawnStatus,
    opened: async (hubId, result) => {
      const from = state.screen;
      await readHubs({ fresh: true });
      const talk = await home.started(hubId, result);
      // A Work tap can leave New while the conversation is still committing.
      if (from.kind === "new" && state.screen === from) openTalk(talk);
    },
    moveToLead: async (hubId, agentId, note, target) => {
      const from = state.screen;
      const talk = await home.openWith(hubId, agentId, target);
      if ("problem" in talk) throw new Error(talk.problem.text);
      if (note && !chatOnly.putBack(hubId, talk.row.conversation, { text: note })) throw new Error("The lead draft could not be saved");
      if (from.kind === "new" && state.screen === from) openTalk(talk);
    },
    showQuestion: (hubId, operationId) => { newAgent.release(); setState({ screen: { kind: "home" } });
      void showFolderQuestion(hubId, operationId, { root: view, hubs: () => Object.values(state.hubSessions), read: () => readHubs({ fresh: true }), shown: () => !disposed && state.screen.kind === "home" }); },
    close: () => { newAgent.release(); setState({ screen: { kind: "home" } }); },
    changed: () => { if (state.screen.kind === "new") setState({}); }, back: nativeBack.bind,
  });

  /** A drawer that was asked for while the keyboard still held its space. */
  let pendingPanel: SessionPanel | undefined;

  /**
   * A drawer opens into the space the keyboard has left, not onto the keyboard.
   *
   * Opening it on the press instead puts the drawer on top of a keyboard that
   * is still retracting, so for those 250ms the drawer rides it down — it
   * reads as falling with the keyboard rather than opening (2026-09-03 user
   * report). The press already lowered the keyboard, so the open waits for the
   * space to actually be free. `publishViewport` is what says it is.
   */
  function openTrayPanel(panel: SessionPanel): void {
    const keyboardUp = document.documentElement.getAttribute("data-keyboard") === "on";
    if (panel !== "none" && keyboardUp) {
      // The opener takes the space: the keyboard goes down, and the drawer
      // moves in once the space is actually free.
      lowerKeyboard();
      pendingPanel = panel;
      return;
    }
    pendingPanel = undefined;
    setState({ panel });
  }

  /**
   * The last of a drawer, once the keyboard has finished arriving.
   *
   * The 1:1 yield in `yieldTrayDrawer` runs out when the keyboard has covered
   * the drawer. A drawer taller than the keyboard — a long history at its 45%
   * cap — would keep the remainder for good, and its button would stay lit
   * beside the keyboard's. The keyboard's animation is over by the time this
   * fires, so whatever is left goes then.
   */
  let handover: ReturnType<typeof setTimeout> | undefined;
  function finishHandoverSoon(): void {
    if (handover !== undefined || state.panel === "none") return;
    handover = setTimeout(() => {
      handover = undefined;
      if (state.panel === "none") return;
      if (document.documentElement.getAttribute("data-keyboard") !== "on") return;
      closeTrayDrawer(document);
      writeState({ panel: "none" });
    }, 320);
  }
  function cancelHandover(): void {
    if (handover === undefined) return;
    clearTimeout(handover);
    handover = undefined;
  }

  async function refresh(publish = setState): Promise<void> {
    const epoch = connectionEpoch;
    try {
      const listing = await ipc.listServers();
      if (epoch !== connectionEpoch) return;
      publish({ servers: sortServers(listing.servers), banner: undefined });
    } catch (error) {
      if (epoch !== connectionEpoch) return;
      publish({
        banner: t("서버 목록을 읽지 못했습니다: {message}", {
          message: describeError(error),
        }),
      });
    }
  }

  /**
   * 저장된 컴퓨터 목록을 읽어 온다.
   *
   * 실패해도 배너로 끝낸다. 저장소를 읽지 못한 것과 컴퓨터가 없는 것은 다른
   * 사실이고, 후자로 그리면 사용자는 페어링이 풀렸다고 읽고 책상으로 돌아간다.
   */
  async function refreshHubs(publish = setState): Promise<void> {
    const epoch = connectionEpoch;
    try {
      // 기억해 둔 묶음도 같이 읽는다. 실패하면 묶음 없이 간다 — 목록을 못 그리는
      // 것보다 다른 축으로라도 그리는 편이 낫고, 화면이 그 사실을 위에 적는다.
      const [hubs, hubLayouts] = await Promise.all([
        ipc.hubList(),
        ipc.hubLayouts().catch(() => state.hubLayouts),
      ]);
      if (epoch !== connectionEpoch) return;
      publish({ hubs, hubLayouts });
      syncPush();
      if (hubs.length > 0) void alerts.askOnce();
    } catch (error) {
      if (epoch !== connectionEpoch) return;
      publish({
        banner: t("저장된 컴퓨터를 읽지 못했습니다: {message}", {
          message: describeError(error),
        }),
      });
    }
  }

  /**
   * 방금 받은 묶음을 화면 쪽 기억에도 반영한다.
   *
   * Rust 가 이미 파일에 썼다. 여기서 한 번 더 두는 이유는 **다음 실행**이 아니라
   * **이번 실행**이다: 이 화면을 나갔다가 노트북이 꺼진 뒤 다시 들어오면, 파일은
   * 맞는데 화면 상태는 앱을 켤 때 읽은 옛 값이라 목록이 다른 축으로 선다.
   */
  function rememberLayout(
    hubId: string,
    probe: { layout: HubLayout | null },
  ): Record<string, HubLayout> {
    return probe.layout ? { ...state.hubLayouts, [hubId]: probe.layout } : state.hubLayouts;
  }

  /** 방금 받은 세션 목록을 "세션" 화면이 쓸 수 있게 둔다. */
  function rememberSessions(hub: HubRow, probe: HubProbe): Record<string, HubSessions> {
    return { ...state.hubSessions, [hub.id]: hubListing(hub, probe) };
  }

  const listBeside = () => wideWorkspace() && !!view.querySelector(".workspace__list");
  const homeVisible = () => (state.screen.kind === "home" || state.screen.kind === "sessions" || listBeside()) && !state.computersSheet &&
    !state.rowMenu && !state.rowInfo && !state.failedStartKey && !state.accountSheet && !state.removeConfirm && !state.workSearch && !state.opening &&
    document.visibilityState !== "hidden";
  /**
   * Put what home lists into the state and redraw the list where it shows. A
   * background update redraws the list only, keeping its scroll.
   */
  function publishHome(patch: Partial<State>, background: boolean, visible: boolean): void {
    const home = toList(state.screen);
    const full = home && (!background || !!state.failedStartKey);
    // A replaced row cannot deliver the rest of its touch sequence, and a list
    // in sight behind a sliding page would change under it.
    if ((full || visible || workspace.sliding()) && listingRedraw.defer(full ? "screen" : "list")) { writeState(patch); return; }
    if (full) { setState(patch); return; }
    writeState(patch);
    const backWaiting = home
      ? waitingElsewhere(projectWork(homeListing()).list, state.lastConversation) : listWaiting(state.screen.kind === "key-strip" ? state.screen.returnTo : state.screen);
    for (const back of view.querySelectorAll<HTMLElement>(".list-back")) countListBack(back, backWaiting);
    if (!visible) return;
    // A wide-window census updates only the list. Rebuilding the detail
    // would blur its keyboard field (including an in-progress composition).
    // Home whose conversation behind came or went with this listing (they arrive
    // after the launch) is drawn whole: the part behind is inert, so no field is lost.
    const sidebar = view.querySelector<HTMLElement>(".workspace__list");
    if (sidebar && !(home && behindKey(state.lastConversation, behind()) !== drawnBehind)) {
      preserveHomeScroll(sidebar, () => sidebar.replaceChildren(renderCensus()));
      bindHomeRefresh();
    } else preserveHomeScroll(view, render);
  }
  const sessionCensus = createSessionCensus({
    root,
    current: () => state,
    epoch: () => connectionEpoch,
    home: () => homeVisible() || ((state.screen.kind === "agent-chat" || state.screen.kind === "talk") && chatOnly.needsListing()),
    detached: () => dispose(),
    publish: publishHome,
    reconcile: async (publish) => { await Promise.all([refreshHubs(publish), refresh(publish)]); },
  });
  const census = sessionCensus.refresh;
  const readHubs = sessionCensus.hubs;

  /** 화면을 떠날 때 반드시 붙잡고 있던 SSH 세션을 놓는다. */
  async function leaveTerminal(attachmentId?: string): Promise<void> {
    sessionOpenGeneration += 1;
    writeState({ opening: undefined });
    try {
      await ipc.detachSession(attachmentId);
    } catch (error) {
      // 이미 끊긴 경우가 대부분이므로 화면을 막지 않는다.
      console.warn("detach failed", error);
    }
  }

  /** Home controls are also reachable beside a terminal in a wide window. */
  async function leaveForHomeAction(action: () => void): Promise<void> {
    const attachmentId = liveAttachment(state.screen);
    if (!attachmentId) { action(); return; }
    const from = state.screen;
    const detached = leaveTerminal(pendingHubAttach === sessionOpenGeneration ? undefined : attachmentId);
    const generation = sessionOpenGeneration;
    await detached;
    // A newer selection keeps this screen until its attach resolves. Screen
    // identity alone cannot protect that pending selection from a late leave.
    if (!disposed && state.screen === from && sessionOpenGeneration === generation) action();
  }

  /**
   * The attach whose transcript must stay alive under this screen, if any.
   *
   * Screens with a return path cover the session rather than replacing it.
   * Keep its one record consumer and replica alive, including through Git diffs.
   */
  function selectedTerminal(screen: Screen): Extract<Screen, { kind: "terminal" }> | undefined {
    if (screen.kind === "terminal") return screen;
    return "returnTo" in screen && screen.returnTo
      ? selectedTerminal(screen.returnTo) : undefined;
  }

  function liveAttachment(screen: Screen): string | undefined {
    return selectedTerminal(screen)?.attached.terminal.attachment_id;
  }

  function render(): void {
    // Drawn as the slide began, with nothing new to show since.
    const listStands = workspace.sliding() && !listingRedraw.pending();
    listingRedraw.drawn();
    nativeBack.begin();
    // Disposed only when the screen being drawn no longer holds the attach the
    // surface belongs to. A re-render of the same session keeps it.
    const keeping =
      transcriptAttachment !== undefined && liveAttachment(state.screen) === transcriptAttachment;
    const home = toList(state.screen);
    const under = home ? behind() : undefined;
    const chatScreen = selectedTerminal(state.screen);
    // Detach on Back as usual, but keep the matching chat's composer and reading position.
    if (chat && chatKeyOf(chatScreen ?? under?.terminal) !== chatKey) {
      chat.dispose();
      chat = undefined;
      chatKey = undefined;
    }
    if (!keeping) {
      const kept = home && slide.active();
      if (surface) terminalPicture.left(kept);
      surface?.dispose(kept);
      surface = undefined;
      approvalGate?.reset();
      approvalGate = undefined;
      // The runtime it reported belonged to that attachment.
      chat?.observe(undefined);
      transcriptNode = undefined;
      transcriptAttachment = undefined;
      writeState({ terminalRuntime: undefined });
      transcriptScroll = { scrollTop: 0, scrollLeft: 0 };
      commandDraft = "";
    }
    // Read before the tree goes: `replaceChildren` detaches the transcript, and
    // a detached node's scroll position is gone. Put back after it is in the
    // new tree, below.
    if (keeping && transcriptNode?.isConnected) transcriptScroll = { scrollTop: transcriptNode.scrollTop, scrollLeft: transcriptNode.scrollLeft };
    const keptScroll = transcriptScroll;
    // Both columns exist at every width. Only CSS changes their visibility and
    // geometry, so fold/rotation/resize never replaces the terminal or its IME.
    const hasWorkspace = (state.hubs.length > 0 || state.servers.length > 0) &&
      ["home", "sessions", "terminal", "terminal-failed", "agent-chat", "talk", "source-control", "file-diff"].includes(state.screen.kind);
    if (!hasWorkspace && !keeping) terminalPicture.left(false);
    for (const child of [...view.children]) if (!hasWorkspace || child !== workspace.node) child.remove();

    // The camera only shows through a webview with nothing painted on it, so
    // the attribute that strips every app surface is set here — the one place
    // that already knows which screen is up. Setting it beside the `scan()`
    // call instead would leave it on any path that leaves the screen without
    // going through the outcome switch.
    const scanning =
      state.screen.kind === "pair" &&
      state.screen.stage.kind === "scan" &&
      !state.screen.stage.notice;
    if (scanning) {
      document.documentElement.setAttribute("data-scan", "on");
    } else {
      document.documentElement.removeAttribute("data-scan");
    }

    // The session screen is the one screen that must not scroll: it is sized to
    // the visible viewport, and a document taller than that is what iOS drags
    // up and down under a finger. Set here for the same reason as `data-scan` —
    // this is the one place that knows which screen is up.
    if (["terminal", "terminal-failed", "agent-chat", "talk"].includes(state.screen.kind)) {
      document.documentElement.setAttribute("data-screen", "session");
    } else {
      document.documentElement.removeAttribute("data-screen");
    }
    // `<html lang>` follows the language the copy is drawn in; index.html's
    // `lang="en"` is only the pre-render default.
    document.documentElement.lang = resolveSettingsLanguage(state.settings.language);

    // Notices float over the column rather than sitting in it, so the row
    // somebody pressed stays under the finger still on it (`toast.ts`).
    for (const [key, tone] of [["banner", "destructive"], ["report", "neutral"]] as const) {
      const notice = state[key];
      if (!notice) continue;
      view.insertBefore(
        renderToast({ tone, ...asNotice(notice) }, { dismiss: () => setState({ [key]: undefined }) }),
        workspace.node.isConnected ? workspace.node : null,
      );
    }

    // The screen a swipe leaves stays under it until its navigation is done.
    const held = slide.from(state.screen) && !home;
    const showScreen = (...screens: HTMLElement[]) => { if (hasWorkspace) workspace.showScreen(screens, held); else view.append(...screens); };
    let opens: SwipeAction | undefined;
    let swipe: Omit<Parameters<typeof workspace.swipe>[0], "open" | "close"> = {};
    // A conversation behind its terminal or the Work drawer keeps its place without reading.
    const covered = (state.screen.kind === "terminal-failed" ? state.screen : chatScreen)?.returnTo;
    let chatBehind: Extract<Screen, { kind: "agent-chat" | "talk" }> | undefined = covered?.kind === "talk" ? covered : undefined;
    if (hasWorkspace) {
      drawnBehind = behindKey(state.lastConversation, under);
      const connecting = home && slide.from(state.screen) && under?.terminal?.session.session_id === state.opening && state.opening !== undefined;
      const cancel = () => { slide.clear(); if (pendingHubAttach === sessionOpenGeneration) void leaveTerminal(); else sessionOpenGeneration += 1; setState({ opening: undefined }); };
      let page: HTMLElement | undefined;
      if (under) {
        const waiting = waitingElsewhere(projectWork(homeListing()).list, state.lastConversation);
        const model = { title: under.title, machine: connecting ? t("연결 중…") : under.machine, waiting };
        const back = connecting ? nativeBack.bind(cancel) : () => {};
        const drawChat = (container: HTMLElement) => mountComposer(container, chat, connecting);
        chatBehind = !connecting && under.chat ? { ...under.chat, returnTo: { kind: "home" } } : undefined;
        page = chatBehind ? chatOnly.render(chatBehind, () => {}, waiting)
          : under.terminal && terminalPicture.of(terminalKey(under.terminal), connecting ? renderConnectingHeader({ session: under.terminal.session, machineLabel: under.machine, waiting }, back) : undefined);
        const pictured = page?.querySelector<HTMLElement>(".session__chat");
        if (!chatBehind && pictured) drawChat(pictured);
        page ??= renderAgentChatScreen(model, { back, chat: drawChat });
        page.classList.toggle("session--connecting", connecting);
      }
      if (!listStands) workspace.sidebar.replaceChildren(renderCensus());
      if (connecting && page) { showScreen(page); opens = cancel; }
      else if (home) workspace.showList(under, page);
      workspace.sidebar.inert = state.screen.kind === "source-control" && (state.screen.sheet !== undefined || state.screen.busy === true);
      if (!workspace.node.isConnected) view.append(workspace.node);
    }

    switch (state.screen.kind) {
      case "home":
      case "sessions": {
        if (!hasWorkspace) view.append(renderCensus());
        break;
      }
      case "source-control": {
        const changes = renderSourceControlScreen(state.screen);
        // 시트는 화면 **위에** 그려진다. 아래 목록이 계속 보이는 것이 시안의
        // 요점이다 — 커밋 시트는 어떤 파일에 대한 것인지 말한다.
        const sheet = renderScmSheet(state.screen);
        showScreen(changes, ...(sheet ? [sheet] : []));
        break;
      }
      case "file-diff":
        showScreen(renderFileDiffScreen(state.screen));
        break;
      case "key-strip": {
        // The screen covers the session rather than replacing it: opened from
        // the keys drawer, the transcript under it is still attached, and
        // tearing it down to edit a strip would lose the session's scrollback.
        const strip = state.screen;
        const under = strip.returnTo;
        if (under.kind === "terminal") view.append(renderTerminal(under));
        view.append(renderKeyStrip(strip));
        if (strip.confirm) {
          view.append(
            renderConfirmDialog(
              {
                title: t("기본값으로 재설정할까요?"),
                description: t("직접 고른 키는 사라지고 기본 스트립이 돌아옵니다."),
                confirmLabel: t("재설정"),
              },
              {
                // Both read the screen fresh rather than the one closed over
                // at draw time, for the same reason `edit` does: `remember`
                // keeps writing the scroll position into it.
                cancel: nativeBack.bind(() => closeKeyStripConfirm()),
                confirm: () => {
                  keyTray.save(keyTray.DEFAULT_GROUP);
                  closeKeyStripConfirm({ tray: keyTray.DEFAULT_GROUP });
                },
              },
            ),
          );
        }
        // The pop-in belongs to the press that caused *this* draw. Spent here,
        // without a redraw, so a later one nobody asked for — a census
        // answering, a host check landing — does not play it a second time.
        if (strip.added !== undefined) writeState({ screen: { ...strip, added: undefined } });
        break;
      }
      case "new":
        view.append(newAgent.render());
        break;
      case "pair":
        view.append(renderPair(state.screen));
        break;
      case "settings":
        view.append(renderSettings());
        probeBiometryOnce();
        probeNotificationPermission();
        if (state.screen.reset) {
          view.append(
            renderConfirmDialog(
              {
                title: t("기기를 초기화할까요?"),
                description: t(
                  "호스트 {count}개, 기기 키, 명령 기록과 설정이 삭제됩니다. 되돌릴 수 없습니다.",
                  { count: state.hubs.length + state.servers.length },
                ),
                confirmLabel: t("초기화"),
                busy: state.screen.reset === "busy",
              },
              {
                cancel: nativeBack.bind(() => {
                  setState({ screen: { kind: "settings" } });
                  queueMicrotask(() => settingsRow("reset")?.focus());
                }, state.screen.reset === "busy"),
                confirm: () => void resetDevice(),
              },
            ),
          );
        }
        if (state.screen.clearCommands) {
          const back = () => {
            setState({ screen: { kind: "settings" } });
            queueMicrotask(() => settingsRow("clear-commands")?.focus());
          };
          view.append(
            renderConfirmDialog(
              {
                title: t("최근 명령을 지울까요?"),
                description: t("이 폰에서 보낸 명령 {count}개가 삭제됩니다. 세션에는 영향이 없습니다.", {
                  count: state.commands.length,
                }),
                confirmLabel: t("지우기"),
              },
              {
                cancel: nativeBack.bind(back),
                confirm: () => {
                  commandHistory.clear();
                  writeState({ commands: [] });
                  back();
                },
              },
            ),
          );
        }
        break;
      case "settings-choice":
        view.append(renderSettingsChoice(state.screen.page));
        break;
      case "servers":
        view.append(renderServers());
        break;
      case "form": {
        const form = state.screen;
        view.append(renderForm(form.draft, form.returnTo));
        if (form.remove) {
          view.append(
            renderConfirmDialog(
              {
                title: t("호스트를 제거할까요?"),
                description: t(
                  "노트북이 넣은 키가 함께 지워집니다. 다시 페어링하기 전에는 되돌릴 수 없습니다.",
                ),
                confirmLabel: t("제거"),
                busy: form.remove === "busy",
              },
              {
                cancel: nativeBack.bind(() => {
                  setState({ screen: { ...form, remove: undefined } });
                  queueMicrotask(() =>
                    view.querySelector<HTMLButtonElement>(".host-settings__remove")?.focus(),
                  );
                }, form.remove === "busy"),
                confirm: () => void removeHost(form.draft),
              },
            ),
          );
        }
        break;
      }
      case "ssh-host-add":
        view.append(renderSshHostAdd(state.screen));
        break;
      case "keys": {
        const keys = state.screen;
        const server = state.servers.find((candidate) => candidate.id === keys.serverId);
        if (!server) {
          // The host went away under the screen (a listing without it landed).
          view.append(renderServers());
          queueMicrotask(() => {
            if (state.screen.kind === "keys") setState({ screen: { kind: "servers" } });
          });
          break;
        }
        view.append(
          renderHostKeysScreen(keysScreenModel(server, keys), {
            back: nativeBack.bind(() => openHostDetail(keys.serverId, keys.returnTo)),
            copyPublicKey: () => void copyPublicKey(keys.serverId),
            // Drawn, unlike a keystroke: the picked key has to land in the
            // textarea and arm 키 저장, or the pick did nothing anybody can see.
            pickFile: (role) =>
              void pickPrivateKey().then((picked) => {
                if (!picked) return;
                if (state.screen.kind !== "keys" || state.screen.serverId !== keys.serverId) return;
                setState({
                  screen: {
                    ...state.screen,
                    drafts: withDraft(state.screen.drafts, role, picked.privateKeyPem),
                  },
                });
              }),
            editDraft: (role, text) => editKeysDraft(keys.serverId, role, text),
            save: (role) => void saveHostKey(keys.serverId, role),
          }),
        );
        break;
      }
      case "computers": {
        const computers = state.screen;
        view.append(
          renderComputerListScreen(
            { computers: computerListItems(state.hubs, state.hubErrors) },
            {
              back: nativeBack.bind(() => setState({ screen: { kind: "settings" } })),
              forget: (id) => setState({ screen: { kind: "computers", forget: { id, busy: false } } }),
              pair: () => void startScan(),
            },
          ),
        );
        if (computers.forget) {
          const question = forgetQuestion(state.hubs.find((hub) => hub.id === computers.forget?.id));
          view.append(
            renderConfirmDialog(
              {
                title: t(question.title),
                description: t(question.description, question.values),
                confirmLabel: t("잊기"),
                busy: computers.forget.busy,
              },
              {
                cancel: nativeBack.bind(() => {
                  const id = computers.forget?.id ?? "";
                  setState({ screen: { kind: "computers" } });
                  // Back to the 잊기 that opened the dialog, not the first in the list.
                  queueMicrotask(() =>
                    view
                      .querySelector<HTMLButtonElement>(
                        `.host-settings__forget[data-id="${CSS.escape(id)}"]`,
                      )
                      ?.focus(),
                  );
                }, computers.forget.busy),
                confirm: () => void forgetHub(computers.forget?.id ?? ""),
              },
            ),
          );
        }
        break;
      }
      case "terminal-failed": {
        const { source, session, returnTo, detail: unavailable } = state.screen;
        const back = nativeBack.bind(() => setState({ screen: returnTo }));
        const retry = () => void openSession(source, session, returnTo, "reconnect");
        const model = { session, machineLabel: source.label, unavailable, opening: state.opening, waiting: listWaiting(state.screen) };
        showScreen(renderFailedTerminal(model, back, retry));
        opens = swipeToList(returnTo, back);
        break;
      }
      case "terminal": {
        const { returnTo } = state.screen, page = renderTerminal(state.screen);
        showScreen(page);
        terminalPicture.drawn(terminalKey(state.screen), page);
        opens = swipeToList(returnTo, terminalBack(returnTo));
        swipe = { available: () => state.panel === "none" };
        break;
      }
      case "agent-chat":
      case "talk": {
        const screen = state.screen, back = nativeBack.bind(() => setState({ screen: screen.returnTo }));
        showScreen(chatOnly.render(screen, back, listWaiting(screen)));
        opens = swipeToList(screen.returnTo, back);
        swipe = { lock: () => chatOnly.sync(screen, false), restore: () => chatOnly.sync(screen) };
        break;
      }
    }
    workspace.swipe({
      open: opens,
      close: under && !opens ? afterSlide(under.open) : undefined,
      available: home ? () => !state.opening || opens !== undefined : swipe.available,
      lock: () => {
        // Drawn while it is still out of sight, so nothing in it changes as the page lands.
        if (opens) {
          preserveHomeScroll(workspace.sidebar, () => workspace.sidebar.replaceChildren(renderCensus()));
          listingRedraw.drawn();
        }
        swipe.lock?.();
      },
      restore: () => {
        swipe.restore?.();
        listingRedraw.restore();
      },
    });
    // Asks for the conversation only while somebody can see it; a prompt it
    // holds is delivered whichever tab is up.
    chat?.setVisible(state.screen.kind === "terminal" && state.screen.view === "chat");
    const chatShown = state.screen.kind === "agent-chat" || state.screen.kind === "talk" ? state.screen : undefined;
    chatOnly.sync(chatShown ?? chatBehind, chatBehind === undefined);

    if (state.screen.kind === "terminal" && state.panel !== "none") {
      nativeBack.bind(() => openTrayPanel("none"));
    }
    if (hasWorkspace) {
      if (state.computersSheet) view.append(computersSheet());
      if (state.rowMenu) {
        const menu = rowMenu(state.rowMenu);
        if (menu) view.append(menu);
      }
      if (state.rowInfo) {
        const sheet = rowInfoSheet(state.rowInfo);
        if (sheet) view.append(sheet);
      }
      if (state.accountSheet) {
        const sheet = accountSheetView(state.accountSheet);
        if (sheet) view.append(sheet);
      }
    }
    if (state.removeConfirm || state.failedStartKey) {
      showRemoval(view, state, setState, nativeBack.bind, remover,
        () => currentItems().find((row) => row.key === state.failedStartKey)?.failedStart);
    }
    if (state.workSearch && (state.screen.kind === "home" || state.screen.kind === "sessions"))
      nativeBack.bind(() => setState({ workSearch: undefined }));
    nativeBack.commit();

    // Only the destination render consumes the slide, even if the source redraws first.
    motion = markEntrances(view, state.screen.kind, slide.active() ? { ...motion, screen: undefined } : motion);
    slide.consume(state.screen);

    // The home list can be pulled to ask again. Bound here rather than inside
    // the view because it is a gesture on a node the view does not own after it
    // returns, and every render builds a fresh one — so there is nothing to
    // unbind and nothing that outlives its element.
    bindHomeRefresh();

    // A drawer opens and closes through a render, so this is where the
    // transcript learns what is standing on it. Before the fit below,
    // deliberately: the fit is what scrolls the newest line clear of it.
    publishTranscriptLift(document.documentElement, {
      tray: view.querySelector(".tray"),
      drawer: view.querySelector(".tray__panel"),
      stage: view.querySelector(".session__stage"),
    });

    // `replaceChildren` took the kept node out of the document and put it back
    // inside a new tree. Its box is only final once that tree is laid out, and
    // both surfaces measure their grid from it.
    //
    // Taking a node out of the document also discards where it was scrolled to,
    // and nothing announces that — no `scroll` event fires, so the surface goes
    // on believing whatever it last saw. Every render did this; it only started
    // to matter once a drawer opening became a scroll rather than a resize,
    // because then a render is how a drawer opens. Put back before the fit, so
    // the fit can still take somebody at the bottom back to the bottom.
    incoming.place();
    if (keeping) {
      queueMicrotask(() => {
        if (!transcriptNode?.isConnected) return;
        Object.assign(transcriptNode, keptScroll);
        surface?.fit();
      });
    }
  }

  function bindHomeRefresh(): void {
    home.bind(view, () => {
      if (!state.censusBusy) void census();
    });
  }

  // ---------------------------------------------------------------- 세션 전체

  /**
   * The branch the laptop last said this session sits on.
   *
   * One reader, because two would drift: the session header and the source
   * control screen must never disagree about which branch is open.
   */
  function currentBranch(sessionId: string): string | undefined {
    return allSessionRows(homeListing()).find((row) => row.sessionId === sessionId)?.branch;
  }

  /** The live git read wins over the catalog's creation-time branch snapshot. */
  function sourceControlBranch(
    screenState: Extract<Screen, { kind: "source-control" }>,
  ): string | undefined {
    if (screenState.changes.kind !== "loading" && screenState.changes.branch) {
      return screenState.changes.branch;
    }
    return currentBranch(screenState.sessionId);
  }

  /**
   * Where a session sits in the laptop's sidebar — desktop, then project.
   *
   * The header's trail in 3017:81400 and its siblings. Read from the placement
   * the laptop published rather than assembled here: the sidebar is its screen,
   * and a second opinion about which desktop a session is on would drift the
   * first time somebody moved one. Empty when nothing placed it, and the header
   * then says what the phone does know instead.
   */
  function sessionTrail(sessionId: string): readonly string[] {
    const seat = mergeLayouts(state.hubLayouts).placements[sessionId];
    if (seat === undefined) return [];
    return [seat.desktop, seat.project].filter((segment) => segment.trim() !== "");
  }

  /**
   * Ask the laptop what this session changed, and put the answer on the screen
   * that asked.
   *
   * The result is written back only if that same screen is still open. Someone
   * who left mid-request would otherwise be thrown back to source control by an
   * answer they are no longer waiting for.
   */
  async function loadChanges(
    screenState: Extract<Screen, { kind: "source-control" }>,
  ): Promise<void> {
    const { hubId, sessionId } = screenState;
    // 두 번 새로고침하면 두 요청이 동시에 떠 있고, 각각은 왕복 마감(20초)까지
    // 걸릴 수 있다. 도착 순서로 쓰면 늦게 뜬 첫 요청이 새 목록을 덮는다.
    const generation = ++changesGeneration;
    const settle = (changes: SourceControlChanges): void => {
      const open = state.screen;
      if (generation !== changesGeneration) return;
      if (open.kind !== "source-control" || open.sessionId !== sessionId) return;
      setState({ screen: { ...open, changes } });
    };
    // 물어볼 상자는 줄이 알려 준 값을 쓴다. 조사 목록을 다시 뒤지지 않는 이유는
    // `openSourceControl` 에 있다 — 그 값은 줄을 만들 때 확정됐고, 목록은 낡을
    // 수 있어서 뒤지면 오히려 맞는 상자를 틀린 것으로 덮는다.
    const { ask } = screenState;
    if (hubId === undefined && ask === undefined) {
      // 어느 경로로도 이 세션에 닿을 수 없다. 목록에 있는데 여기 오는 경우는,
      // 그 줄을 만든 조회가 지금은 안 닿는다는 뜻이다.
      settle({
        kind: "failed",
        detail: t("이 세션에 닿을 수 있는 경로가 없습니다"),
      });
      return;
    }
    try {
      // 짝지은 컴퓨터가 먼저다. 이미 켜져 있고, SSH 왕복 하나를 아낀다. 이
      // 화면이 묻는 것은 변경 목록 하나뿐이다 — 커밋 탭과 브랜치 시트가 같이
      // 사라졌다(2026-09-04).
      let outcome =
        hubId === undefined
          ? await ipc.sshGitStatus(ask!.serverId, sessionId, ask!.workspaceId, "changes")
          : await ipc.hubGitStatus(hubId, sessionId, "changes");
      // 노트북이 "그 세션은 다른 컴퓨터에서 돈다" 고 답하면 그건 막다른 길이
      // 아니다 — 폰은 그 컴퓨터에도 닿는다. 어느 쪽이 읽을 수 있는지는 미리
      // 알 수 없고, 물어본 쪽이 알려 준다.
      if (outcome.code === "session_elsewhere") {
        if (ask === undefined) {
          // 노트북의 문장을 그대로 옮기면 "다른 컴퓨터에서 돌아서 못 읽는다"
          // 가 되는데, 폰 입장의 사실은 그게 아니다 — 그 컴퓨터에 물어볼 수는
          // 있지만 **이 폰이 그 상자를 모른다**. 할 일이 다르므로 다른 문장을
          // 말한다: 그 상자와 짝을 짓거나, 목록을 새로 고쳐야 한다.
          settle({
            kind: "failed",
            detail: t("그 세션은 다른 컴퓨터에서 돌고, 이 폰의 목록에는 그 상자가 없습니다"),
          });
          return;
        }
        // 같은 것을 그 상자에 다시 묻는다.
        outcome = await ipc.sshGitStatus(ask.serverId, sessionId, ask.workspaceId, "changes");
      }
      settle(changesFromOutcome(outcome));
    } catch (error) {
      // 짝을 안 지은 상자는 고장이 아니라 할 일이다. 내부 id 를 그대로 내밀면
      // 사용자는 어느 기계인지도, 무엇을 해야 하는지도 알 수 없다.
      if (isCommandError(error) && error.code === "server_not_found" && ask !== undefined) {
        settle({
          kind: "failed",
          detail: t("이 세션은 {box} 에서 돕니다. 이 폰은 그 상자와 아직 짝을 짓지 않았습니다", {
            box: ask.label,
          }),
        });
        return;
      }
      settle({ kind: "failed", detail: describeError(error) });
    }
  }

  function renderSourceControlScreen(
    screenState: Extract<Screen, { kind: "source-control" }>,
  ): HTMLElement {
    // 쓰기는 짝지은 노트북이 이 세션을 알 때만 가능하다. SSH 로만 닿는 상자에는
    // 그 명령이 없고 있어서도 안 된다(페어링 키는 읽기 전용) — 그럴 때는
    // 컨트롤을 아예 안 그린다. 눌러도 아무 일이 없는 체크박스는 "안 골랐다" 로
    // 읽히는데 실제로는 "고를 수 없다" 다.
    const canWrite = screenState.hubId !== undefined;
    return renderSourceControl(
      {
        title: screenState.title,
        // 화면을 열 때의 사본이 아니라 지금 값이다. 얼려 두면 새로고침이
        // 브랜치를 못 바꾸고, 뒤에 있는 세션 화면과 서로 다른 브랜치를 말한다.
        branch: sourceControlBranch(screenState),
        changes: screenState.changes,
        ...(screenState.selection === undefined ? {} : { selection: screenState.selection }),
        ...(screenState.busy === true ? { busy: true } : {}),
      },
      {
        back: nativeBack.bind(() => setState({ screen: screenState.returnTo })),
        // Two different reads: the branch rides the pushed layout, so it needs
        // a census; the file list is a request of its own.
        refresh: () => {
          setState({
            screen: { ...screenState, changes: { kind: "loading" } },
          });
          void census();
          void loadChanges(screenState);
        },
        /**
         * 한 줄을 넣거나 뺀다.
         *
         * 화면 상태일 뿐이다 — git 의 index 는 커밋이 실제로 돌기 전까지
         * 건드리지 않는다. 이 화면을 떠나면 선택이 사라지고 저장소는 그대로다.
         */
        ...(canWrite
          ? {
              toggleFile: (path: string) => {
                const next = new Set(screenState.selection ?? []);
                if (!next.delete(path)) next.add(path);
                setState({ screen: { ...screenState, selection: next } });
              },
              toggleAll: () => {
                const selectable = committableOf(screenState.changes);
                const chosen = screenState.selection ?? new Set<string>();
                const all = selectable.every((path) => chosen.has(path));
                setState({
                  screen: {
                    ...screenState,
                    selection: all ? new Set<string>() : new Set(selectable),
                  },
                });
              },
              commit: () => {
                setState({
                  screen: {
                    ...screenState,
                    sheet: { kind: "commit", message: "" },
                  },
                });
              },
            }
          : {}),
        /**
         * 파일 하나를 연다.
         *
         * 물어볼 곳은 이 화면이 이미 정한 것을 그대로 물려준다 — 목록과 패치가
         * 다른 컴퓨터에서 오면 화면은 멀쩡해 보이면서 틀린 내용을 그린다.
         */
        openFile: (file) => {
          const next: Extract<Screen, { kind: "file-diff" }> = {
            kind: "file-diff",
            ...(screenState.hubId === undefined ? {} : { hubId: screenState.hubId }),
            ...(screenState.ask === undefined ? {} : { ask: screenState.ask }),
            sessionId: screenState.sessionId,
            path: file.path,
            ...(file.uncommitted === undefined ? {} : { uncommitted: file.uncommitted }),
            patch: { kind: "loading" },
            returnTo: screenState,
          };
          setState({ screen: next });
          void loadFileDiff(next);
        },
      },
    );
  }

  /**
   * Ask for one file's patch, and put the answer on the screen that asked.
   *
   * The same two-path shape as [`loadChanges`], and for the same reason: the
   * paired laptop answers when it knows the session, and the box itself
   * answers when the laptop says the session is elsewhere. Asking only one
   * would make this screen work for some rows of a list whose other rows it
   * opened fine.
   */
  async function loadFileDiff(screenState: Extract<Screen, { kind: "file-diff" }>): Promise<void> {
    const { hubId, sessionId, path, commit, ask } = screenState;
    const generation = ++patchGeneration;
    const settle = (patch: FilePatch): void => {
      const open = state.screen;
      if (generation !== patchGeneration) return;
      // 같은 파일인지까지 본다. 뒤로 갔다가 다른 파일을 연 사람에게 앞의 답이
      // 붙으면, 화면은 제목과 본문이 서로 다른 파일인 상태가 된다.
      if (open.kind !== "file-diff" || open.sessionId !== sessionId || open.path !== path) return;
      setState({ screen: { ...open, patch } });
    };
    if (hubId === undefined && ask === undefined) {
      settle({
        kind: "failed",
        detail: t("이 세션에 닿을 수 있는 경로가 없습니다"),
      });
      return;
    }
    try {
      let outcome =
        hubId === undefined
          ? await ipc.sshFileDiff(ask!.serverId, sessionId, ask!.workspaceId, path, commit)
          : await ipc.hubFileDiff(hubId, sessionId, path, commit);
      if (outcome.code === "session_elsewhere") {
        if (ask === undefined) {
          settle({
            kind: "failed",
            detail: t("그 세션은 다른 컴퓨터에서 돌고, 이 폰의 목록에는 그 상자가 없습니다"),
          });
          return;
        }
        outcome = await ipc.sshFileDiff(ask.serverId, sessionId, ask.workspaceId, path, commit);
      }
      settle(patchFromOutcome(outcome));
    } catch (error) {
      if (isCommandError(error) && error.code === "server_not_found" && ask !== undefined) {
        settle({
          kind: "failed",
          detail: t("이 세션은 {box} 에서 돕니다. 이 폰은 그 상자와 아직 짝을 짓지 않았습니다", {
            box: ask.label,
          }),
        });
        return;
      }
      settle({ kind: "failed", detail: describeError(error) });
    }
  }

  function renderFileDiffScreen(screenState: Extract<Screen, { kind: "file-diff" }>): HTMLElement {
    // 돌아갈 곳이 목록 화면일 때만 선택과 확인 시트를 건드릴 수 있다. 다른
    // 곳에서 열린 파일 화면(커밋 상세 등)은 그 화면의 선택을 바꿀 수 없다.
    const back = screenState.returnTo.kind === "source-control" ? screenState.returnTo : undefined;
    return renderFileDiff(
      {
        path: screenState.path,
        ...(screenState.commit === undefined ? {} : { commit: screenState.commit }),
        patch: screenState.patch,
      },
      {
        back: nativeBack.bind(() => setState({ screen: screenState.returnTo })),
        // 두 컨트롤은 실제로 할 수 있을 때만 선다: 짝지은 노트북이 답한 경로이고
        // (SSH 상자의 페어링 키는 읽기 전용), 그 파일에 커밋되지 않은 변경이
        // 있을 때. 아니면 눌러도 아무 일이 없는 버튼이 된다.
        ...(back?.kind === "source-control" &&
        screenState.hubId !== undefined &&
        screenState.uncommitted === true
          ? {
              /**
               * 확인은 목록 화면이 띄운다.
               *
               * 여기서 직접 물어보면 "되돌릴 수 없다" 는 문장이 두 곳에 생기고,
               * 언젠가 한쪽만 고쳐진다. 이 버튼이 하는 일은 그 화면으로 돌아가며
               * 무엇을 버릴지 말하는 것뿐이다.
               */
              discard: () =>
                setState({
                  screen: {
                    ...back,
                    sheet: { kind: "discard", paths: [screenState.path] },
                  },
                }),
              include: () => {
                const selection = new Set(back.selection ?? []);
                selection.add(screenState.path);
                setState({ screen: { ...back, selection } });
              },
              included: (back.selection ?? new Set<string>()).has(screenState.path),
            }
          : {}),
      },
    );
  }

  /** 커밋할 것이 있는 줄들. 화면과 같은 규칙으로 센다. */
  function committableOf(changes: SourceControlChanges): readonly string[] {
    if (changes.kind !== "read") return [];
    return changes.files.filter((file) => file.uncommitted === true).map((file) => file.path);
  }

  /**
   * 저장소를 바꿔 달라고 부탁하고, 돌아온 **바뀐 뒤의 목록**을 화면에 놓는다.
   *
   * 답이 곧 새 상태다 — 한 번 더 묻지 않는 이유이고, 그 사이에 노트북 화면이
   * 닫혀 있을 수 있기 때문이기도 하다.
   *
   * 실패하면 시트 위에 이유가 남는다. 시트를 닫아 버리면 사람이 방금 쓴 커밋
   * 메시지가 같이 사라진다.
   */
  async function applyScmWrite(
    screenState: Extract<Screen, { kind: "source-control" }>,
    action: ScmWriteAction,
    onRefused: (
      open: Extract<Screen, { kind: "source-control" }>,
      detail: string,
    ) => Extract<Screen, { kind: "source-control" }>,
  ): Promise<void> {
    const { hubId, sessionId } = screenState;
    if (hubId === undefined) return;
    const generation = ++changesGeneration;
    // 이 **누름**의 이름. 답이 오는 길이 끊겨 다시 물었을 때 노트북이 같은
    // 누름인 줄 알아야 커밋이 둘 생기지 않는다.
    const actionId = `${sessionId}-${generation}`;
    setState({ screen: { ...screenState, busy: true } });
    const reopen = (): Extract<Screen, { kind: "source-control" }> | undefined => {
      const open = state.screen;
      if (generation !== changesGeneration) return undefined;
      if (open.kind !== "source-control" || open.sessionId !== sessionId) return undefined;
      return open;
    };
    try {
      const outcome = await ipc.hubScmWrite(hubId, sessionId, actionId, action);
      const open = reopen();
      if (open === undefined) return;
      const changes = changesFromOutcome(outcome);
      if (changes.kind === "failed") {
        setState({
          screen: { ...onRefused({ ...open, busy: false }, changes.detail) },
        });
        return;
      }
      // 성공했으면 시트는 닫히고 선택은 비워진다 — 방금 커밋한 파일은 더 이상
      // 고를 수 있는 것이 아니고, 남겨 두면 다음 커밋이 그것을 다시 시도한다.
      setState({
        screen: {
          ...open,
          busy: false,
          sheet: undefined,
          selection: new Set<string>(),
          changes,
        },
      });
    } catch (error) {
      const open = reopen();
      if (open === undefined) return;
      setState({
        screen: {
          ...onRefused({ ...open, busy: false }, describeError(error)),
        },
      });
    }
  }

  /** 소스 컨트롤 화면 위에 열려 있는 시트 하나. Figma 3050:81250, 3048:81145. */
  function renderScmSheet(
    screenState: Extract<Screen, { kind: "source-control" }>,
  ): HTMLElement | undefined {
    const sheet = screenState.sheet;
    if (sheet === undefined) return undefined;
    const busy = screenState.busy === true;
    const close = nativeBack.bind(
      () => setState({ screen: { ...screenState, sheet: undefined } }), busy,
    );

    if (sheet.kind === "commit") {
      const chosen = [...(screenState.selection ?? [])];
      const branch = sourceControlBranch(screenState);
      return renderCommitSheet(
        {
          files: chosen.length,
          ...(branch === undefined ? {} : { branch }),
          message: sheet.message,
          ...(busy ? { busy: true } : {}),
          ...(sheet.error === undefined ? {} : { error: sheet.error }),
        },
        {
          dismiss: close,
          // Keep the native field and its IME composition alive while typing.
          edit: (message) =>
            writeState({
              screen: {
                ...screenState,
                sheet: { ...sheet, message, error: undefined },
              },
            }),
          submit: () => {
            // Edits do not render, so the captured sheet is an older draft.
            const open = state.screen;
            if (open.kind !== "source-control" || open.busy || open.sheet?.kind !== "commit") return;
            void applyScmWrite(
              open,
              { kind: "commit", paths: [...(open.selection ?? [])], message: open.sheet.message },
              (open, detail) => ({
                ...open,
                // 시트 위에 남는다. 닫아 버리면 방금 쓴 메시지가 사라지고,
                // 다시 쓰게 만드는 실패는 실패보다 나쁘다.
                sheet:
                  open.sheet?.kind === "commit" ? { ...open.sheet, error: detail } : open.sheet,
              }),
            );
          },
        },
      );
    }

    const paths = sheet.paths;
    return renderConfirmDialog(
      {
        title: t("변경을 버릴까요?"),
        description:
          paths.length === 1
            ? t("{path} 의 변경이 사라집니다. 되돌릴 수 없습니다.", {
                path: paths[0] ?? "",
              })
            : t("파일 {count}개의 변경이 사라집니다. 되돌릴 수 없습니다.", {
                count: paths.length,
              }),
        // 버튼에 동사를 싣는다. "확인" 은 두 버튼 모두에서 "그래, 계속" 으로
        // 읽히고, 그중 하나는 작업을 지운다.
        confirmLabel: t("버리기"),
        ...(busy ? { busy: true } : {}),
      },
      {
        cancel: close,
        confirm: () =>
          void applyScmWrite(
            screenState,
            { kind: "discard", paths: [...paths] },
            (open, detail) => ({
              ...open,
              sheet: open.sheet?.kind === "discard" ? { ...open.sheet, error: detail } : open.sheet,
            }),
          ),
      },
    );
  }

  const behind = () => conversationBehind(state.lastConversation, homeListing().said, listedRows(), { openTalk, openSession: actionsOpenSession });

  /** A back to Work counts what waits elsewhere. An open tray owns the gesture. */
  const toList = (to: Screen) => to.kind === "home" || to.kind === "sessions";
  const listWaiting = (open: Screen) => ("returnTo" in open && open.returnTo && toList(open.returnTo) ? waitingElsewhere(projectWork(homeListing()).list, conversationOf(open)) : 0);
  const swipeToList = (to: Screen, back: SwipeAction) => toList(to) ? afterSlide(back) : undefined;

  /** Every session on the home list, as the list derives them, remembered listings folded in (as `currentBranch`):
   * a menu over a row of a machine that stopped answering must still find that row, or it would close. */
  function listedRows() {
    return flattenRows(homeListing());
  }

  /**
   * The long-press menu. Figma 3356:85387 (reachable) and 3356:85535 (not).
   *
   * The row is looked up again from the current listing rather than captured at
   * press time: a census can land between the press and the tap, and a menu
   * acting on a row that no longer exists is how a phone attaches to a session
   * that ended. If it is gone, the menu closes rather than offering an action
   * with nothing behind it.
   */
  function rowMenu(open: RowMenu): HTMLElement | undefined {
    const row = listedRows().find((candidate) => candidate.key === open.rowKey);
    if (!row) {
      queueMicrotask(() => setState({ rowMenu: undefined }));
      return undefined;
    }
    const close = nativeBack.bind(() => setState({ rowMenu: undefined }));
    const items: RowMenuItem[] = [];
    if (sourceOpenable(row.source)) {
      items.push({
        id: "open",
        label: t("세션 열기"),
        icon: iconArrowUpRight,
        run: () => {
          close();
          actionsOpenSession(row.source);
        },
      });
    } else {
      items.push({
        id: "reconnect",
        label: t("지금 재연결"),
        icon: iconRefreshCw,
        run: () => {
          close();
          void census();
        },
      });
      items.push({
        id: "attach",
        label: t("세션 연결"),
        icon: iconArrowUpRight,
        run: () => {
          close();
          actionsOpenSession(row.source, "reconnect");
        },
      });
    }
    // Only where a paired computer said it can switch this session's account
    // (#287) — an older computer never says so, and is never asked.
    const switchAccount = accountSwitch(row);
    if (switchAccount) items.push({ id: "account", label: t("account.action"), icon: iconKey, run: switchAccount });
    items.push(...secretMenu(row, home.current(), (talk) => { close(); openTalk(talk, true); }));
    for (const action of agentSettingActions(Object.values(state.hubSessions), row.sessionId)) {
      items.push(agentSettingMenuItem(action, () => { close(); void changeAgentSetting(action); }));
    }
    // Offered whatever the row's state: a session that will not open is the
    // one somebody most needs to identify (#227).
    items.push({
      id: "info",
      label: t("sessionInfo.action"),
      icon: iconInfo,
      // One render that swaps the menu for the sheet, so nothing paints the
      // list bare in between.
      run: () => setState({ rowMenu: undefined, rowInfo: { sessionId: row.sessionId } }),
    });
    const removeItem = removeAgentMenuItem(Object.values(state.hubSessions), row.sessionId, row.title,
      (target) => setState({ rowMenu: undefined, removeConfirm: target }));
    if (removeItem) items.push(removeItem);
    return renderSessionRowMenu(
      {
        anchor: open.anchor,
        title: row.title,
        subtitle: row.branch,
        items,
      },
      { dismiss: close },
    );
  }

  /**
   * The info sheet a row menu opened (#227). Looked up again on every render
   * like the menu, so it describes the row as the latest census reports it and
   * closes once the row is gone.
   */
  function rowInfoSheet(open: RowInfo): HTMLElement | undefined {
    const row = listedRows().find((candidate) => candidate.sessionId === open.sessionId);
    if (!row) {
      queueMicrotask(() => setState({ rowInfo: undefined }));
      return undefined;
    }
    const facts = sessionInfoFacts({
      row,
      hubs: Object.values(state.hubSessions),
      seat: mergeLayouts(state.hubLayouts).placements[row.sessionId],
      failure: state.attachFailures[row.sessionId],
      now: Date.now(),
    });
    const close = nativeBack.bind(() => setState({ rowInfo: undefined }));
    return renderSessionInfoSheet(
      { title: row.title, facts, copied: open.copied === true },
      {
        dismiss: close,
        copy: () => void copySessionInfo(row.sessionId, sessionInfoText(row.title, facts)),
      },
    );
  }

  /**
   * Put text on the clipboard. A refusal says so in the banner and points at
   * selecting by hand: every copy control sits on text that stays selectable.
   */
  async function copyText(text: string): Promise<boolean> {
    try {
      const { writeText } = await import("@tauri-apps/plugin-clipboard-manager");
      await writeText(text);
      return true;
    } catch {
      setState({ banner: t("복사하지 못했습니다 — 길게 눌러 선택하세요") });
      return false;
    }
  }

  async function copySessionInfo(sessionId: string, text: string): Promise<void> {
    if (!(await copyText(text)) || state.rowInfo?.sessionId !== sessionId) return;
    setState({ rowInfo: { sessionId, copied: true }, banner: undefined });
  }

  /**
   * The account sheet (#287). Unlike the info sheet it does not close when
   * the row leaves the listing: a switch can replace the session, and the
   * person still has to read what happened. It closes when the computer is
   * forgotten, since nothing on it could be acted on any more.
   */
  function accountSheetView(open: AccountSheet): HTMLElement | undefined {
    const hub = state.hubs.find((candidate) => candidate.id === open.hubId);
    if (!hub) {
      queueMicrotask(() => setState({ accountSheet: undefined }));
      return undefined;
    }
    const close = nativeBack.bind(() => setState({ accountSheet: undefined }));
    const confirming = open.stage.kind === "ready" && open.stage.confirm !== undefined;
    const cancelConfirm = () =>
      updateAccountSheet(open.sessionId, (sheet) =>
        sheet.stage.kind === "ready" ? { ...sheet, stage: { ...sheet.stage, confirm: undefined } } : sheet);
    // The confirmation is on top, so the back gesture dismisses it first.
    if (confirming) nativeBack.bind(cancelConfirm);
    return renderAccountSheet(
      { session: open.title, computer: hubTitle(hub), provider: open.provider, stage: open.stage },
      {
        dismiss: close,
        reload: () => void loadSessionAccounts(open.sessionId, open.hubId),
        choose: (choice) =>
          updateAccountSheet(open.sessionId, (sheet) =>
            sheet.stage.kind === "ready" && sheet.stage.switching === undefined
              ? { ...sheet, stage: { ...sheet.stage, confirm: choice } }
              : sheet),
        cancelConfirm,
        cancelSwitch: (choice) => void switchSessionAccount(open.sessionId, choice),
        confirm: () => void switchSessionAccount(open.sessionId),
      },
    );
  }

  function updateAccountSheet(sessionId: string, next: (sheet: AccountSheet) => AccountSheet): void {
    const sheet = state.accountSheet;
    if (!sheet || sheet.sessionId !== sessionId) return;
    setState({ accountSheet: next(sheet) });
  }

  /** Opens a session's account switch, or nothing where no computer offers it. */
  function accountSwitch({ sessionId, title }: { sessionId: string; title: string }): (() => void) | undefined {
    const hub = accountHub(sessionId, Object.values(state.hubSessions));
    return hub && (() => void openAccountSheet(sessionId, hub.hubId, title, hub.session.provider_id));
  }

  /** The sheet first, then the question, so a slow computer still shows the press landed. */
  async function openAccountSheet(
    sessionId: string,
    hubId: string,
    title: string,
    provider?: string | null,
  ): Promise<void> {
    setState({ rowMenu: undefined, accountSheet: { sessionId, hubId, title, provider, stage: { kind: "loading" } } });
    await loadSessionAccounts(sessionId, hubId);
  }

  async function loadSessionAccounts(sessionId: string, hubId: string): Promise<void> {
    updateAccountSheet(sessionId, (sheet) => ({ ...sheet, stage: { kind: "loading" } }));
    try {
      const answer = await ipc.hubSessionAccounts(hubId, sessionId);
      updateAccountSheet(sessionId, (sheet) => ({
        ...sheet,
        stage: answer.outcome === "refused"
          ? { kind: "failed", message: refusalText(answer.code, answer.detail) }
          : { kind: "ready", accounts: answer.accounts },
      }));
    } catch (error) {
      updateAccountSheet(sessionId, (sheet) => ({ ...sheet, stage: { kind: "failed", message: describeError(error) } }));
    }
  }

  /**
   * Send the confirmed switch, or the press that takes a waiting one back, and draw the computer's answer.
   *
   * The press is named and stored before it is sent. A lost answer leaves the
   * list as it was with the error said, and pressing the same account again
   * reaches the computer under the same name.
   */
  async function switchSessionAccount(sessionId: string, pressed?: SessionAccountChoice): Promise<void> {
    const sheet = state.accountSheet;
    const target = pressed ?? (sheet?.stage.kind === "ready" ? sheet.stage.confirm : undefined);
    if (!sheet || sheet.sessionId !== sessionId || sheet.stage.kind !== "ready" || !target) return;
    const { accountId, key, notice } = accountPress(sheet.stage.accounts, target);
    const actionId = sheet.press?.keep === true && sheet.press.key === key
      ? sheet.press.actionId
      : newActionId();
    const accounts = sheet.stage.accounts;
    setState({
      accountSheet: {
        ...sheet,
        press: { key, actionId, keep: true },
        stage: { kind: "ready", accounts, switching: target },
      },
    });
    try {
      const answer = await ipc.hubSwitchSessionAccount(sheet.hubId, sessionId, actionId, accountId);
      updateAccountSheet(sessionId, (current) => ({
        ...current,
        press: { key, actionId, keep: retryKeepsPress(answer) },
        stage: {
          kind: "ready",
          accounts: answer.accounts.length > 0 ? answer.accounts : accounts,
          notice: notice(answer),
        },
      }));
      // The row's account line comes from the catalog; ask for it again.
      if (answer.outcome !== "refused") void readHubs({ fresh: true });
    } catch (error) {
      updateAccountSheet(sessionId, (current) => ({
        ...current,
        stage: { kind: "ready", accounts, notice: { tone: "error", text: describeError(error) } },
      }));
    }
  }

  const changeAgentSetting = (action: AgentSettingAction) => executeAgentSetting(action, {
    apply: ipc.hubSetAgentSetting, describeError, report, refresh: () => readHubs({ fresh: true }),
    hubs: () => Object.values(state.hubSessions), onRefusal: (banner) => setState({ banner }),
  });

  const remover = createAgentRemover({
    gate: homeGate, newActionId, describeError, report, refresh: refreshWork, hideRemoved: home.hideRemoved, onRefusal: (banner) => setState({ banner }),
    finish: (removed) => {
      const { removeConfirm: target, screen } = state;
      const shown = "session" in screen && screen.session.session_id === target?.sessionId;
      setState({ removeConfirm: undefined, ...(removed && shown ? { screen: { kind: "home" } } : {}) });
    },
  });

  /** Remember why this session's attach was refused, for its info sheet. */
  function noteAttachFailure(sessionId: string, detail: string | undefined): void {
    if (detail === undefined || detail.trim() === "") return;
    writeState({ attachFailures: withAttachFailure(state.attachFailures, sessionId, detail, Date.now()) });
  }

  /** Where the computers sheet's two rows lead. The sheet itself is `computersSheetView.ts`. */
  function computersSheet(): HTMLElement {
    return renderComputersSheet(sheetComputers({ ...state, places: home.reach() }), {
      dismiss: nativeBack.bind(() => setState({ computersSheet: false })),
      pair: () => leaveForHomeAction(() => { setState({ computersSheet: false }); void startScan(); }),
      // The form, not 설정's list: the row promises a new connection. Back leads to the list the sheet was over.
      addHost: () => leaveForHomeAction(() =>
        setState({ computersSheet: false, screen: { kind: "ssh-host-add", form: EMPTY_SSH_HOST_FORM, returnTo: { kind: "home" } } })),
    });
  }

  /** New, from the foot's +: on the computer and in the project of the agent open beside the list. */
  function openNew(): void {
    const from = state.screen;
    const hubId = from.kind === "talk" ? from.talk.source.id
      : "session" in from && from.source.kind === "hub" ? from.source.id : undefined;
    const agentId = from.kind === "talk" ? from.talk.row.with.find((party) => party.kind === "agent")?.agentId : undefined;
    const session = "session" in from ? from.session
      : hubId && agentId ? state.hubSessions[hubId]?.sessions.find((row) => row.presentation?.agentId === agentId || row.session_id === agentId) : undefined;
    const presentation = (session as HubProbeSession | undefined)?.presentation;
    leaveForHomeAction(() => {
      setState({ screen: { kind: "new" }, banner: undefined });
      newAgent.open(hubId ? { hubId, projectId: presentation?.projectId, projectName: presentation?.projectName } : undefined);
    });
  }

  /** A plain report: up for the desktop's 2.5 seconds, then gone on its own. */
  function report(text: string | Notice): void {
    setState({ report: text });
    window.setTimeout(() => {
      if (!disposed && state.report === text) setState({ report: undefined });
    }, REPORT_MS);
  }

  function renderCensus(): HTMLElement {
    // Nothing paired yet: the first-run screen replaces this one whole, header
    // and all. Figma 2863:76314 gives it its own bar and its own guide, and
    // keeping the session header above it would show a refresh button for a
    // census with nothing to ask.
    if (state.servers.length === 0 && state.hubs.length === 0) {
      return renderFirstRun({
        scan: () => void startScan(),
        paste: () =>
          setState({
            screen: {
              kind: "pair",
              stage: { kind: "paste", deviceLabel: t("내 폰"), payload: "" },
              busy: false,
            },
          }),
      });
    }

    const reports = state.reports;
    const computers = sheetComputers({ ...state, places: home.reach() });
    const unread = unreadHubs(state.hubs, state.hubSessions, state.hubErrors);
    return renderHomeScreen(
      {
        ...homeListing(),
        failures: reports ? failures(reports) : [],
        busy: state.censusBusy,
        approvalAnswers: state.homeApprovals, chatAnswers: home.chatAnswers(), keyAnswers: asks.keys.answers(), folderAnswers: asks.folders.answersFor(folderCards(Object.values(state.hubSessions))),
        opening: state.opening,
        // The conversation beside the list in a wide window, or under it.
        current: conversationOf(selectedTerminal(state.screen) ?? state.screen) ??
          (state.screen.kind === "home" || state.screen.kind === "sessions" ? state.lastConversation : undefined),
        search: state.workSearch,
        // The computers sheet's rows, and how many of them answer.
        computers: footComputers(computers),
        unread,
        // Not having asked and having asked and found nothing are different
        // facts, and so is "no server answered". `census.ts` owns that
        // distinction; this passes its answer through.
        emptyMessage:
          reports === undefined
            ? t("아직 세션 목록을 받지 않았습니다")
            : reports.length > 0
              ? t(emptyMessage(reports))
              : t(unread.lost ? "연결하지 못했습니다" : "실행 중인 세션이 없습니다"),
      },
      {
        open: actionsOpenSession,
        openTalk,
        openTerminal: (source) => actionsOpenSession(source, "terminal"),
        pair: () => leaveForHomeAction(() => void startScan()),
        settings: () => leaveForHomeAction(() => setState({ screen: { kind: "settings" } })),
        computers: () => setState({ computersSheet: true, banner: undefined }),
        startNew: openNew,
        search: (workSearch) => {
          const opening = workSearch !== undefined && state.workSearch === undefined;
          setState({ workSearch });
          // The field takes the keyboard as Search opens, not on each scope.
          if (opening) queueMicrotask(() => view.querySelector<HTMLInputElement>(".work-search__input")?.focus());
        },
        typed: (workSearch) => writeState({ workSearch }),
        refresh: () => void census(), finishAt: sessionCensus.finishAt,
        pressing: listingRedraw.pressing,
        currentItem: (item) => listingRedraw.pending() ? currentItems().find((row) => row.key === item.key) : item,
        hold: (row, anchor) => setState({ rowMenu: { rowKey: row.key, anchor } }),
        openFailedStart: (failedStartKey) => setState({ failedStartKey, banner: undefined }),
        info: (row) => setState({ rowInfo: { sessionId: row.sessionId } }),
        answerApproval: (card, choice) => void answerHomeCard(card, choice), answerQuestion: (card, option) => void answerHomeCard(card, { option }), answerChat: (card, id, answer) => void home.answerChat(card, id, answer), answerKey: asks.keys.answer, answerFolder: asks.folders.answer,
        openLink: (url) => void openLink(url),
        dismissPhoneUpdate: (notice) => { savePhoneUpdateDismissal(notice); setState({}); },
      },
    );
  }

  /** A conversation from home's list, or from its alert. */
  const openTalk = (talk: PersonalTalk, giveFirst = false) => leaveForHomeAction(() => {
    setState({ screen: { kind: "talk", talk, returnTo: { kind: "home" } } });
    if (giveFirst) chatOnly.giveFirst(talk.key);
  });

  const tapAlert = createAlertTaps(homeGate, {
    listing: homeListing,
    rows: listedRows,
    readHubs: () => readHubs(),
    screen: () => (disposed ? undefined : state.screen),
    shows: ({ hub, sessionId, chatAnswer }) => {
      const { screen } = state;
      return screen.kind === (chatAnswer ? "agent-chat" : "terminal") && screen.source.kind === "hub"
        && screen.source.id === hub && screen.session.session_id === sessionId;
    },
    openWork: () => leaveForHomeAction(() => {
      if (state.screen.kind === "new") newAgent.release();
      setState({
        screen: { kind: "home" }, workSearch: undefined, panel: "none", armed: undefined, banner: undefined,
        computersSheet: false, rowMenu: undefined, rowInfo: undefined, failedStartKey: undefined, accountSheet: undefined,
        removeConfirm: state.removeConfirm?.busy ? state.removeConfirm : undefined,
      });
    }),
    openAgent: (source) => actionsOpenSession(source),
    talk: home.talk,
    openTalk,
    putBack: chatOnly.putBack,
    answer: answerHomeCard,
    say: (banner) => setState({ banner }),
  });

  /** A terminal opened from a conversation returns there. List actions return to Work. */
  function actionsOpenSession(source: UnifiedSource, intent: "open" | "terminal" | "reconnect" = "open", returnTo: Screen = { kind: "sessions" }): Promise<void> {
    return openSession(sessionOrigin(source), source.session, returnTo, intent);
  }

  /** Return a refusal only when the observer should still be tried. */
  async function attach(
    source: SessionSource,
    session: RemoteSession,
    writable: boolean,
    returnTo: Screen,
    generation: number,
    isCurrent: () => boolean,
    watchReason?: string,
  ): Promise<string | undefined> {
    if (!isCurrent()) return undefined;
    try {
      if (source.kind === "hub") pendingHubAttach = generation;
      const attached =
        source.kind === "ssh"
          ? await ipc.attachSession(source.id, session, writable)
          : await ipc.attachHubSession(source.id, source.boxId, session, writable).finally(() => {
              if (pendingHubAttach === generation) pendingHubAttach = undefined;
            });
      if (!isCurrent()) {
        if (generation === sessionOpenGeneration) {
          await leaveTerminal(attached.terminal.attachment_id);
        } else if (liveAttachment(state.screen) === undefined && state.opening === undefined) {
          void ipc.detachSession(attached.terminal.attachment_id).catch(() => {});
        }
        return undefined;
      }
      const previous = selectedTerminal(state.screen);
      const offersChat = source.kind === "hub"
        ? (session as Partial<HubProbeSession>).conversation === true
        : offersServerChat(session);
      // A reconnect of the same session keeps the tab the person was on.
      const view = !offersChat ? undefined
        : previous?.session.session_id === session.session_id && previous.view !== undefined
          ? previous.view : defaultSessionView(true);
      setState({
        banner: state.terminalUnavailable?.unconfirmed &&
          state.terminalUnavailable.attachmentId === previous?.attached.terminal.attachment_id
          ? t("terminal.inputUnconfirmed") : undefined,
        terminalUnavailable: undefined,
        // A watch-only attach leaves the refusal that made it one in place.
        ...(writable ? { attachFailures: withoutAttachFailure(state.attachFailures, session.session_id) } : {}),
        screen: {
          kind: "terminal",
          source,
          session,
          attached,
          returnTo,
          ...(watchReason === undefined ? {} : { watchReason }),
          ...(view === undefined ? {} : { view }),
        },
      });
      return undefined;
    } catch (error) {
      if (!isCurrent() || (isCommandError(error) && error.code === "terminal_attach_superseded")) {
        return undefined;
      }
      const reason = source.kind === "hub" ? hubTerminalFailure(error) : undefined;
      const detail = reason?.detail ?? describeError(error);
      noteAttachFailure(session.session_id, reason?.diagnostic ?? detail);
      const tryWatching = writable && !reason?.sameForObserver;
      if (!tryWatching || source.kind === "ssh") {
        if (reason) setState({ banner: undefined, screen: { kind: "terminal-failed", source, session, returnTo, detail } });
        else setState({ screen: returnTo, banner: detail });
      }
      // A conversation may need a fresh listing to find the new session on its next tap.
      if (!tryWatching && returnTo.kind === "talk") void census();
      return tryWatching ? detail : undefined;
    }
  }

  /**
   * Hmux grants one write lease. A controller conflict is the most common
   * refusal, so try watching next. Each attach ends the previous one first.
   */
  async function openSession(
    source: SessionSource,
    session: RemoteSession,
    returnTo: Screen,
    intent: "open" | "terminal" | "reconnect" = "open",
  ): Promise<void> {
    // A chat-owned agent has no terminal, and an ended one's is gone: it opens
    // on its chat, and a terminal open beside it is let go first.
    if (source.kind === "hub" && opensChatOnly(session)) {
      const screen: Screen = { kind: "agent-chat", source, session, returnTo };
      return leaveForHomeAction(() => setState({ banner: undefined, opening: undefined, screen }));
    }
    const write = source.kind === "hub" && intent === "open" && !session.ready && chatOnly.restingWrite({ source, session });
    if (write && state.opening === session.session_id) return;
    const selected = selectedTerminal(state.screen);
    if (intent !== "reconnect" && selected?.session.session_id === session.session_id &&
      selected.source.kind === source.kind && selected.source.id === source.id) {
      setState({ screen: selected });
      if (intent === "terminal") switchSessionView("terminal");
      return;
    }
    const generation = ++sessionOpenGeneration;
    const openedFrom = state.screen;
    const isCurrent = (): boolean =>
      !disposed &&
      generation === sessionOpenGeneration &&
      (state.screen === openedFrom || state.screen === returnTo);
    setState({ banner: undefined, opening: session.session_id });
    try {
      if (write) {
        const problem = await write.open();
        if (problem && isCurrent()) setState({ banner: problem.text });
        return;
      }
      if (intent === "reconnect") {
        // Only explicit reconnect refreshes discovery. Keep the old transcript
        // until selection succeeds; ordinary opens already carry a listed target.
        const listed = source.kind === "ssh"
          ? await ipc.discoverSessions(source.id)
          : (await ipc.hubOpen(source.id)).sessions.filter((candidate) => candidate.box_id === source.boxId);
        if (!isCurrent()) return;
        let current = currentSession(session, listed);
        if (!current) {
          const resolution = source.kind === "ssh"
            ? await ipc.resolveSessionSuccessor(source.id, session)
            : await ipc.resolveHubSessionSuccessor(source.id, source.boxId, session);
          if (!isCurrent()) return;
          if (resolution.state !== "resolved") {
            const banner = resolution.state === "pending"
              ? t("terminal.reconnect.rehostPending") : t("이 세션에 닿을 수 있는 경로가 없습니다");
            noteAttachFailure(session.session_id, banner);
            setState({ banner });
            return;
          }
          current = resolution.session;
        }
        session = current;
      }
      const refusal = await attach(source, session, true, returnTo, generation, isCurrent);
      if (refusal !== undefined) {
        await attach(source, session, false, returnTo, generation, isCurrent, watchingBecause(refusal));
      }
    } catch (error) {
      if (isCurrent()) {
        const banner = isCommandError(error) && error.code === "hmux_protocol_version_unsupported"
          ? t("terminal.reconnect.updateRequired") : describeError(error);
        noteAttachFailure(session.session_id, banner);
        setState({ banner });
      }
    } finally {
      // The attempt owns this marker even when rehost changes its runtime ID.
      // A late attempt must not clear a newer selection's loading state.
      if (generation === sessionOpenGeneration) {
        setState({ opening: undefined });
        if (intent === "terminal") switchSessionView("terminal");
      }
    }
  }

  // ---------------------------------------------------------------- pairing

  /** What the laptop records for this phone when nobody typed a name. */
  function defaultDeviceLabel(): string {
    return t("내 폰");
  }

  function pairScreen(stage: PairStage, busy = false): Screen {
    return { kind: "pair", stage, busy };
  }

  function renderPair(screen: Extract<Screen, { kind: "pair" }>): HTMLElement {
    const stage = screen.stage;
    const busy = screen.busy;
    switch (stage.kind) {
      case "scan":
        return renderScan(
          { notice: stage.notice },
          {
            close: nativeBack.bind(() => setState({ screen: { kind: "home" } })),
            paste: () => {
              setState({
                screen: pairScreen({
                  kind: "paste",
                  deviceLabel: defaultDeviceLabel(),
                  payload: "",
                }),
              });
            },
          },
        );
      case "paste":
        return renderPaste(
          {
            deviceLabel: stage.deviceLabel,
            payload: stage.payload,
            notice: stage.notice,
            busy,
          },
          {
            back: nativeBack.bind(() => setState({ screen: { kind: "home" } }), busy),
            change: (deviceLabel, payload) => {
              const screen = state.screen;
              if (screen.kind !== "pair" || screen.stage.kind !== "paste") return;
              // Preserve edits without replacing the focused input on each key.
              writeState({ screen: { ...screen, stage: { ...screen.stage, deviceLabel, payload } } });
            },
            submit: (deviceLabel, payload) => {
              // Put what was typed into state before anything can fail. A
              // rejected payload must not also cost the person the code they
              // pasted — they would have to walk back to the laptop for it.
              const typed: PairStage = { kind: "paste", deviceLabel, payload };
              setState({ screen: pairScreen(typed, true), banner: undefined });
              void handleScanned(payload, deviceLabel, typed);
            },
          },
        );
      case "confirm":
        return renderConfirm(
          {
            boxLabel: stage.offer.box_label,
            ...(stage.offer.account ? { user: stage.offer.account.user } : {}),
            endpoint: shownEndpoint(stage.offer),
            reach: t(reachOf(stage.offer.relay_offered)),
            fingerprint: stage.offer.fingerprint,
            notice: stage.notice,
            busy,
          },
          {
            // Both ways out land back where the code came from, so a
            // fingerprint that did not match does not also erase the payload.
            back: nativeBack.bind(() => leaveTo(stage.origin), busy),
            cancel: () => leaveTo(stage.origin),
            connect: () => {
              const trying = { ...stage, notice: undefined };
              setState({ screen: pairScreen(trying, true), banner: undefined });
              void connectHub(trying);
            },
          },
        );
      case "code":
        return renderCodeEntry(
          { code: stage.code, notice: stage.notice, busy },
          {
            back: nativeBack.bind(() => leaveTo(stage.origin), busy),
            submit: (code) => {
              const next: PairStage = { ...stage, code };
              setState({ screen: pairScreen(next, true), banner: undefined });
              void completeOffline(next, code);
            },
          },
        );
      case "done":
        return renderPairResult(stage.outcome);
    }
  }

  /**
   * Open the camera, then hand whatever it read to the shared path.
   *
   * The screen changes first and the camera opens second. In windowed mode the
   * webview has to be transparent before the camera is behind it, and `render`
   * is what clears the background — so the scan screen must already be the
   * current screen when `scan()` is called.
   */
  async function startScan(): Promise<void> {
    setState({ screen: pairScreen({ kind: "scan" }), banner: undefined });
    screenGeneration += 1;
    const here = trackScreen();
    let outcome: ScanOutcome;
    try {
      outcome = await scanPairingCode(await cameraBridge(), here);
    } catch (error) {
      outcome = { kind: "unavailable", detail: describeError(error) };
    }
    if (!here()) return;
    switch (outcome.kind) {
      case "scanned":
        // Nothing on this screen asks for a device name, so the laptop gets
        // the default. The paste screen is where a name can be typed.
        await handleScanned(outcome.content, defaultDeviceLabel(), {
          kind: "scan",
        });
        break;
      case "cancelled":
        // Backing out of the camera is not an error and leaves no banner.
        setState({ screen: { kind: "home" } });
        break;
      case "unavailable":
        setState({
          screen: pairScreen({
            kind: "scan",
            notice: "이 기기에는 카메라 스캐너가 없습니다 — 코드 붙여넣기로 연결하세요",
          }),
        });
        break;
      case "permission_denied":
        setState({
          screen: pairScreen({
            kind: "scan",
            notice: "카메라 권한이 필요합니다",
          }),
        });
        break;
      case "permission_blocked":
        setState({
          screen: pairScreen({
            kind: "scan",
            notice: "카메라 권한이 꺼져 있습니다 — 설정 앱에서 켜주세요",
          }),
        });
        break;
      case "failed":
        // Stays on the scan screen. A banner over the home screen would name a
        // failure of the screen the person is now looking at.
        setState({
          screen: pairScreen({ kind: "scan", notice: outcome.detail }),
        });
        break;
    }
  }

  /** The windowed camera keeps reading until explicitly cancelled. */
  function stopScan(): void {
    void cameraBridge()
      .then((bridge) => bridge.cancel?.())
      .catch(() => {
        // No plugin on this platform: there was no camera to stop.
      });
  }

  /**
   * Back out of a screen to wherever its input came from.
   *
   * Going back to the camera means opening it again, not redrawing the scan
   * screen: a viewfinder over a camera that is no longer running looks live and
   * reads nothing.
   */
  function leaveTo(origin: PairOrigin): void {
    if (origin.kind === "scan") {
      void startScan();
      return;
    }
    setState({ screen: pairScreen(origin) });
  }

  /**
   * One scanned or pasted string, routed to the flow it belongs to.
   *
   * Rust decides which flow it is. Re-implementing the prefix comparison in the
   * screen would mean two places to change the day the scheme moves, and
   * missing one turns a v2 QR into "cannot reach the laptop".
   */
  async function handleScanned(
    scanned: string,
    deviceLabel: string,
    origin: PairOrigin,
  ): Promise<void> {
    const here = trackScreen();
    const label = deviceLabel.trim() || defaultDeviceLabel();
    let flow: "online" | "offline" | "hub" | "link";
    try {
      flow = await ipc.pairingFlowFor(scanned);
      if (!here()) return;
    } catch (error) {
      if (here()) failPairing(error);
      return;
    }

    if (flow === "link") {
      // 노트북 1단계의 설치 페이지 QR이다. 이 앱이 이미 깔린 폰이 그것을 대면
      // 다음에 할 일은 노트북에서 한 걸음 나아가는 것이므로, 그 문장을 준다 —
      // "페어링 코드가 아닙니다"는 맞지만 아무 데도 데려가지 않는다.
      setState({
        screen: state.screen.kind === "pair" ? { ...state.screen, busy: false } : state.screen,
        banner: t("앱을 내려받는 주소입니다. 노트북에서 '이 컴퓨터와 페어링'을 눌러 다음 코드를 띄우세요."),
      });
      return;
    }

    if (flow === "offline") {
      setState({
        screen: pairScreen({
          kind: "code",
          payload: scanned,
          code: "",
          origin,
        }),
        banner: undefined,
      });
      return;
    }

    if (flow === "hub") {
      // Read the offer without connecting, and show the fingerprint first.
      // `hubProbe` connects and saves in one step, so asking it would put the
      // confirmation after the connection it is meant to authorise.
      let offer: HubOfferPreview;
      try {
        offer = await ipc.hubPreview(scanned);
        if (!here()) return;
      } catch (error) {
        if (here()) failPairing(error);
        return;
      }
      setState({
        screen: pairScreen({
          kind: "confirm",
          scanned,
          deviceLabel: label,
          offer,
          origin,
        }),
        banner: undefined,
      });
      return;
    }

    await finishPairing(ipc.pairFromScan(scanned, label));
  }

  /** Put the screen back in reach after a failed step, with the reason. */
  function failPairing(error: unknown): void {
    const screen = state.screen;
    setState({
      screen: screen.kind === "pair" ? { ...screen, busy: false } : screen,
      banner: describePairingError(error),
    });
  }

  /**
   * The hub path, after the fingerprint has been confirmed.
   *
   * Does not join the SSH server list — a different transport, and different
   * things work over it.
   *
   * On success it goes straight to that computer's sessions. Saying "connected"
   * in a banner and staying here would make the person back out and come in
   * again to see the list they just fetched; the result of a scan is the list,
   * not a sentence.
   */
  async function connectHub(stage: Extract<PairStage, { kind: "confirm" }>): Promise<void> {
    // The person can leave while it connects. What it answers then must not
    // move the screen they are on, or land on another computer's.
    const waiting = () => state.screen.kind === "pair" && state.screen.stage === stage;
    try {
      const probe = await ipc.hubProbe(stage.scanned, stage.deviceLabel);
      await refresh();
      // Rust saved after it connected, so this `hub_list` already contains the
      // computer. The screen takes its identity from the stored row rather than
      // inventing one, so leaving and coming back points at the same thing.
      const hubs = await ipc.hubList().catch(() => state.hubs);
      const hub = hubs.find((row) => row.id === probe.id);
      if (!hub) {
        // Connected, but not in the list — the save failed. The screen reports
        // the outcome instead of drawing a row that does not exist.
        setState({
          hubs,
          screen: waiting() ? pairScreen({ ...stage }) : state.screen,
          banner: t("{box}에 연결했습니다 · 이 기기: {device} · 세션 {count}개", {
            box: probe.box_label,
            device: probe.device_label,
            count: probe.sessions.length,
          }),
        });
        return;
      }
      setState({
        hubs,
        hubLayouts: rememberLayout(hub.id, probe),
        // An unread list is not an empty one; the census below reads it.
        hubSessions: probe.list_error ? state.hubSessions : rememberSessions(hub, probe),
        screen: waiting() ? { kind: "home" } : state.screen,
      });
      syncPush();
      void alerts.askOnce();
      void census();
      // After the census, which starts by clearing the last notice.
      const notice = pairedNotice(probe);
      if (notice?.tone === "neutral") report(notice);
      else setState({ banner: notice });
    } catch (error) {
      const notice = describePairingError(error);
      if (waiting()) setState({ screen: pairScreen({ ...stage, notice }) });
      else if (state.screen.kind !== "pair") setState({ banner: notice });
    }
  }

  /** Keep a successful pairing even when its result screen is no longer wanted. */
  async function finishPairing(
    pending: Promise<PairingOutcome>,
    offline?: Extract<PairStage, { kind: "code" }>,
  ): Promise<void> {
    const here = trackScreen();
    try {
      const outcome = await pending;
      await refresh();
      if (here()) setState({ screen: pairScreen({ kind: "done", outcome }) });
    } catch (error) {
      if (!here()) return;
      // Keep the scanned payload on a mistyped offline code.
      if (offline) setState({ screen: pairScreen({ ...offline, notice: describePairingError(error) }) });
      else failPairing(error);
    }
  }

  /** v2: finish pairing with the typed code. */
  async function completeOffline(
    stage: Extract<PairStage, { kind: "code" }>,
    typed: string,
  ): Promise<void> {
    // Check the shape before starting the derivation. Rust checks it too, but
    // doing it here returns the answer without spending 0.2 seconds first.
    const here = trackScreen();
    const normalized = await ipc.pairingCodeNormalize(typed).catch(() => null);
    if (!here()) return;
    if (!normalized) {
      const length = await ipc.pairingCodeLength().catch(() => 6);
      if (!here()) return;
      setState({
        screen: pairScreen({
          ...stage,
          notice: {
            title: t("코드는 {length}글자입니다 — 노트북 화면의 글자를 다시 확인하세요", { length }),
          },
        }),
      });
      return;
    }

    await finishPairing(ipc.pairOffline(stage.payload, normalized), stage);
  }

  function renderPairResult(outcome: PairingOutcome): HTMLElement {
    const host = element("div", "pair-screen");
    host.append(element("header", "pair-bar"));
    const block = element("div", "pair__result");
    block.append(
      element(
        "p",
        "pair__summary",
        t("서버 {count}대를 등록했습니다 · 기기 키 {algorithm}", {
          count: outcome.adopted.length,
          algorithm: outcome.key_algorithm,
        }),
      ),
    );

    // Revoking needs this value, so the screen keeps it: `hmux pair revoke <id>`
    // on the laptop.
    block.append(
      element(
        "p",
        "form__hint",
        t("기기 id {id} — 노트북에서 `hmux pair revoke`에 씁니다", {
          id: outcome.device_id,
        }),
      ),
    );

    const list = element("ul", "list");
    for (const server of outcome.adopted) {
      const item = element("li", "list__item");
      const summary = element("div", "list__open");
      summary.append(element("span", "list__label", server.label));
      summary.append(element("span", "list__endpoint", formatEndpoint(server)));
      const note = confinementNote(server);
      if (note) summary.append(element("span", "list__note", t(note)));
      item.append(summary);
      list.append(item);
    }
    block.append(list);

    // A server the laptop could not install into, or could install into without
    // this device being able to pin its host key, is named. Dropping it quietly
    // hides the very machine the person walked to the desk for.
    if (outcome.refused.length > 0) {
      block.append(
        element(
          "p",
          "failures__title",
          t("이 기기가 쓸 수 없는 서버 {count}대", {
            count: outcome.refused.length,
          }),
        ),
      );
      const refused = element("ul", "failures__list");
      for (const server of outcome.refused) {
        const item = element("li", "failures__item");
        item.append(
          element("span", "failures__server", `${server.label} (${server.host}:${server.port})`),
        );
        item.append(element("span", "failures__detail", server.detail));
        refused.append(item);
      }
      block.append(refused);
    }

    const done = element(
      "button",
      "pair-button pair-button--solid pair-button--block",
      t("세션 보기"),
    );
    done.type = "button";
    done.addEventListener("click", nativeBack.bind(() => {
      // Home: the servers just adopted are rows there, and the census fills in
      // each row's session count. What the pairing produced should be visible
      // on one screen.
      setState({ screen: { kind: "home" } });
      void refresh();
      void census();
    }));
    block.append(done);
    host.append(block);
    return host;
  }

  // ------------------------------------------------------------------- 서버

  /**
   * Where keyboard focus lands after a settings redraw: `setState` replaces
   * the tree, so the row that had focus is detached. `checked-choice` is the
   * choice screen's checked row; `row` is a settings row by its stable id.
   */
  type SettingsRefocus = { kind: "checked-choice" } | { kind: "row"; id: string };

  function refocusSettings(refocus: SettingsRefocus | undefined): void {
    if (!refocus) return;
    if (refocus.kind === "row") {
      settingsRow(refocus.id)?.focus();
      return;
    }
    view.querySelector<HTMLButtonElement>('.settings-choice__row[aria-checked="true"]')?.focus();
  }

  /** The refocus a settings row earns: only when it holds focus before the write. */
  function rowRefocus(id: string): SettingsRefocus | undefined {
    return document.activeElement === settingsRow(id) ? { kind: "row", id } : undefined;
  }

  function updateSettings(next: SettingsPreferences, refocus?: SettingsRefocus): void {
    const changedLanguage = next.language !== state.settings.language;
    const changedAlerts =
      next.approvalBiometric !== state.settings.approvalBiometric ||
      next.alertDetails !== state.settings.alertDetails;
    saveSettingsPreferences(next);
    setState({ settings: next });
    if (changedLanguage) syncPush();
    if (changedLanguage || changedAlerts) void syncAlertActions(state.settings, ipc.pushAlertActions);
    refocusSettings(refocus);
  }

  /** A choice made from the keyboard keeps focus on the checked row. */
  const choiceRefocus = (viaKeyboard: boolean): SettingsRefocus | undefined =>
    viaKeyboard ? { kind: "checked-choice" } : undefined;

  function renderSettingsChoice(
    page: Extract<Screen, { kind: "settings-choice" }>["page"],
  ): HTMLElement {
    const back = nativeBack.bind(() => setState({ screen: { kind: "settings" } }));
    if (page === "language") {
      const systemLanguage = languageName(resolveSettingsLanguage("auto"));
      return renderSettingsChoiceScreen<SettingsPreferences["language"]>({
        title: "언어",
        options: [
          {
            value: "auto",
            label: "자동",
            detail: t("시스템 언어 따름 · {language}", {
              language: systemLanguage,
            }),
            selected: state.settings.language === "auto",
          },
          {
            value: "ko",
            label: "한국어",
            selected: state.settings.language === "ko",
          },
          {
            value: "en",
            label: "English",
            selected: state.settings.language === "en",
          },
        ],
        back,
        select: (language, viaKeyboard) =>
          updateSettings({ ...state.settings, language }, choiceRefocus(viaKeyboard)),
      });
    }
    if (page === "notifications") {
      return renderSettingsChoiceScreen<SettingsPreferences["notifications"]>({
        title: "알림",
        options: [
          {
            value: "all",
            label: "모두",
            detail: "승인, 작업 완료, 에이전트 메시지를 알립니다",
            selected: state.settings.notifications === "all",
          },
          {
            value: "approvals",
            label: "승인만",
            detail: "에이전트가 승인을 기다릴 때만 알립니다",
            selected: state.settings.notifications === "approvals",
          },
          {
            value: "off",
            label: "끔",
            detail: "알리지 않습니다",
            selected: state.settings.notifications === "off",
          },
        ],
        note: notificationNote(),
        back,
        select: (notifications, viaKeyboard) => {
          const refocus = choiceRefocus(viaKeyboard);
          updateSettings({ ...state.settings, notifications }, refocus);
          // Choosing again is the retry after `alerts.askOnce`, or the first
          // ask on a phone with no computer yet.
          if (notifications !== "off") {
            void notificationPermission(true).then((permission) => {
              syncPush();
              // Redraws only on a change, and keeps the row a keyboard
              // reached: the second draw must not drop what the first placed.
              if (state.notificationPermission === permission) return;
              setState({ notificationPermission: permission });
              refocusSettings(refocus);
            });
          } else {
            syncPush();
          }
        },
      });
    }
    if (page === "font-size") {
      return renderSettingsChoiceScreen<SettingsPreferences["fontSize"]>({
        title: "글꼴 크기",
        options: ([11, 12, 13, 14, 15] as const).map((fontSize) => ({
          value: fontSize,
          label: String(fontSize),
          selected: state.settings.fontSize === fontSize,
        })),
        note: "터미널 본문에 적용됩니다.",
        back,
        select: (fontSize, viaKeyboard) =>
          updateSettings({ ...state.settings, fontSize }, choiceRefocus(viaKeyboard)),
      });
    }
    return renderSettingsChoiceScreen<SettingsPreferences["scrollSpeed"]>({
      title: "스크롤",
      options: [
        {
          value: "slow",
          label: "느리게",
          selected: state.settings.scrollSpeed === "slow",
        },
        {
          value: "normal",
          label: "보통",
          selected: state.settings.scrollSpeed === "normal",
        },
        {
          value: "fast",
          label: "빠르게",
          selected: state.settings.scrollSpeed === "fast",
        },
      ],
      note: "터미널을 손가락으로 넘기는 동안의 속도에 적용됩니다. 손을 뗀 뒤의 관성은 시스템이 정합니다.",
      back,
      select: (scrollSpeed, viaKeyboard) =>
        updateSettings({ ...state.settings, scrollSpeed }, choiceRefocus(viaKeyboard)),
    });
  }

  async function resetDevice(): Promise<void> {
    if (state.screen.kind !== "settings" || state.screen.reset === "busy") return;
    connectionEpoch += 1;
    setState({
      screen: { kind: "settings", reset: "busy" },
      censusBusy: false,
      banner: undefined,
    });
    const here = trackScreen();
    try {
      await ipc.resetDevice();
    } catch (error) {
      // A failed reset leaves the phone exactly as it was: the local stores
      // below are cleared only once the Rust side has forgotten its half.
      setState({ screen: here() ? { kind: "settings" } : state.screen, banner: describeError(error) });
      if (here()) queueMicrotask(() => settingsRow("reset")?.focus());
      return;
    }
    forgetEverything();
    setState({
      screen: { kind: "home" },
      hubs: [],
      hubLayouts: {},
      hubSessions: {},
      hubErrors: {},
      servers: [],
      serverListings: {},
      reports: undefined,
      hostChecks: {},
      checkingHost: undefined,
      banner: undefined,
      settings: DEFAULT_SETTINGS_PREFERENCES,
      commands: [],
      tray: keyTray.DEFAULT_GROUP,
      panel: "none",
      armed: undefined,
    });
  }

  /**
   * Asks the device what it can check its owner with, once a run, when the
   * settings screen is first drawn. The row reads as unavailable until it lands.
   */
  let probingBiometry = false;
  function probeBiometryOnce(): void {
    if (state.biometry !== undefined || probingBiometry) return;
    probingBiometry = true;
    void biometricBridge()
      .then(probeBiometry, () => "unavailable" as const)
      .then((biometry) => {
        probingBiometry = false;
        setState({ biometry });
      });
  }

  /**
   * Reads the permission state whenever the settings screen is drawn, so a
   * refusal — or an allowance made in the system settings while the app was
   * away — reaches the row without a restart. Only reads; the system sheet
   * belongs to a choice. Redraws only on a change, or the redraw would probe again.
   */
  let probingNotifications = false;
  function probeNotificationPermission(): void {
    if (state.settings.notifications === "off" || probingNotifications) return;
    probingNotifications = true;
    void notificationPermission(false).then((permission) => {
      probingNotifications = false;
      if (state.notificationPermission !== permission) {
        setState({ notificationPermission: permission });
        syncPush();
      }
    });
  }

  /** A settings row by its stable id — where focus returns after a dialog on that row closes. */
  function settingsRow(id: string): HTMLButtonElement | null {
    return view.querySelector<HTMLButtonElement>(`.settings__row[data-row="${id}"]`);
  }

  /**
   * Hands a link to the system browser and, if that fails, says so where the
   * person is looking — the opener names the reason (a scope miss reads
   * "Not allowed to open url …"), and hiding it would leave a tap that does nothing.
   */
  async function openLink(url: string): Promise<void> {
    const failure = await openExternal(url);
    if (failure) setState({ banner: t("링크를 열지 못했습니다: {message}", { message: failure }) });
  }

  function renderSettings(): HTMLElement {
    const hosts = state.servers.map((server) => server.label);
    return renderSettingsScreen(
      {
        computers: sortHubs(state.hubs).map(hubTitle),
        hosts,
        preferences: state.settings,
        keyStripCount: keyTray.groupKeys(state.tray).length,
        commandCount: state.commands.length,
        biometry: state.biometry ?? "unavailable",
        // Drawn as granted until the probe answers: the row warns only on a known state.
        notificationPermission: state.notificationPermission ?? "granted",
      },
      {
        back: nativeBack.bind(() => setState({ screen: { kind: "home" } })),
        openComputers: () => setState({ screen: { kind: "computers" } }),
        openHosts: () => setState({ screen: { kind: "servers" } }),
        resetDevice: () => setState({ screen: { kind: "settings", reset: "confirm" } }),
        openLanguage: () => setState({ screen: { kind: "settings-choice", page: "language" } }),
        openNotifications: () =>
          setState({
            screen: { kind: "settings-choice", page: "notifications" },
          }),
        openFontSize: () => setState({ screen: { kind: "settings-choice", page: "font-size" } }),
        openScroll: () => setState({ screen: { kind: "settings-choice", page: "scroll" } }),
        clearCommands: () => setState({ screen: { kind: "settings", clearCommands: "confirm" } }),
        openKeyStrip: () =>
          setState({
            screen: { kind: "key-strip", returnTo: { kind: "settings" } },
          }),
        openLink: (url) => void openLink(url),
        toggleHaptics: () => {
          const haptics = !state.settings.haptics;
          updateSettings({ ...state.settings, haptics }, rowRefocus("haptics"));
          // The one preview a setting with no visible effect can give.
          keyTapFeedback(haptics);
        },
        toggleApprovalBiometric: () => void toggleApprovalBiometric(),
        // A plain tap, unlike the Face ID gate: whoever can flip it already
        // holds the open app, which shows the same agents and requests.
        toggleAlertDetails: () =>
          updateSettings(
            { ...state.settings, alertDetails: !state.settings.alertDetails },
            rowRefocus("alert-details"),
          ),
      },
    );
  }

  /**
   * Arming and disarming the gate both go through the sheet: if turning it
   * off were a plain tap, the lock would remove itself for whoever holds the
   * phone.
   */
  async function toggleApprovalBiometric(): Promise<void> {
    const current = state.settings.approvalBiometric;
    const refocus = rowRefocus("face-id");
    const check = await confirmOwner(
      await biometricBridge(),
      t(
        current
          ? "settings.security.disableApprovalBiometricReason"
          : "settings.security.enableApprovalBiometricReason",
      ),
    );
    if (check === "passed") {
      updateSettings({ ...state.settings, approvalBiometric: !current }, refocus);
      return;
    }
    if (check === "cancelled") return;
    if (check === "no_passcode") return setState({ biometry: "unavailable" }); // Android says so only here
    setState({ banner: t("settings.security.biometricFailed") });
  }

  /**
   * Adding a host by hand, and reaching it.
   *
   * The save is what proves the address answers — there is nothing to check
   * before it, because the host key this phone will pin is the host's to give.
   * A failure stays on the screen as the frame's card (3177:82150) rather than
   * the app's banner: the fix is in the fields under it or on the host, and a
   * banner at the top would read as a fact about the screen.
   */
  function renderSshHostAdd(
    screen: Extract<Screen, { kind: "ssh-host-add" }>,
  ): HTMLElement {
    const returnTo: Screen = screen.returnTo ?? { kind: "servers" };
    const here = trackScreen();
    return renderSshHostAddScreen(
      { form: screen.form, saving: screen.saving, failure: screen.failure },
      {
        back: nativeBack.bind(() => setState({ screen: returnTo }), screen.saving),
        importKey: () => pickPrivateKey(),
        // Recorded, not rendered — a render between two keystrokes replaces the
        // field being typed into. The failure goes with the same keystroke: it
        // was about the address as it stood, and that is what is changing.
        edit: (form) => { if (here()) writeState({ screen: { ...screen, form, failure: undefined } }); },
        save: (form) => void addSshHost({ ...screen, form }, returnTo),
      },
    );
  }

  /**
   * The system file picker, and the one file it grants.
   *
   * A failed read is a banner rather than the form's card: the card is about
   * reaching the host, and this did not get that far — the file is the thing
   * that was wrong.
   */
  async function pickPrivateKey(): Promise<
    { privateKeyPem: string; fileName: string } | undefined
  > {
    try {
      const { open } = await import("@tauri-apps/plugin-dialog");
      const path = await open({ multiple: false, directory: false });
      if (typeof path !== "string") return undefined;
      const privateKeyPem = await ipc.readSshPrivateKey(path);
      return { privateKeyPem, fileName: path.split("/").pop() ?? path };
    } catch (error) {
      setState({ banner: describeError(error) });
      return undefined;
    }
  }

  async function addSshHost(
    screen: Extract<Screen, { kind: "ssh-host-add" }>,
    returnTo: Screen,
  ): Promise<void> {
    const fields = sshHostFields(screen.form);
    if (!fields || screen.saving) return;
    const here = trackScreen();
    setState({ screen: { ...screen, saving: true, failure: undefined } });
    try {
      const { auth, ...rest } = fields;
      const id = crypto.randomUUID();
      const added = await ipc.addSshHost({
        id,
        ...rest,
        // The file name is the screen's business, not the host's.
        auth:
          auth.kind === "imported"
            ? { kind: "imported", privateKeyPem: auth.privateKeyPem }
            : auth,
      });
      // Keep the new host. Only its original form may open the key screen.
      const showKey = here() && auth.kind === "device";
      setState({
        screen: showKey
          ? { kind: "keys", serverId: id, drafts: EMPTY_HOST_KEYS_DRAFT, returnTo }
          : here() ? returnTo : state.screen,
        servers: sortServers(added.listing.servers),
        banner: undefined,
      });
      if (showKey) readPublicKey(id);
      void census();
    } catch (error) {
      if (!here()) return;
      setState({
        screen: {
          ...screen,
          saving: false,
          failure: {
            title: t("{label}에 연결할 수 없음 — 포트 {port} 응답 없음", {
              label: fields.label,
              port: String(fields.port),
            }),
            detail: t("호스트가 켜져 있는지, 공개 키가 등록됐는지 확인하세요."),
          },
        },
        // 카드가 무엇이 잘못됐는지 말하고, 배너는 그것이 정확히 무엇이었는지
        // 말한다 — 포트가 닫힌 것과 키가 거부된 것은 고치는 곳이 다르다.
        banner: describeError(error),
      });
    }
  }

  function renderServers(): HTMLElement {
    return renderHostListScreen(
      {
        hosts: state.servers.map((server) => ({
          id: server.id, label: server.label, endpoint: formatEndpoint(server), disconnected: hostDown(state, server.id),
        })),
      },
      {
        back: nativeBack.bind(() => setState({ screen: { kind: "settings" } })),
        open: openHostDetail,
        add: () => setState({ screen: { kind: "ssh-host-add", form: EMPTY_SSH_HOST_FORM } }),
      },
    );
  }

  /**
   * One host's detail, and the check that tells whether it answers.
   *
   * No check for a row without a pin: the relay refuses to dial without one,
   * so the 5 s retry loop would only ever fail, and the status line already
   * says why.
   */
  function openHostDetail(id: string, returnTo?: Screen): void {
    const server = state.servers.find((candidate) => candidate.id === id);
    if (!server) return;
    setState({
      screen: { kind: "form", draft: entryToDraft(server), returnTo },
    });
    if (server.host_key_fingerprint.trim() === "") return;
    const check = state.hostChecks[id];
    if (!check) void checkHost(id);
    else if (!check.reachable) scheduleHostRetry(id);
  }

  /**
   * 설정 › 호스트 › SSH 키. The public key is read back from the stored
   * private key rather than carried anywhere: the key is one fact with one
   * owner, and a copy kept beside it could only agree or lie.
   */
  function openHostKeys(id: string, returnTo?: Screen): void {
    setState({ screen: { kind: "keys", serverId: id, drafts: EMPTY_HOST_KEYS_DRAFT, returnTo } });
    readPublicKey(id);
  }

  /**
   * Reads the public half of the stored attach key into the keys screen —
   * when it opens, and again after a save replaces that key, so the line on
   * screen is always the key the phone dials with.
   */
  function readPublicKey(id: string): void {
    void ipc.serverPublicKey(id).then(
      (publicKey) => {
        if (state.screen.kind !== "keys" || state.screen.serverId !== id) return;
        setState({ screen: { ...state.screen, publicKey } });
      },
      (error) => {
        if (state.screen.kind !== "keys" || state.screen.serverId !== id) return;
        setState({ screen: { ...state.screen, publicKeyFailure: describeError(error) } });
      },
    );
  }

  /** Recorded, not rendered: a redraw between two keystrokes would replace the textarea. */
  function editKeysDraft(id: string, role: KeyRole, text: string): void {
    if (state.screen.kind !== "keys" || state.screen.serverId !== id) return;
    writeState({ screen: { ...state.screen, drafts: withDraft(state.screen.drafts, role, text) } });
  }

  async function copyPublicKey(id: string): Promise<void> {
    if (state.screen.kind !== "keys" || state.screen.serverId !== id) return;
    const line = state.screen.publicKey;
    if (line === undefined || !(await copyText(line))) return;
    if (state.screen.kind !== "keys" || state.screen.serverId !== id) return;
    setState({ screen: { ...state.screen, copied: true }, banner: undefined });
  }

  async function saveHostKey(id: string, role: KeyRole): Promise<void> {
    if (state.screen.kind !== "keys" || state.screen.serverId !== id) return;
    const pem = state.screen.drafts[role];
    try {
      const listing = await ipc.saveIdentity(id, role, pem);
      const screen = state.screen;
      const onKeys = screen.kind === "keys" && screen.serverId === id;
      // A saved attach key is a different key from the one whose public half
      // is on screen: that line — and its 복사됨 — go, and the new one is read.
      const rereadPublicKey = onKeys && role === "attach";
      setState({
        servers: sortServers(listing.servers),
        screen: onKeys
          ? {
              ...screen,
              drafts: clearDraft(screen.drafts, role),
              ...(rereadPublicKey
                ? { publicKey: undefined, publicKeyFailure: undefined, copied: undefined }
                : {}),
            }
          : screen,
        banner: undefined,
      });
      if (rereadPublicKey) readPublicKey(id);
    } catch (error) {
      setState({ banner: describeError(error) });
    }
  }

  /**
   * 호스트 제거, once confirmed or when no confirmation is due.
   *
   * The epoch bump is what stops a census or check already in flight from
   * writing this host back after the delete; the reset flow does the same.
   */
  async function removeHost(draft: ServerDraft): Promise<void> {
    if (!draft.id) return;
    if (state.screen.kind === "form" && state.screen.remove === "busy") return;
    if (hostRetryTimer !== undefined) window.clearTimeout(hostRetryTimer);
    hostRetryTimer = undefined;
    connectionEpoch += 1;
    const epoch = connectionEpoch;
    setState({
      screen:
        state.screen.kind === "form" && state.screen.remove
          ? { ...state.screen, remove: "busy" }
          : state.screen,
      checkingHost: draft.id,
      censusBusy: false,
    });
    const here = trackScreen();
    try {
      const listing = await ipc.deleteServer(draft.id);
      if (epoch !== connectionEpoch) return;
      setState({
        screen: here() ? { kind: "servers" } : state.screen,
        servers: sortServers(listing.servers),
        checkingHost: undefined,
        reports: state.reports?.filter((report) => report.server_id !== draft.id),
        serverListings: Object.fromEntries(
          Object.entries(state.serverListings).filter(([id]) => id !== draft.id),
        ),
        hostChecks: Object.fromEntries(
          Object.entries(state.hostChecks).filter(([id]) => id !== draft.id),
        ),
        banner: undefined,
      });
    } catch (error) {
      if (epoch !== connectionEpoch) return;
      setState({
        screen:
          here() && state.screen.kind === "form" && state.screen.remove
            ? { ...state.screen, remove: undefined }
            : state.screen,
        checkingHost: undefined,
        banner: describeError(error),
      });
    }
  }

  /**
   * 잊기 on a paired computer.
   *
   * The epoch bump comes first: the census snapshots `state.hubs` when it
   * starts and writes that computer's sessions back under the epoch guard
   * alone, so a forget without the bump gets its sessions resurrected by an
   * answer already on the way. The store snapshot is the authority on the
   * list afterwards — `refreshHubs` reads it rather than filtering locally.
   */
  async function forgetHub(id: string): Promise<void> {
    if (state.screen.kind !== "computers" || !state.screen.forget || state.screen.forget.busy) {
      return;
    }
    connectionEpoch += 1;
    setState({ screen: { kind: "computers", forget: { id, busy: true } }, censusBusy: false });
    const here = trackScreen();
    try {
      await ipc.hubForget(id);
      const { [id]: _forgotten, ...hubSessions } = state.hubSessions;
      setState({ hubSessions });
      await refreshHubs();
      if (here()) setState({ screen: { kind: "computers" }, banner: undefined });
    } catch (error) {
      setState({ screen: here() ? { kind: "computers" } : state.screen, banner: describeError(error) });
    }
  }

  function scheduleHostRetry(id: string): void {
    if (hostRetryTimer !== undefined) window.clearTimeout(hostRetryTimer);
    hostRetryTimer = window.setTimeout(() => {
      hostRetryTimer = undefined;
      if (state.screen.kind === "form" && state.screen.draft.id === id) void checkHost(id);
    }, 5_000);
  }

  async function checkHost(id: string): Promise<void> {
    if (state.checkingHost === id) return;
    if (hostRetryTimer !== undefined) window.clearTimeout(hostRetryTimer);
    hostRetryTimer = undefined;
    const epoch = connectionEpoch;
    setState({ checkingHost: id });
    let reachable = true;
    try {
      await ipc.discoverSessions(id);
    } catch {
      reachable = false;
    }
    if (epoch !== connectionEpoch) return;
    setState({
      checkingHost: undefined,
      hostChecks: {
        ...state.hostChecks,
        [id]: { reachable, checkedAt: Date.now() },
      },
    });
    if (!reachable) scheduleHostRetry(id);
  }

  async function persistServerDraft(next: ServerDraft, returnTo: Screen): Promise<void> {
    const normalized = {
      ...next,
      label: next.label.trim() || next.host.trim(),
    };
    const result = draftToEntry(normalized, () => crypto.randomUUID());
    if (!result.ok) {
      // The detail screen has no field for the fingerprint, so a malformed
      // stored pin is the one error it cannot show inline — the banner says it.
      const first = result.errors[0];
      setState({
        screen: { kind: "form", draft: next, returnTo },
        banner: first ? errorText(first) : state.banner,
      });
      return;
    }
    if (hostRetryTimer !== undefined) window.clearTimeout(hostRetryTimer);
    hostRetryTimer = undefined;
    connectionEpoch += 1;
    const epoch = connectionEpoch;
    setState({
      screen:
        state.screen.kind === "form" ? { ...state.screen, draft: next } : state.screen,
      checkingHost: result.entry.id,
      censusBusy: false,
    });
    const here = trackScreen();
    try {
      const listing = await ipc.saveServer(result.entry, serverLabelEdit(next));
      if (epoch !== connectionEpoch) return;
      setState({
        screen: here() ? returnTo : state.screen,
        servers: sortServers(listing.servers),
        checkingHost: undefined,
        reports: state.reports?.filter((report) => report.server_id !== result.entry.id),
        // Forget what it listed too. A server the user just edited away must
        // not keep haunting the list through the memory that exists for
        // servers that are merely quiet.
        serverListings: Object.fromEntries(
          Object.entries(state.serverListings).filter(([id]) => id !== result.entry.id),
        ),
        hostChecks: Object.fromEntries(
          Object.entries(state.hostChecks).filter(([id]) => id !== result.entry.id),
        ),
        banner: undefined,
      });
    } catch (error) {
      if (epoch !== connectionEpoch) return;
      setState({ checkingHost: undefined, banner: describeError(error) });
    }
  }

  /**
   * 그 상자에서 세션 하나를 시작하고, 되면 바로 붙는다.
   *
   * 노트북을 거치지 않는다 — 폰은 이 상자에 SSH 로 직접 닿고, 시작만 노트북을
   * 거치던 것은 게이트웨이가 강제 명령 키의 생성을 거절했기 때문이다. 운영자가
   * 그 줄에 `--allow-create` 를 켜면 열린다.
   *
   * 거절은 배너로 그대로 보여준다. 가장 흔한 거절이 "켜지 않았다"이고, 그
   * 문장이 어느 플래그인지 말하므로 우리 말로 바꿔 적으면 정보가 준다.
   */
  async function startSessionOn(draft: ServerDraft): Promise<void> {
    const serverId = draft.id;
    if (!serverId || state.startingServer) return;
    setState({ startingServer: serverId, banner: undefined });
    const here = trackScreen();
    try {
      const outcome = await ipc.sshCreateSession(serverId);
      if (!outcome.started || !outcome.session) {
        setState({
          startingServer: undefined,
          banner: outcome.detail ?? t("이 서버에서 세션을 시작하지 못했습니다"),
        });
        return;
      }
      setState({ startingServer: undefined });
      if (!here()) return;
      // The new session stands on the Work list, and back goes there, as from every terminal (#3089).
      await openSession({ kind: "ssh", id: serverId, label: draft.label || draft.host }, outcome.session, { kind: "sessions" });
    } catch (error) {
      setState({ startingServer: undefined, banner: describeError(error) });
    }
  }

  function renderForm(draft: ServerDraft, returnTo: Screen = { kind: "servers" }): HTMLElement {
    const id = draft.id ?? "";
    const check = state.hostChecks[id];
    // Checking first: a save in flight must never read as unpinned.
    const status =
      state.checkingHost === id
        ? "checking"
        : draft.hostKeyFingerprint.trim() === ""
          ? "unpinned"
          : check?.reachable
            ? "connected"
            : check
              ? "retrying"
              : "checking";
    return renderHostDetailScreen(
      {
        draft,
        status,
        checkedAt: check?.checkedAt,
        starting: state.startingServer === id,
      },
      {
        back: nativeBack.bind(() => setState({ screen: returnTo })),
        save: (next) => void persistServerDraft(next, returnTo),
        retry: () => void checkHost(id),
        startSession: () => void startSessionOn(draft),
        openKeys: () => openHostKeys(id, returnTo),
        // A paired entry asks first: its key was installed by the laptop and
        // cannot be put back from here. One typed in can be typed in again.
        remove: () => {
          if (draft.paired && state.screen.kind === "form") {
            setState({ screen: { ...state.screen, remove: "confirm" } });
            return;
          }
          void removeHost(draft);
        },
      },
    );
  }


  // ----------------------------------------------------------------- 터미널

  /** Answers a Needs you card, past its own approval sheet. */
  async function answerHomeCard(card: NeedsYouCard, picked: HomeAnswer): Promise<void> {
    const landed = await answerHomeApproval(card, picked, {
      answers: () => state.homeApprovals,
      update: (homeApprovals) => !disposed && setState({ homeApprovals }),
      gate: homeGate,
    });
    if (landed && !disposed) void readHubs({ fresh: true });
  }

  /** Whose chat a session screen shows, or none for a terminal-only session. */
  function chatKeyOf(screen: Pick<Extract<Screen, { kind: "terminal" }>, "source" | "session"> | undefined): string | undefined {
    if (!screen) return undefined;
    const { source, session } = screen;
    return source.kind === "hub"
      ? queueKey(source.id, source.boxId, session.workspace_id, session.session_id)
      : serverQueueKey(source.id, session.workspace_id, session.session_id);
  }

  /** How this session's chat reads and writes: through the computer, or the server itself. */
  function chatChannel(
    screenState: Extract<Screen, { kind: "terminal" }>,
    key: string,
  ): Pick<
    ChatViewOptions,
    "fetch" | "send" | "promptWhileWorking" | "pictures" | "backgroundWork" | "answerApproval" | "answerQuestion" | "readImage" | "watch" | "follow"
  > {
    const { source, session } = screenState;
    if (source.kind === "hub") {
      const target = { boxId: source.boxId, workspaceId: session.workspace_id, sessionId: session.session_id };
      return {
        fetch: after => ipc.hubConversationTranscript(source.id, target, after, CHAT_TRANSCRIPT_LIMIT),
        readImage: (conversationId, image) => ipc.hubConversationImage(source.id, target, conversationId, image),
        // Only a computer that follows this session's transcript is watched.
        ...((session as Partial<HubProbeSession>).chat_watch === true
          ? { watch: (onNotice) => ipc.hubConversationWatch(source.id, target, onNotice) }
          : {}),
        // Only a computer that lists background work for this session is asked.
        ...((session as Partial<HubProbeSession>).background_work === true
          ? { backgroundWork: () => ipc.hubAgentBackgroundWork(source.id, target) }
          : {}),
        ...hubChatAnswers(session, source.id, target, () => approvalGate, homeGate),
        send: (text, prompt, pictures) =>
          ipc.hubAgentPrompt(source.id, target, text, prompt.terminalEpoch, prompt.conversationId, pictures),
        // A prompt during a turn, and pictures, only where the computer takes them.
        ...hubChatOffers(session as Partial<HubProbeSession>),
      };
    }
    // The server is asked by the exact fence, read from the screen each time.
    return serverChatChannel(source.id, () =>
      state.screen.kind === "terminal" && chatKeyOf(state.screen) === key ? state.screen.session : session,
    );
  }

  /** The chat of this session screen, created on first use and kept across renders. */
  function chatFor(screenState: Extract<Screen, { kind: "terminal" }>): ChatController | undefined {
    const key = chatKeyOf(screenState);
    if (key === undefined) return undefined;
    if (chat && chatKey === key) return chat;
    chat?.dispose();
    const created = createChatView({
      queueKey: key,
      ...chatSession(screenState.session),
      ...chatChannel(screenState, key),
      copyText,
      openTerminal: () => switchSessionView("terminal"),
      holdBack: nativeBack.hold,
      fallBack: fallback => {
        // Said once, in a toast, as the screen goes to the terminal; the chat
        // tab keeps the same line with a way to ask again.
        if (state.screen.kind === "terminal" && chatKeyOf(state.screen) === key) {
          setState({ report: t(FALLBACK_TEXT[fallback]), screen: { ...state.screen, view: "terminal" } });
        }
      },
      storage: typeof localStorage === "undefined" ? undefined : localStorage,
    });
    chat = created;
    chatKey = key;
    const runtime = state.terminalRuntime;
    if (runtime && runtime.attachmentId === screenState.attached.terminal.attachment_id) {
      created.observe(runtime.runtime);
    }
    return created;
  }


  function switchSessionView(next: SessionView): void {
    if (state.screen.kind !== "terminal" || state.screen.view === undefined) return;
    if (state.screen.view === next) return;
    // Put the keyboard and any drawer away: neither belongs to the other view.
    lowerKeyboard();
    setState({ screen: { ...state.screen, view: next }, panel: "none", armed: undefined });
  }

  const terminalKey = ({ source, session }: Pick<Extract<Screen, { kind: "terminal" }>, "source" | "session">) => JSON.stringify([source.id, session.session_id]);
  const terminalBack = (to: Screen) => () => leaveForHomeAction(() => setState({ screen: to, panel: "none", armed: undefined }));

  /** 그림은 `sessionScreen`이 그리고 여기는 배선만 한다. */
  function renderTerminal(screenState: Extract<Screen, { kind: "terminal" }>): HTMLElement {
    const { source, session, attached, returnTo } = screenState;
    const attachmentId = attached.terminal.attachment_id;
    const canInput = () =>
      attached.role === "controller" && liveAttachment(state.screen) === attachmentId &&
      state.terminalUnavailable?.attachmentId !== attachmentId;

    const back = terminalBack(returnTo);
    return renderSessionScreen(
      {
        machineLabel: source.label,
        waiting: listWaiting(screenState),
        trail: sessionTrail(session.session_id),
        branch: currentBranch(session.session_id),
        ...(screenState.watchReason === undefined ? {} : { watchReason: screenState.watchReason }),
        session, attached,
        limitResetsAtMs: sessionLimitResetMs(state.hubSessions, session.session_id),
        runtime: state.terminalRuntime?.attachmentId === attachmentId
          ? state.terminalRuntime.runtime : undefined,
        unavailable: state.terminalUnavailable?.attachmentId === attachmentId
          ? state.terminalUnavailable.detail : undefined,
        panel: state.panel,
        tray: keyTray.groupKeys(state.tray),
        armed: state.armed,
        history: state.commands,
        opening: state.opening,
        haptics: state.settings.haptics,
        ...(screenState.view === undefined ? {} : { view: screenState.view }),
      },
      {
        back: nativeBack.bind(() => { if (!slide.from(screenState)) void back(); }),
        transcript: stage => transcriptHost(attached, session, stage),
        chat: container => mountComposer(container, chatFor(screenState)),
        switchView: next => switchSessionView(next),
        enableInput: () => {
          void openSession(source, session, returnTo, "reconnect");
        },
        press: (keyId) => {
          if (!canInput()) return;
          const outcome = pressKey(keyId, state.armed);
          sendPress(outcome);
          if (outcome.armed === state.armed) return;
          // Painted, not rendered: a render replaces the tree, and the field
          // holding the OS keyboard up goes with it. Arming Ctrl is a press
          // somebody makes *while* typing, so it must not put the keys away.
          writeState({ armed: outcome.armed });
          paintArmedKey(document, outcome.armed);
        },
        type: (text) => {
          if (canInput()) sendText(text);
        },
        paste: content => { if (canInput()) return surface?.paste(content); },
        nativeKey: (event) => {
          if (canInput()) sendNativeKey(event);
        },
        draft: () => commandDraft,
        submit: () => {
          if (!canInput()) return;
          sendEnter();
        },
        runCommand: (text) => {
          if (canInput()) sendLine(text);
        },
        togglePanel: (panel) => openTrayPanel(state.panel === panel ? "none" : panel),
        openSourceControl: () => {
          // 이 줄이 어느 목록에서 왔는지가 아니라, 이 세션을 아는 컴퓨터가
          // 누구인지로 정한다.
          const hubId =
            hubKnowing(Object.values(state.hubSessions), session.session_id) ??
            (source.kind === "hub" ? source.id : undefined);
          // 이 줄이 아는 상자를 그대로 들고 간다.
          //
          // 허브 줄도 어느 상자인지 이미 안다 — `box_id` 는 노트북이 그 호스트에
          // 붙인 id 이고, 페어링이 폰의 `ServerEntry.id` 로 **같은 값**을 넣어
          // 준다(`inventory.rs` → `pairing.rs`). 그래서 노트북이 "그 세션은 다른
          // 컴퓨터에서 돈다" 고 답할 때 물어볼 상자는 이미 이 줄에 있다. 이걸
          // 화면에서 버리면 그 폴백은 영영 걸리지 않는다.
          //
          // 조사 목록을 뒤지지 않는 이유: 이 값은 줄을 만들 때 확정됐고,
          // 목록은 낡을 수 있다. 워크스페이스 id 는 그 목록이 준 값을 쓴다.
          const ask = {
            serverId: source.kind === "ssh" ? source.id : source.boxId,
            workspaceId: session.workspace_id,
            label: source.label,
          };
          const screen: Extract<Screen, { kind: "source-control" }> = {
            kind: "source-control",
            title: sessionTitle(session),
            ...(hubId === undefined ? {} : { hubId }),
            ask,
            sessionId: session.session_id,
            changes: { kind: "loading" },
            returnTo: state.screen,
          };
          setState({ screen });
          void loadChanges(screen);
        },
      },
    );
  }

  /** Put the reset question away, optionally alongside the answer to it. */
  function closeKeyStripConfirm(also: Partial<State> = {}): void {
    if (state.screen.kind !== "key-strip") return;
    setState({ ...also, screen: { ...state.screen, confirm: undefined } });
  }

  function renderKeyStrip(screenState: Extract<Screen, { kind: "key-strip" }>): HTMLElement {
    const { added, scrollTop } = screenState;
    return renderKeyStripScreen(
      { group: state.tray, added, scrollTop },
      {
        back: nativeBack.bind(() => setState({ screen: screenState.returnTo })),
        // Written without a redraw — rebuilding the screen under a scrolling
        // finger is what `writeState` exists to avoid.
        remember: (top) => {
          if (state.screen.kind !== "key-strip") return;
          writeState({ screen: { ...state.screen, scrollTop: top } });
        },
        // Saved before the redraw: the screen's preview *is* the saved strip,
        // and a preview drawn from something not yet written is a second strip.
        // The screen state is read fresh rather than closed over, because
        // `remember` has been writing to it since this screen was drawn.
        edit: (next, justAdded) => {
          if (state.screen.kind !== "key-strip") return;
          keyTray.save(next);
          setState({
            tray: next,
            screen: { ...state.screen, added: justAdded },
          });
        },
        askReset: () => {
          if (state.screen.kind !== "key-strip") return;
          setState({ screen: { ...state.screen, confirm: true } });
        },
      },
    );
  }

  /**
   * Send one typed line and remember it.
   *
   * History records attempts, not delivery acknowledgements. A transport
   * rejection can arrive after recording; that uncertain attempt stays, but
   * reconnecting never runs it again without an explicit history-row press.
   */
  function sendLine(text: string): void {
    const screen = state.screen;
    if (screen.kind !== "terminal") return;
    if (screen.attached.role !== "controller") return;
    const trimmed = text.trim();
    if (trimmed.length === 0) return;
    if (!surface) return;
    sendText(trimmed);
    sendEnter();
  }

  /**
   * Remember a line for the command drawer.
   *
   * Split out of `sendLine` because a line typed on the OS keyboard reaches the
   * session character by character — there is no single send to hang this on,
   * only the Enter that ends it.
   */
  function recordCommand(line: string): void {
    const trimmed = line.trim();
    if (trimmed.length === 0) return;
    const kept = commandHistory.withCommand(state.commands, trimmed, Date.now());
    commandHistory.save(kept);
    // A line is recorded by the Enter that ends it, which is a keystroke —
    // rendering here would replace the field it was typed in and take the
    // keyboard down between one command and the next. Nothing on screen shows
    // the list unless its drawer is open, so only that case redraws.
    writeState({ commands: kept });
    if (state.panel === "history") render();
  }


  /** The approval sheet, as every surface that answers an approval asks it. */
  function newApprovalGate(): ApprovalGate {
    return ownerGate({ enabled: () => state.settings.approvalBiometric, bridge: biometricBridge, say, passWithoutPasscode: true });
  }

  /**
   * The transcript node for this attach, created once and reused.
   *
   * The mount is deferred to a microtask because the surface measures the node
   * to choose a grid, and a node that is not in a laid-out document measures
   * zero.
   */
  function transcriptHost(attached: AttachedSession, session: RemoteSession, stage: HTMLElement): HTMLElement {
    const id = attached.terminal.attachment_id;
    const existing = transcriptNode;
    if (existing && transcriptAttachment === id) {
      terminalPicture.stay(stage);
      if (surface) stage.append(surface.scrollToBottomButton);
      return existing;
    }
    surface?.dispose();
    surface = undefined;
    approvalGate?.reset();
    approvalGate = undefined;
    const host = element("div", "terminal session__terminal");
    transcriptNode = host;
    transcriptAttachment = id;
    if (state.screen.kind === "terminal") terminalPicture.cover(terminalKey(state.screen), stage, host);
    queueMicrotask(() => mountSession(attached, session, host));
    return host;
  }

  function mountSession(
    attached: AttachedSession,
    session: RemoteSession,
    host: HTMLElement,
  ): void {
    const terminal = attached.terminal;
    if (transcriptAttachment !== terminal.attachment_id ||
      liveAttachment(state.screen) !== terminal.attachment_id) return;
    // One gate per attachment: the approval it proves belongs to this agent,
    // and the surface it guards is disposed with the attachment.
    const gate = newApprovalGate();
    approvalGate = gate;
    // Same records, read for what changed while the app was off screen.
    const notifier = createNotificationObserver({
      preference: () => state.settings.notifications,
      hidden: () => state.pushSync?.kind === "unsupported" && document.visibilityState === "hidden",
      muted: () => notificationsMutedFor(Object.values(state.hubSessions), session.session_id),
      session: sessionTitle(session),
      notify: (notification) => void sendLocalNotification(notification),
    });
    surface = mountStructuredTerminal(
      host,
      terminal,
      {
        next: () => ipc.nextTerminalRecord(terminal.attachment_id),
        send: (record) => ipc.sendTerminalRecord(terminal.attachment_id, record),
      },
      {
        writable: attached.role === "controller",
        grantedCapabilities: attached.granted_capabilities,
        pasteActive: () => state.screen.kind === "terminal" && liveAttachment(state.screen) === terminal.attachment_id,
        stageClipboardImage: file => stagePastedImage(file, {
          hubs: Object.values(state.hubSessions), session, terminalEpoch: terminal.terminal_epoch,
          screen: state.screen.kind === "terminal" ? { kind: state.screen.source.kind, id: state.screen.source.id } : undefined,
        }),
        onPasteText: text => { commandDraft += text; },
        onUnavailable: (detail, connectionLost, unconfirmed) => {
          if (transcriptAttachment !== terminal.attachment_id ||
            liveAttachment(state.screen) !== terminal.attachment_id) return;
          gate.reset();
          chat?.observe(undefined);
          setState({ terminalUnavailable: { attachmentId: terminal.attachment_id, detail, connectionLost, unconfirmed } });
          reconnectLostTerminal();
        },
        onAgentRuntimeState: (runtime) => {
          if (transcriptAttachment !== terminal.attachment_id ||
            liveAttachment(state.screen) !== terminal.attachment_id ||
            state.terminalUnavailable?.attachmentId === terminal.attachment_id) return;
          writeState({ terminalRuntime: { attachmentId: terminal.attachment_id, runtime } });
          if (state.screen.kind === "terminal") paintSessionState(view, { session, runtime });
          gate.observe(runtime);
          notifier.observe(runtime);
          if (chatKey !== undefined && chatKey === chatKeyOf(selectedTerminal(state.screen))) {
            chat?.observe(runtime);
          }
        },
        guardInput: gate.admit,
        trackpadDirection: (direction, fast) => showTrackpadDirection(document, direction, fast),
        // Looked up on each tap rather than captured: the tray is redrawn and
        // this surface is not, so a held reference would be to a field that
        // left the tree — and a detached field raises no keyboard.
        focusField: () => {
          const box = document.querySelector<HTMLTextAreaElement>(".tray__box");
          if (!box || box.disabled) return false;
          box.focus();
          return true;
        },
      },
    );
    host.parentElement?.append(surface.scrollToBottomButton);
  }

  function sendText(text: string): void {
    if (!surface) return;
    commandDraft += text;
    surface.sendText(text);
  }

  function sendPress(press: KeyPress): void {
    const intent = press.intent;
    if (!surface || !intent) return;
    if (intent.kind === "text") {
      sendText(intent.text);
      return;
    }
    // `code` is the physical key and therefore the Host's lookup authority;
    // `key` is only the text that key produced.
    sendNativeKey({
      key: intent.key,
      code: intent.code,
      ctrlKey: intent.ctrlKey,
      altKey: intent.altKey,
      shiftKey: intent.shiftKey,
      metaKey: false,
      repeat: false,
      getModifierState: () => false,
    });
  }

  function sendNativeKey(event: Parameters<NonNullable<typeof surface>["sendKey"]>[0]): void {
    if (!surface) return;
    if (!event.ctrlKey && !event.altKey && !event.shiftKey && !event.metaKey) {
      if (event.key === "Enter") { sendEnter(); return; }
      if (event.key === "Backspace") commandDraft = [...commandDraft].slice(0, -1).join("");
    }
    surface.sendKey(event);
  }

  function sendEnter(): void {
    const screen = state.screen;
    if (!surface || screen.kind !== "terminal") return;
    const line = commandDraft;
    commandDraft = "";
    surface.sendKey({
      key: "Enter",
      code: "Enter",
      ctrlKey: false,
      altKey: false,
      shiftKey: false,
      metaKey: false,
      repeat: false,
      getModifierState: () => false,
    });
    if (state.terminalUnavailable?.attachmentId !== screen.attached.terminal.attachment_id) {
      recordCommand(line);
    }
  }

  // 기기를 돌리거나 키보드가 오르내리면 보이는 크기가 바뀐다. 화면 전환마다
  // 붙였다 떼는 대신 앱 수명 동안 하나만 건다 — `surface`가 없으면 아무 일도
  // 하지 않고, 있으면 맞추고 그 결과가 세션까지 간다.
  //
  // `visualViewport`는 키보드가 덮은 높이까지 반영하는 유일한 신호다. iOS에서
  // `window.resize`는 키보드가 올라올 때 오지 않는다.
  /**
   * How tall the part of the page a person can actually see is.
   *
   * The OS keyboard covers the bottom of the window without changing `100vh`,
   * so a screen sized in `vh` puts its tray underneath the keyboard — exactly
   * the row somebody needs while typing. `visualViewport` is the only signal
   * that shrinks with the keyboard.
   *
   * Published as a variable rather than applied to a node so the session
   * screen can use it and every other screen keeps scrolling the document the
   * way it always has.
   */
  const publishViewport = () => {
    const viewport = window.visualViewport;
    if (!viewport) return;
    const root = document.documentElement.style;
    root.setProperty("--app-viewport-height", `${Math.round(viewport.height)}px`);
    // # Why the offset matters as much as the height
    //
    // A page that cannot scroll gives iOS nowhere to put the focused field, so
    // it slides the *visual* viewport over the layout viewport instead. Nothing
    // in the document moves and `scrollY` stays 0, but everything drawn at
    // layout y=0 is now above the visible area — a screen sized to the visible
    // height then ends that far short of the keyboard. That gap is this number.
    root.setProperty("--app-viewport-top", `${Math.round(viewport.offsetTop)}px`);

    // The slide as it stands, which is not the same question as "are the keys
    // up": the drawer hands its space over *while* the keyboard arrives, so it
    // needs the number long before it clears the threshold. `keyboardCoverage`
    // answers the other question, below.
    const slide = window.innerHeight - viewport.height;
    // The tray pill lights one of its three at a time, and the drawer stands
    // in the strip the keyboard is taking. Whoever raises the keyboard wins —
    // the transcript's own field included — so the drawer yields as the
    // keyboard comes, and the model says so the moment it is gone.
    const tray = state.screen.kind === "terminal" && state.panel !== "none";
    if (tray && yieldTrayDrawer(document, slide)) {
      writeState({ panel: "none" });
    }
    const covered = keyboardCoverage();
    keyboardHeight.observe(covered);
    if (covered > 0) {
      document.documentElement.setAttribute("data-keyboard", "on");
      finishHandoverSoon();
    } else {
      document.documentElement.removeAttribute("data-keyboard");
      cancelHandover();
      // The space is free now, so a drawer that was waiting for it opens.
      if (pendingPanel !== undefined) {
        const panel = pendingPanel;
        pendingPanel = undefined;
        setState({ panel });
      }
    }

    // The keys change what stands on the transcript twice over — they cover the
    // window, and the tray above them stops clearing a home indicator they are
    // already covering — and neither goes through a render. Republished after
    // the attribute, so the tray measured here is the one the keys leave.
    publishTranscriptLift(document.documentElement, {
      tray: document.querySelector(".tray"),
      drawer: document.querySelector(".tray__panel"),
      stage: document.querySelector(".session__stage"),
    });
  };
  publishViewport();

  const refit = () => {
    publishViewport();
    sessionCensus.sync();
    // iOS scrolls the window itself to bring a focused field into view. On the
    // session screen there is nothing to bring into view — the layout already
    // shrank to the keyboard — and the leftover scroll is what shows up as the
    // whole page sitting a few dozen pixels too high.
    if (document.documentElement.getAttribute("data-screen") === "session") {
      window.scrollTo(0, 0);
    }
    if (state.screen.kind !== "terminal") return;
    surface?.fit();
  };
  window.addEventListener("resize", refit);
  window.visualViewport?.addEventListener("resize", refit);
  // The visual viewport slides without resizing — that move is the whole of the
  // gap above the keyboard, so it has to be followed too. Through `refit` and
  // not `publishViewport` alone: a slide is where the keyboard is noticed, and
  // noticing it changes the tray's own inset, so the size the session was given
  // is stale from that moment until something else resizes.
  window.visualViewport?.addEventListener("scroll", refit);

  render();
  void (async () => {
    // 컴퓨터 목록이 먼저다. 로컬 파일 하나를 읽는 일이라 즉시 끝나고, 이게
    // 없으면 앱을 켤 때마다 첫 화면이 "컴퓨터를 연결하세요"로 떠서 이미
    // 페어링한 사람이 다시 스캔하러 간다.
    await refreshHubs();
    if (disposed) return;
    await refresh();
    if (disposed) return;
    if (state.servers.length > 0 || state.hubs.length > 0) void census();
    // Alerts come from the Hubs: wait for their read only, which joins census's.
    await readHubs();
    if (disposed) return;
    void syncAlertActions(state.settings, ipc.pushAlertActions);
    try {
      if (state.screen.kind === "home" && opensOnNew(localStorage)) {
        setState({ screen: { kind: "new" } });
        newAgent.open();
      }
    } catch {
      // New itself shows a saved-note read failure when opened. Never erase it.
    }
    // After the first read, so a tap that launched the app finds its row.
    // A shell that cannot listen leaves alerts opening the app as before.
    try {
      await ipc.pushActivations((activation) => void tapAlert(activation));
    } catch {
      return;
    }
  })();
  const dispose = () => {
    if (disposed) return;
    if (pendingHubAttach === sessionOpenGeneration) void leaveTerminal();
    disposed = true;
    nativeBack.dispose();
    alerts.dispose();
    stopAppStore();
    document.removeEventListener("visibilitychange", reconnectLostTerminal);
    window.removeEventListener("online", reconnectLostTerminal);
    connectionEpoch += 1;
    sessionCensus.dispose();
    home.dispose();
    incoming.dispose();
    seenResults.dispose();
    window.removeEventListener("resize", refit);
    window.visualViewport?.removeEventListener("resize", refit);
    window.visualViewport?.removeEventListener("scroll", refit);
    surface?.dispose();
    approvalGate?.reset();
    homeApprovalGate?.reset();
    chat?.dispose();
    chatOnly.dispose();
    clearTimeout(hostRetryTimer);
    cancelHandover();
  };
  import.meta.hot?.dispose(dispose);
  return dispose;
}
