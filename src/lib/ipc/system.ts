// ipc/system — 시스템·provider 유틸(사용량·클립보드·페어링·CLI 브리지 — 추가 분할 후보).
//
// ipc.ts 도메인 분할 1단계(2026-08-01): 내용은 구 src/lib/ipc.ts에서 그대로
// 옮겨졌고, 소비자는 barrel(src/lib/ipc.ts)을 통해 기존 경로를 유지한다.
// invoke 래퍼는 이 디렉토리에만 둔다(architecture fitness 게이트가 강제).

import { invokePageRead } from "./invokePageRead";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import {
	type HubHostAction,
	type HubHostState,
	readHubHostState,
} from "@/lib/hub/hostState";
import type { HubTerminalWidthSnapshot } from "@/lib/hub/terminalWidthStore";
import type { HubAgentRemoveReply } from "@/lib/hub/agentRemoveWire";
import type { HubAgentSettingReply } from "@/lib/hub/agentSettingWire";
import type { HubFileDiffReply, RemoteFileDiff } from "@/lib/hub/fileDiffBridge";
import type { HubGitStatusReply, RemoteGitStatus } from "@/lib/hub/gitStatusBridge";
import type { AgentKind, LaunchTarget } from "@/lib/hub/launchOfferWire";
import type { HubProviderMoveReply } from "@/lib/hub/providerMoveWire";
import type { HubSessionAccountReply } from "@/lib/hub/sessionAccountWire";
import type { SidebarLayout } from "@/lib/hub/sidebarLayout";
import type { HubStartAgentReply } from "@/lib/hub/startAgentBridge";
import type { ScannableProvider } from "@/lib/usage/usageScope";
import type { ProvStats } from "@/lib/usage/providerStats";
import {
	createRecentUsageClient,
	type UsageRefreshOutcome,
	type UsageRefreshProvider,
} from "@/lib/usage/recentUsageClient";
import type { Provider } from "@/types";
import type { ClaudeCollectorState } from "./diffReview";
import type { SshConnectOpts } from "./sessions";

export const hubTerminalWidths = () =>
	invoke<HubTerminalWidthSnapshot>("hub_terminal_widths");

export const routeSessionFiles = (request: {
	sessionId: string;
	workspaceId: string;
	terminalEpoch: string;
	paths: string[];
	opts?: SshConnectOpts;
}) => invoke<string[]>("route_session_files", request);

/** Record a folder the person chose in the app as trusted by each provider, so
 * an agent started there gets to work without the provider's own question. */
export const trustProjectFolder = (path: string) =>
	invoke<void>("trust_project_folder", { path });

/** provider별 배선 상태 — 읽기 전용 프로브(백엔드가 mutate-to-probe 금지 계약). */
export interface CodexOverlayWiring {
	notifyMerged: boolean;
	trustRekeyed: boolean;
}

export interface ProviderWiringStatus {
	claude: { managedHooksPublished: boolean };
	codex: { notifyPublished: boolean; overlay: CodexOverlayWiring | null };
}

export const providerWiringStatus = (codexAccountDir?: string) =>
	invoke<ProviderWiringStatus>("provider_wiring_status", {
		codexAccountDir: codexAccountDir ?? null,
	});

export interface DureCliIdentity {
	version: string;
	digest: string;
	installRoot: string;
	executablePath?: string;
}

export interface DureCliInstallStatus {
	state: "current" | "outdated" | "missing";
	installed: DureCliIdentity | null;
	available: DureCliIdentity;
}

/** Read the verified CLI installation owned by the active app channel. */
export const dureCliInstallStatus = () =>
	invoke<DureCliInstallStatus>("dure_cli_install_status");

export const installDureCli = () => invoke<void>("install_dure_cli");

/** Match the Windows caption (including its system buttons) to the webview's
 * app-floor colours. The native command is a no-op on other platforms. */
export const setNativeTitleBarColors = (background: string, foreground: string) =>
	invoke<void>("set_native_title_bar_colors", { background, foreground });

export const setAppQuitConfirmationCopy = (copy: Record<string, string>) =>
	invoke<void>("set_app_quit_confirmation_copy", { copy });

/** 배선 행이 가리키는 실제 파일의 raw 내용 — 종류는 백엔드 enum이 게이트하고
 *  Bearer 토큰은 서버측에서 마스킹된다. */
export type ProviderWiringFileKind =
	| "claudeManagedSettings"
	| "codexNotifyScript"
	| "codexOverlayConfig"
	| "codexCanonicalConfig"
	| "codexCanonicalHooks";

export interface ProviderWiringFile {
	path: string;
	content: string;
	truncated: boolean;
}

export const providerWiringFile = (
	kind: ProviderWiringFileKind,
	codexAccountDir?: string,
) =>
	invoke<ProviderWiringFile>("provider_wiring_file", {
		kind,
		codexAccountDir: codexAccountDir ?? null,
	});

export const claudeCollectorInstall = () =>
	invoke<ClaudeCollectorState>("claude_collector_install");

/** 로그인 credential의 표시용 정체성 — 토큰 값은 백엔드가 절대 돌려주지 않는다. */
export interface AccountLoginIdentity {
	status: "authenticated" | "unauthenticated" | "unknown";
	email: string | null;
	plan: string | null;
}

/** dir 미지정(또는 빈 문자열) = 시스템 기본 로그인(canonical 홈). */
export const accountLoginIdentity = (provider: Provider, dir?: string) =>
	invokePageRead<AccountLoginIdentity>("account_login_identity", { provider, dir });

/** Prepared locally, after checking that this folder still holds a private login. */
export const antigravitySetupCommand = (dir: string) =>
	invoke<string | null>("antigravity_setup_command", { dir });

/** Local app settings only. A remote login is never checked here. */
export const codexSignInWarning = (dir: string | null) =>
	invoke<"keyring" | "auto" | null>("codex_sign_in_warning", { dir });

/** One account the app's periodic account usage check reads. A null
 * credential is the provider's default login (never Antigravity's). */
export interface AccountUsageProfileInput {
	providerId: UsageRefreshProvider;
	credentialId: string | null;
	directory: string | null;
}

/** One account of the usage check's catalog with its limits as this
 * computer's usage caches describe them, read by the reader the backend
 * observes logins with. `usage` has the shape `provider_recovery.get` serves
 * a login's (`parseLoginUsage`); null when nothing describes the account. A
 * null credential is the provider's default login. */
export interface AccountLoginUsage {
	credentialId: string | null;
	usage: unknown;
}

/** 등록된 Claude·Codex credential catalog를 backend 수집기에 동기화한다. 토큰이나
 * auth 내용은 넘기지 않으며, backend가 profile 경로를 다시 검증한다. */
export const accountUsageProfilesSync = (
	profiles: AccountUsageProfileInput[],
) => invoke<void>("account_usage_profiles_sync", { profiles });

/** Whether a provider's account readings are behind the account usage
 * check's schedule, as after the computer slept through a check. */
export const accountUsageCheckBehind = (provider: UsageRefreshProvider) =>
	invokePageRead<boolean>("account_usage_check_behind", { provider });

/** Asks for a check of Antigravity's accounts after an agent stopped on an
 * error with no reason. Such checks stay a minute apart. */
export const antigravityUsageCheckAfterError = () =>
	invoke<void>("antigravity_usage_check_after_error");

export interface UsageRecentReport {
	claude: import("@/lib/usage/usageMeter").ProviderUsage;
	codex: import("@/lib/usage/usageMeter").ProviderUsage;
	/** 계정별 Codex 사용량 + 미분류 묶음. */
	codexAccounts: import("@/lib/usage/usageAccounts").CodexAccountUsage[];
	/** Each Codex account's limits from its account usage check, read as
	 * the backend reads them, with how its latest check went; its session
	 * logs' are in `codexAccounts`. */
	codexLogins?: AccountLoginUsage[];
	/** Each Claude account's limits: its check, with the statusLine
	 * collector's 5-hour and weekly windows when that reading is newer
	 * (`source` says which), and how its latest check went. Only limits:
	 * Claude's accounts share one transcript store, so tokens cannot be told
	 * apart by account. */
	claudeLogins?: AccountLoginUsage[];
	/** Each Dure Antigravity account's quotas from its account usage check,
	 * read as the backend reads them: a window over one group of models
	 * each (`groupWindows`), and how its latest check went. */
	antigravityLogins?: AccountLoginUsage[];
	/** The plan of the person's own Grok Build login from its account usage
	 * check, and how its latest check went. */
	grokLogins?: AccountLoginUsage[];
}

interface UsageScanTelemetry {
	snapshotCacheHits: number;
	cacheHits: number;
	incrementalHits: number;
	fullScans: number;
	bytesRead: number;
	scanDurationMs: number;
	coalescedRequests: number;
}

interface UsageRecentSnapshot {
	fiveHours: UsageRecentReport;
	twentyFourHours: UsageRecentReport;
	telemetry: UsageScanTelemetry;
	refresh?: UsageRefreshOutcome;
}

const recentUsageClient = createRecentUsageClient<
	UsageRecentReport,
	UsageScanTelemetry
>((refresh) => invokePageRead<UsageRecentSnapshot>("usage_recent_snapshot", { refresh }));

/** 5시간/24시간 사용량을 한 backend snapshot으로 공유한다. 느린 refresh가
 * 2분 poll을 넘겨도 다음 호출은 같은 in-flight 작업에 합류한다. */
export const usageRecent = (hours: number) => recentUsageClient.get(hours);

export const usageRefresh = (provider: UsageRefreshProvider) =>
	recentUsageClient.refresh(provider);

/** Only the statistics report filters local logs. */
export const usageStats = (days: number, providers: readonly ScannableProvider[]) =>
	invokePageRead<UsageStatsReport>("usage_stats", {
		days,
		sources: { claude: providers.includes("claude"), codex: providers.includes("codex") },
	});

export interface UsageStatsReport {
	claude: ProvStats;
	codex: ProvStats;
}

/** Non-secret, durable credential eras for provider-native conversations.
 * `credentialId=null` is an explicitly recorded use of the provider's default
 * login; an absent conversation is never guessed into this list. Results are
 * ordered by the durable commit sequence, which stays authoritative if the
 * wall clock moves backwards. */
export interface CredentialConversationBinding {
	schemaVersion: 1;
	launchId: string;
	sessionId: string;
	workspaceId: string;
	providerId: Provider;
	credentialId: string | null;
	conversationId: string;
	effectiveAtMs: number;
	effectiveSequence: number;
}

export const credentialSessionBindings = (providerId: Provider) =>
	invoke<CredentialConversationBinding[]>("credential_session_bindings", {
		providerId,
	});

/** 사용자가 미리 검토한 bounded/redacted 오류 보고서만 로컬 JSON으로 저장한다. */
export const saveErrorReportBundle = (
	path: string,
	bundle: import("@/lib/platform/errorIncident").ErrorReportBundleV1,
) => invoke<void>("save_error_report_bundle", { path, bundle });

export interface ClipboardImageBytes {
	dataB64: string;
	ext: string;
}

export const saveTempImage = (image: ClipboardImageBytes) =>
	invoke<string>("save_temp_image", {
		dataB64: image.dataB64,
		ext: image.ext,
	});

export interface DroppedFilePayload {
	fileName: string;
	dataB64: string;
}

export const readClipboardFiles = () =>
	invoke<DroppedFilePayload[]>("read_clipboard_files");

export const saveTempFiles = (files: DroppedFilePayload[]) =>
	invoke<string[]>("save_temp_files", { files });

/** Saves a conversation's file at the path the save dialog gave, over a file
 *  the dialog already agreed to replace (#3114). */
export const saveFileAs = (path: string, dataB64: string) =>
	invoke<void>("save_file_as", { path, dataB64 });

/** The same for a file on this computer: its bytes are copied as they are,
 *  and none pass through here. */
export const copyFileAs = (source: string, path: string) =>
	invoke<void>("copy_file_as", { source, path });

/** A private temporary copy of a file a conversation carries, to share; the
 *  app marks it as downloaded. */
export const saveReceivedCopy = (file: DroppedFilePayload) =>
	invoke<string>("save_received_copy", { file });

/** Where a file from a conversation was put (#2651): `binary`, a kind the
 * file window doesn't show, is in Downloads; any other kind alone in a new
 * private folder of the system's temporary folder. */
export interface ReceivedFile {
	path: string;
	kind: "text" | "markdown" | "image" | "pdf" | "video" | "binary";
}

export const saveReceivedFile = (file: DroppedFilePayload) =>
	invoke<ReceivedFile>("save_received_file", { file });

/** Only the received video, in a fresh private folder. The path stays native. */
export const openReceivedVideo = (file: DroppedFilePayload) =>
	invoke<void>("open_received_video", { file });

export const saveFilesToDirectory = (
	directory: string,
	files: DroppedFilePayload[],
) => invoke<string[]>("save_files_to_directory", { directory, files });

export const uploadSshFilesToDirectory = (
	opts: SshConnectOpts,
	directory: string,
	files: DroppedFilePayload[],
) =>
	invoke<string[]>("ssh_upload_files_to_directory", { opts, directory, files });

/** Terminal file drop: uploads to a fresh private directory on the remote host
 *  over one connection and returns the absolute paths there. Unlike
 *  `uploadSshFilesToDirectory` the caller names no destination, so nothing the
 *  user already has can be overwritten. */
export const uploadSshFilesToTempDirectory = (
	opts: SshConnectOpts,
	files: DroppedFilePayload[],
) => invoke<string[]>("ssh_upload_files_to_temp_directory", { opts, files });

/** Persists quick-dispatch attachments under `<app_root>/quick-dispatch/<intentId>/`
 *  before the intent record is journaled; returns absolute saved paths. */
export const saveQuickDispatchAttachments = (
	intentId: string,
	files: DroppedFilePayload[],
) => invoke<string[]>("save_quick_dispatch_attachments", { intentId, files });

/** Persists chat-composer attachments under
 *  `<app_root>/chat-attachments/<interactionSessionId>/`; returns absolute
 *  saved paths for the message to reference. */
export const saveChatAttachments = (
	interactionSessionId: string,
	files: DroppedFilePayload[],
) => invoke<string[]>("save_chat_attachments", { interactionSessionId, files });

/** An image's bytes, base64, as an image read returns them. */
export interface InlineImage {
	mime: string;
	dataB64: string;
}

/** Reads back one saved chat attachment for timeline rendering. The backend
 *  resolves only inside the chat-attachments root and only image types. */
export const readChatAttachment = (path: string) =>
	invoke<InlineImage>("read_chat_attachment", { path });

// ── 모바일 페어링 (설정 → 모바일) ────────────────────────────────────────
//
// `hmux pair start`를 사이드카로 띄우고 그 QR 페이로드를 받아 온다. 페어링
// 규칙 자체는 CLI에 있고 이쪽은 옮기기만 한다 — 같은 규칙을 두 곳에 두었다가
// Tailscale 호스트에서만 터지는 버그를 이미 한 번 겪었다(src-tauri의
// `mobile_pairing` 모듈 주석).

/** 이 기계가 광고할 수 있는 주소 하나. */
export interface NetworkChoice {
	address: string;
	/** `en0`, `utun1` 같은 인터페이스 이름. */
	interface: string;
	/** 100.64.0.0/10 안인지 — 테일넷 주소로 보이는지. */
	tailnet: boolean;
}

/** QR 한 장. 그리는 것은 화면이 한다 — 크기와 여백을 테마가 정하게. */
export interface QrMatrix {
	size: number;
	/** 행 우선, `true`가 어두운 모듈. 길이는 `size * size`. */
	modules: boolean[];
}

/** A hint for the server step. The native start still checks the binary it uses. */
export const mobilePairingSupportsHostIds = () =>
	invoke<boolean>("mobile_pairing_supports_host_ids");

export interface PhoneAccess {
	deviceId: string;
	hosts: { id: string; installed: boolean; unconfirmed: boolean; unmanaged: boolean }[];
}

export type AccessOutcome =
	| "added" | "removed" | "connectionsPending" | "unmanaged" | "updateRequired" | "unreachable"
	| "identityChanged" | "notSent";

export const mobilePairingAccess = () => invoke<PhoneAccess[]>("mobile_pairing_access");
export const mobilePairingSetAccess = (deviceId: string, hostId: string, enabled: boolean) =>
	invoke<AccessOutcome>("mobile_pairing_set_access", { deviceId, hostId, enabled });
export const onMobilePairingAccess = (callback: () => void) =>
	listen<unknown>("mobile-pairing-access-changed", () => callback());

export const mobilePairingNetworks = () =>
	invoke<NetworkChoice[]>("mobile_pairing_networks");

export const mobilePairingQr = (payload: string) =>
	invoke<QrMatrix>("mobile_pairing_qr", { payload });

// ── macOS 권한 (설정 → macOS) ────────────────────────────────────────────
//
// `SettingsDialog.tsx` 안에 있을 때는 `invoke`를 직접 불렀다. 그 파일이 이미
// baseline에 등재돼 있어 규칙이 새 호출을 막지 못했을 뿐, 규칙을 지키던 것은
// 아니다. 페이지를 별도 파일로 빼면서 드러났고, 여기로 옮긴다.

/** 세 권한의 현재 상태. `null`은 확인하지 못했다는 뜻이다. */
export interface MacosPermissions {
	accessibility: boolean | null;
	screen_recording: boolean | null;
	full_disk: boolean | null;
	/** 아직 물어보지 않은 상태(notDetermined)는 null — "거부됨"과 구분한다. */
	microphone: boolean | null;
	camera: boolean | null;
	bluetooth: boolean | null;
	/** The bundle macOS attributes these permissions to; older apps omit it. */
	app_bundle_path?: string | null;
	app_version?: string;
	/** Running macOS product version (e.g. "27.3.0"); older apps omit it and non-macOS sends null. */
	macos_version?: string | null;
}

export const macosPermissions = () =>
	invoke<MacosPermissions>("macos_permissions");

/** 이 기기에 설치된 글꼴 가족.
 *
 *  monospaced는 더 이상 설정의 글꼴 목록 순서를 바꾸지 않는다(한 목록으로
 *  둔다). 남은 소비자는 부팅 스모크가 고정폭 글꼴을 몇 개 찾았는지 적는
 *  qaSmoke뿐이다. */
export interface FontFamily {
	name: string;
	monospaced: boolean;
}
export const systemFontFamilies = () =>
	invoke<FontFamily[]>("system_font_families");

/** dialog 플러그인 도달 확인 — UI를 열지 않는다. 없는 하위 명령을 불러
 *  "not found"(도달함)와 "not allowed"(권한 없음)를 구분한다. */
export const dialogPluginProbe = async (): Promise<string> => {
	try {
		await invoke("plugin:dialog|__qa_probe__");
		return "unexpected-ok";
	} catch (error) {
		return String(error);
	}
};

/** 상태를 조회할 수 없는 권한(자동화·로컬 네트워크)의 TCC 프롬프트를 유도한다.
 *  성공이 곧 권한 허용을 뜻하지는 않는다 — "요청을 시도했다"까지가 보장이다. */
export const requestPrivacyPrompt = (kind: "automation" | "local_network") =>
	invoke<void>("request_privacy_prompt", { kind });

/** 시스템 설정의 해당 개인정보 보호 창을 연다. */
export const openPrivacyPane = (pane: string) =>
	invoke<void>("open_privacy_pane", { pane });

// ── 원격 로그인 자세 (설정 → 모바일) ────────────────────────────────────
//
// 허브 구조에서 폰은 노트북에 SSH 로 붙는다. 꺼져 있으면 페어링이 "호스트 키가
// 없습니다" 로 실패하는데, 그 문장만으로는 무엇을 켜야 하는지 알 수 없다.

/** 이 기계가 폰의 SSH 를 받을 준비가 됐는지, 어떤 자세로 받는지. */
export interface RemoteLoginPosture {
	/** `null` 은 확인하지 못했다는 뜻이다 — `false` 와 구별해서 말해야 한다. */
	running: boolean | null;
	has_host_key: boolean;
	/** 폰이 QR 로 받아 고정하는 그 지문. */
	host_key_fingerprint: string | null;
	/**
	 * 비밀번호 인증이 열려 있는지. 폰 키의 강제 명령과 **별개의 문**이다 —
	 * 켜져 있으면 계정 비밀번호로 셸이 열린다.
	 */
	password_authentication: boolean | null;
	firewall_enabled: boolean | null;
}

export const remoteLoginPosture = () =>
	invoke<RemoteLoginPosture>("remote_login_posture");

// ── 폰 허브 ────────────────────────────────────────────────────────────
//
// SSH 페어링(위)과 다른 경로다. 이쪽은 앱이 직접 리스너를 띄우므로 사용자가
// 시스템 원격 로그인을 켤 필요가 없다. 둘은 공존한다 — 앱이 꺼져 있을 때
// 닿아야 하는 경로는 여전히 SSH다. `src-tauri/src/hub/mod.rs` 참조.

export interface PairedDevice {
	device_id: string;
	/** Whether this phone has ever connected. Older hubs omit this. */
	connected?: boolean;
	label: string;
	/** Set on a phone that redeemed a one-time code: when, and whether it has
	 *  connected since. */
	redeemed?: { at_ms: number; connected: boolean };
	/** Whether alerts reach the phone, and until when (#660). Absent while it
	 *  takes none, and from a computer that predates it. */
	alerts?: DeviceAlerts;
	/** On a server's own hub (#2247): who the phone said it is at the computer
	 *  that drew its code, by that computer's certificate. */
	known_as?: { computer: string; device_id: string };
	/** The servers the phone says it reaches by itself, by the SSH Host this
	 *  computer lists each as (`box_id`). */
	held_hosts?: { box_id: string; device_id: string }[];
	/** When it was paired (Unix ms). Absent for one paired before Dure kept it. */
	paired_at_ms?: number;
	/** Whether the person allowed it to answer for them. Absent while no phone
	 *  has connected as it, and from a hub that takes every phone's answers. */
	answers_allowed?: boolean;
	/** The person chose Don't allow: they are asked again only when they want. */
	answers_declined?: boolean;
	/** Whether this app drew its code. */
	drawn_here?: boolean;
}

/** `AlertState` in dure-phone-hub: alerts `on`, of every kind or approvals
 *  only, until `renews_by` (Unix seconds) for a phone on V2; `paused` until
 *  Dure opens on the phone; `update_phone` for a phone from before V2 the
 *  push service does not take; `off`; `unknown` from a later computer. */
export type DeviceAlerts =
	| { state: "on"; preference: "all" | "approvals"; renews_by?: number }
	| { state: "paused" }
	| { state: "update_phone" }
	| { state: "off" }
	| { state: "unknown" };

/** A main window opened: look again at where this app's phone connection
 * lives, and start what the person left on. What follows comes as a host
 * state. */
export const hubResume = () => invoke<void>("hub_resume");

export const hubDevices = () => invoke<PairedDevice[]>("hub_devices");

/** Whether a paired phone may answer for the person. Only the main window may
 * say it, and there only its card does. */
export const hubPhoneAnswers = (deviceId: string, allow: boolean) =>
	invoke<void>("hub_phone_answers", { deviceId, allow });

/** The push service phone alerts go to now (#660): the official one, a custom
 * one a file in the Dure home names, or none when that file (`file`, an
 * absolute path) can't be used. `null` when the hub's host doesn't say. */
export type PushServiceInUse =
	| { kind: "official" }
	| { kind: "custom"; origin: string }
	| { kind: "unusable"; file: string };

export const hubPushService = () => invoke<PushServiceInUse | null>("hub_push_service");

/** Whether phones can reach this computer now. Pairing one turns it on, and it
 * ends a moment after the last one is removed (#2485). */
export const hubConnectionOn = () => invoke<boolean>("hub_connection_on");

/** A server whose own hub may hold one of this computer's phones too (#2247). */
export interface AskedServer {
	profileId: string;
	name: string;
	/** Something says that it does, so the removal waits for its answer. */
	holds: boolean;
	/** The phone's id there, as the phone says. */
	heldAs?: string;
}

/** Remove one device: the phone `label`, or a code nobody paired with. Its open
 * connections close, and it is refused from then on. The app goes on to take it
 * off `servers` and to remove its keys from others ({@link hubRemovals}). */
export const hubDeviceRevoke = (
	deviceId: string,
	label?: string,
	servers: AskedServer[] = [],
) => invoke<void>("hub_device_revoke", { deviceId, label, servers });

/** A phone or a code that is being removed (#2247). */
export interface Removal {
	deviceId: string;
	/** Null for a code nobody paired with. */
	label: string | null;
	/** Whether it no longer works on this computer. Not while the phone
	 *  connection did not answer: the app goes on asking it. */
	cut: boolean;
	/** The servers that may still let it in, once they were asked. `gone`: its
	 *  backend was removed from Dure, so it can't be asked again. */
	left: { name: string; failure: string; gone: boolean }[];
	/** The key was removed but the server could not confirm the connection ended. */
	connections?: string[];
	/** Why the app can't say which servers hold its keys. */
	unsure: string | null;
	/** False while the removal here or what is left to do could not be saved. */
	saved: boolean;
}

/** Those that are worth a row: a server may still let it in, or the app has only
 *  begun. */
export const hubRemovals = () => invoke<Removal[]>("hub_removals");

/** Ask its servers again now. */
export const hubRemovalRetry = (deviceId: string) =>
	invoke<void>("hub_removal_retry", { deviceId });

/** Stop removing it. A server that did not answer may still let it in. */
export const hubRemovalStop = (deviceId: string) =>
	invoke<void>("hub_removal_stop", { deviceId });

/** Whenever {@link hubRemovals} may have changed. */
export const onHubRemovals = (callback: () => void): Promise<UnlistenFn> =>
	listen<unknown>("hub://removals", () => callback());

/** What became of a code that was taken back. `redeemed`: a phone used it, and
 *  it stays paired. */
export type CodeWithdrawal = "withdrawn" | "redeemed" | "gone";

/** Withdraw an unused code. A phone that used it can finish installing keys. */
export const hubCodeWithdraw = (deviceId: string) =>
	invoke<CodeWithdrawal>("hub_code_withdraw", { deviceId });

export interface PairingOffer {
	/** QR로 그릴 문자열. `dure-hub:4?o=…`, or `dure-hub:3?o=…` for older phone
	 *  apps. */
	payload: string;
	/** The phone's device. {@link hubDeviceRevoke} removes it, or takes back a
	 *  one-time code nobody has redeemed. */
	device_id: string;
	/** How long a one-time code is good for, and null for the other kind. */
	redeemable_for_ms: number | null;
}

/**
 * Draw the pairing code of one phone.
 *
 * A one-time code registers the phone that redeems it. Without `oneTime`, and
 * on a backend that cannot draw one, the device is registered **on each
 * call**, before any phone has the code.
 */
export const hubPairingOffer = (
	deviceLabel: string,
	advertisedAddress: string,
	relayEndpoint: string,
	oneTime: boolean,
	sshHostIds: readonly string[],
) =>
	invoke<PairingOffer>("hub_pairing_offer", {
		deviceLabel,
		advertisedAddress,
		relayEndpoint,
		oneTime,
		sshHostIds,
	});

/** Where this app's phone connection lives, as the host task last published it. */
export const hubHostState = () => invoke<unknown>("hub_host_state").then(readHubHostState);

/** Each change of where this app's phone connection lives. */
export const onHubHostState = (
	callback: (state: HubHostState) => void,
): Promise<UnlistenFn> =>
	listen<unknown>("hub://host-state", ({ payload }) => callback(readHubHostState(payload)));

/**
 * Runs a Settings notice's action. It resolves once the action has run; what
 * follows comes as a new host state.
 */
export const hubHostAct = (action: HubHostAction) => invoke<void>("hub_host_act", { action });

/**
 * 사이드바 묶음을 허브에게 알린다.
 *
 * 데스크탑("Workspace", "Onchain")은 **사용자가 이 앱에서 만든 것**이고 hmux 는
 * 그것을 모른다. 폰이 사이드바와 같은 모양으로 그리려면 이 앱이 말해 줘야 한다.
 * 만드는 쪽은 `lib/hub/sidebarLayout.ts`, 받는 쪽은 `hub/layout.rs`.
 *
 * 통째로 갈아 끼운다. 합치면 사이드바에서 지운 세션을 폰에서 지울 방법이 없다.
 */
export const hubSetSidebarLayout = (layout: SidebarLayout) =>
	invoke<void>("hub_set_sidebar_layout", { layout });

/**
 * 폰이 "새 에이전트" 폼을 채울 수 있게 자리와 종류를 알린다.
 *
 * 사이드바 묶음과 달리 목록에 얹히지 않는다. 이 표로 할 수 있는 일은 노트북에게
 * 무언가를 띄워 달라고 하는 것뿐이고, 그건 노트북이 켜져 있어야만 되는 일이라
 * 꺼진 노트북의 폴더 목록을 폰이 들고 있어 봐야 누를 수 없는 화면만 남는다.
 * 만드는 쪽은 `lib/hub/launchOffer.ts`, 받는 쪽은 `hub/start_agent.rs`.
 */
export const hubPublishLaunchOffer = (targets: LaunchTarget[], kinds: AgentKind[]) =>
	invoke<void>("hub_publish_launch_offer", { targets, kinds });

/** The person's alert rules the backend's hub follows for its own alerts. */
export interface HubAlertRules {
	/** The finished turns of agents another agent manages alert too. */
	readonly managedAgentDone: boolean;
	/** Agents' messages (`dure notify`) reach the phones. */
	readonly agentMessages: boolean;
}

/**
 * Tells the backend's hub the person's alert rules. It follows them while the
 * app is closed. The app passes them on only to a hub that takes them.
 */
export const hubPublishAlertRules = (rules: HubAlertRules) =>
	invoke<void>("hub_publish_alert_rules", { ...rules });

/** Tells the phone hub of the Host that `profileId` reaches the person's
 * alert choices. One without a hub of its own is told nothing. */
export const hubTellHostAlertChoices = (
	profileId: string,
	choices: HubAlertRules,
) => invoke<void>("hub_tell_host_alert_choices", { profileId, choices });

/**
 * 폰이 눌러 달라고 한 것의 결과를, 기다리고 있는 왕복에 돌려준다.
 *
 * 모르는 `requestId` 는 거짓을 돌려준다. 마감을 넘긴 왕복이 정상적으로 그렇게
 * 되고, 그것은 화면의 잘못이 아니다 — 그때 폰은 "떴는지 모른다" 를 보고 목록을
 * 확인하러 간다.
 */
export const hubStartAgentResult = (requestId: string, result: HubStartAgentReply) =>
	invoke<boolean>("hub_start_agent_result", { requestId, result });

/**
 * The answer to a phone's account read or switch, for the round trip waiting
 * on it. An unknown `requestId` returns false: the trip passed its deadline,
 * and the phone has already told the person to check the session.
 */
export const hubSessionAccountResult = (
	requestId: string,
	result: HubSessionAccountReply,
) => invoke<boolean>("hub_session_account_result", { requestId, result });

/** The answer to a phone that lets an agent go on with another provider. An
 * unknown `requestId` returns false, as for [`hubSessionAccountResult`]. */
export const hubProviderMoveResult = (
	requestId: string,
	result: HubProviderMoveReply,
) => invoke<boolean>("hub_provider_move_result", { requestId, result });

/** The answer to a phone's agent setting. An unknown `requestId` returns
 * false, as for [`hubSessionAccountResult`]. */
export const hubAgentSettingResult = (
	requestId: string,
	result: HubAgentSettingReply,
) => invoke<boolean>("hub_agent_setting_result", { requestId, result });

/** The answer to a phone's agent removal request. */
export const hubAgentRemoveResult = (
	requestId: string,
	result: HubAgentRemoveReply,
) => invoke<boolean>("hub_agent_remove_result", { requestId, result });

/**
 * 폰이 물은 "이 세션이 뭘 바꿨나" 에 대한 답.
 *
 * 인자 하나로 받는다. 여섯 개를 늘어놓으면 `ahead`/`behind` 와
 * `baseRef`/`detail` 이 서로 같은 타입이라, 바꿔 넣어도 타입 검사를 통과하고
 * 폰에는 2 앞선 브랜치가 "0 ahead, 2 behind" 로 뜬다.
 *
 * `detail` 이 있으면 거절이고, 그 문장이 폰 화면에 그대로 나간다. 이진 파일에는
 * `added`/`deleted` 가 없다 — 0 이 아니라 **모르는** 값이라서 아예 빠진다.
 */
/**
 * 원격 상자에 소스 컨트롤을 묻는다.
 *
 * 상자는 `boxId` 하나로 고른다 — 그 id 는 이 창이 스스로 내려보낸 배치표에
 * 있는 것이고, 호스트도 열쇠도 백엔드가 갖는다. 실패는 던진다: 부르는 쪽이
 * 그것을 "그 컴퓨터에 직접 물어라" 로 되돌려야 하기 때문이다.
 */
export const hubRemoteGitStatus = (
	boxId: string,
	sessionId: string,
	workspaceId: string,
	want: "changes" | "commits" | "pull_request" | "branches" | "reviewers" | undefined,
) =>
	invoke<RemoteGitStatus>("hub_remote_git_status", {
		boxId,
		sessionId,
		workspaceId,
		want: want ?? null,
	});

export const hubGitStatusResult = (
	requestId: string,
	reply: HubGitStatusReply,
) =>
	invoke<boolean>("hub_git_status_result", {
		requestId,
		reply,
	});

/**
 * 원격 상자에 파일 하나의 패치를 묻는다.
 *
 * [`hubRemoteGitStatus`] 와 같은 이유로 백엔드를 거친다 — 열쇠도 호스트도
 * 저쪽에 있다. 다른 것은 경로 하나가 실린다는 점이고, 그것을 거르는 자리는
 * 여기가 아니라 저장소 옆(상자의 게이트웨이)이다.
 */
export const hubRemoteFileDiff = (
	boxId: string,
	sessionId: string,
	workspaceId: string,
	path: string,
	commit: string | undefined,
) =>
	invoke<RemoteFileDiff>("hub_remote_file_diff", {
		boxId,
		sessionId,
		workspaceId,
		path,
		commit: commit ?? null,
	});

export const hubFileDiffResult = (requestId: string, reply: HubFileDiffReply) =>
	invoke<boolean>("hub_file_diff_result", {
		requestId,
		reply,
	});

// ── 인증된 로컬 CLI request broker ──────────────────────────────────────

export const cliRequestClaim = (reqId: string) =>
	invoke<boolean>("cli_request_claim", { reqId });

export const cliRequestBeginDecision = (reqId: string) =>
	invoke<number | null>("cli_request_begin_decision", { reqId });

export const cliRequestComplete = (reqId: string, result: unknown) =>
	invoke<void>("cli_request_complete", { reqId, result });

// ── 셸 창 모서리 ────────────────────────────────────────────────────────

/**
 * 셸 유리(NSVisualEffectView)의 네이티브 속성을 앱 상태에 맞춘다.
 *
 * - `radius`: 전체화면 0, 창 모드 셸의 CSS 반경(`shellCornerRadius`).
 * - `dark`: 유리 material의 외형. 창 NSAppearance만 맞추면 이 뷰까지 전파되지
 *   않는 경우가 있어 직접 박는다 — 어긋나면 다크 UI 뒤에 라이트 material이
 *   깔려 사이드바가 통째로 밝게 씻긴다.
 *
 * Tauri의 setEffects로는 못 한다 — window-vibrancy가 호출할 때마다 effect 뷰를
 * 새로 붙이기만 하고 옛 뷰를 지우지 않으며, clearEffects는 macOS 분기가 없다.
 * 그래서 이미 붙어 있는 뷰의 속성만 네이티브에서 직접 바꾼다.
 */
export const setShellGlass = (radius: number, dark: boolean) =>
	invoke<void>("set_shell_glass", { radius, dark });

/** macOS가 이 창을 깎는 모서리 반경(pt). macOS가 아니거나 알 수 없으면 null. */
export const nativeWindowCornerRadius = () =>
	invoke<number | null>("native_window_corner_radius");

/** Whether this window's WebView draws a CSS backdrop blur; `CSS.supports`
 *  is true in either case. Only a Linux page needs to ask. */
export const webviewDrawsBackdropBlur = () =>
	invoke<boolean>("webview_draws_backdrop_blur");

/** macOS 신호등 중심을 창 위에서 `center`px, 왼쪽에서 `left`px 지점에 놓는다
 *  (각각 0 이하면 그 축은 손대지 않음). */
export const setTrafficLightDrop = (center: number, left: number) =>
	invoke<void>("set_traffic_light_drop", { center, left });

/** On macOS, resolves after the native maximize or restore animation completes. */
export const toggleWindowMaximizeAtomic = () =>
	invoke<void>("toggle_window_maximize_atomic");

/** Installs exact AppKit live-resize boundaries and returns the current phase. */
export const observeCurrentWindowLiveResize = () =>
	invoke<boolean>("observe_current_window_live_resize");
