/** Mobile app wiring from a Tauri attach receipt to complete TerminalSurface records. */

import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { decodeTerminalStateRecord } from "@/lib/terminal/protocol/terminalStateProtocol";
import { viewportFrameRecord } from "@/test/terminalRecordFixtures";
import packageMetadata from "../package.json";
import offerErrors from "../testdata/offer-errors-v1.json";
import { HOLD_MS } from "./holdDrag";
import { en } from "./locales/en";
import { ko } from "./locales/ko";
import { currentLanguage, t } from "./i18n";
import { AGENT_STATUS_MARK } from "@/lib/agents/agentStatusMark";
import type { ConversationEntry } from "./conversationEntryWire";
import type { CommandError, HubProbeSession, SessionResolution } from "./ipc";
import { answered, newFailed, newOffer, newResult } from "../qa/newAgentFixture";
import type { ProviderMoveAnswer, ProviderMoveInput } from "./providerMoveWire";
import type { RemoteSession } from "./sessions";
import { HELP_URL, privacyPolicyUrl } from "./openExternal";
import { phoneUpdateSource } from "./appStore";
import { HOLD_DELAY_MS } from "./pressHold";
import { NEW_CARD_HOLD_MS } from "./requestPress";
import { sshKeyStorageNotice } from "./sshKeyNotice";
import { PAD_COLS, PAD_TEXT } from "./spaceTrackpad";
import { TERMINAL_KEYS } from "./terminalKeys";
import {
  DEFAULT_SETTINGS_PREFERENCES,
  loadSettingsPreferences,
  saveSettingsPreferences,
} from "./settingsPreferences";

/** `invoke` 호출 기록. 명령 이름과 인자. */
const invocations: { command: string; args: Record<string, unknown> }[] = [];
/** `pair_offline` 이 받은 인자. 코드가 정규화돼 넘어가는지 본다. */
const offlineCalls: { scanned: string; code: string }[] = [];
/** 이 상자의 키가 생성까지 허용되지 않은 경우를 켠다. */
let createRefusal = false;
let pairFromScanError: unknown;
let pairOfflineError: unknown;
/** Loses the next account switch's answer, as a dropped relay would. */
let rejectNextAccountSwitch = false;
/** The paired computer's answer about another provider (#2857). */
let providerMoveAnswer: (input: ProviderMoveInput) => Promise<ProviderMoveAnswer>;
/** Why the computer refuses the next agent setting; undefined applies it. */
let refuseNextAgentSetting: string | undefined;
/** Why the computer refuses the next agent removal; undefined removes it. */
let refuseNextAgentRemove: string | undefined;
/** The computer answers an applied setting before its catalog carries it:
 * the change lands after the next catalog read. */
let catalogLagsAgentSetting = false;
let lateCatalog: (() => void) | undefined;
let hubCatalogSessions: HubProbeSession[] | undefined;
let resumeAnswer: (() => Promise<unknown>) | undefined;
let hubNewOffered = false;
let removedFailed = false;
/** What the server answers `ssh_conversation_transcript` with: a failure, or the default transcript. */
let sshTranscriptError: unknown;
/** The person's message the server's transcript starts with. */
let sshFirstEntry: ConversationEntry = { role: "user", text: "Deploy the fix" };
let discoveredSessions: RemoteSession[] | undefined;
let discoveryError: unknown;
let successorResolution: SessionResolution = { state: "unknown" };
let successorError: unknown;
let holdSuccessor = false;
let releaseSuccessor: (() => void) | undefined;
const sentTerminalRecords: Uint8Array[] = [];
let grantedTerminalCapabilities = ["terminal_surface_v1"];
const terminalReads = new Map<string, number>();
const pendingTerminalReads = new Map<string, {
  resolve: (record: ArrayBuffer) => void;
  reject: (error: unknown) => void;
}>();
let rejectNextTerminalSend = false;
/** Records the pump hands out after the first viewport frame, in order — the relay's control records. */
const queuedRecords: Uint8Array[] = [];
let holdHubList = false;
let releaseHubList: (() => void) | undefined;
let failHubList = false;
let holdServerList = false;
let releaseServerList: (() => void) | undefined;
let failServerList = false;
let holdServerMutation: "save" | "delete" | undefined;
let releaseServerMutation: (() => void) | undefined;
let failServerMutation = false;
let sshHostUnreachable = false;
const sshHostDrafts: Record<string, unknown>[] = [];
let holdServerDiscovery = false;
let releaseServerDiscovery: ((reachable: boolean) => void) | undefined;
let holdCensus = false;
let releaseCensus: (() => void) | undefined;
let failReset = false;
/** What `list_servers` answers; unset means the one loopback lab. */
let serverRows: ReturnType<typeof serverRow>[] | undefined;
/** 참이면 `server_public_key` 가 저장된 키가 없다고 거부한다. */
let failPublicKey = false;
/** 참이면 `hub_forget` 이 저장소 오류로 거부한다. */
let rejectHubForget = false;
/** 참이면 쓰기 attach만 거부한다. 노트북이 리스를 쥐고 있는 상태를 흉내낸다. */
let refuseWritableAttach = false;
let holdNextWritableAttach = false;
let releaseHeldWritableAttach: ((outcome: "success" | "superseded") => void) | undefined;
let holdNextDetach = false;
let releaseHeldDetach: (() => void) | undefined;
let nextAttachment = 0;
let activeAttachmentId: string | undefined;
let finishScmWrite: ((failure?: string) => void) | undefined;
/** Branch returned by the live source-control read. */
let scmBranch = "main";

// Native plugin fakes. Plugin JS under node_modules is externalized by vitest,
// so a plugin's own `import { invoke } from "@tauri-apps/api/core"` resolves
// to the REAL core and bypasses the core mock above (`TypeError: Cannot read
// properties of undefined (reading 'invoke')`, zero invocations). Each plugin
// is therefore mocked by module id, which the dynamic `await import(...)` in
// app.ts does intercept. Never add `case "plugin:…"` branches to the core
// invoke switch for a command a plugin's JS sends — they would be dead. The
// one such case below is a command `ipc.ts` sends itself, on purpose.
/** URLs handed to the opener plugin, in order. */
const openedUrls: string[] = [];
/** 참이면 opener가 거부한다. 진짜 플러그인처럼 문자열로 reject한다. */
let failOpen = false;
/** Texts handed to the clipboard plugin, in order. */
const copiedTexts: string[] = [];
let failCopy = false;
/** Impact styles handed to the haptics plugin, in order. */
const impacts: string[] = [];
/** Biometric fakes default to "plugin not found" so the Face ID row stays inert. */
let biometricStatus: () => Promise<unknown> = () => Promise.reject(new Error("plugin not found"));
let biometricAuth: (reason: string, options?: unknown) => Promise<unknown> = () =>
  Promise.reject(new Error("plugin not found"));
/** Notifications handed to the notification plugin, in order. */
const sentNotifications: unknown[] = [];
/** What the system reports as the notification permission state, right now. */
let notificationPermission: "granted" | "denied" | "default" = "default";
let pushSupported = false;
let pushFailure: string | null = null;
let pushCode: string | undefined;
/**
 * What the notification plugin's JS surface believes: the real plugin snapshots
 * the state once at page load and only refreshes it from `requestPermission`,
 * so a decision made in the system settings while the app runs never reaches
 * `isPermissionGranted()`. The direct `plugin:notification|is_permission_granted`
 * invoke is the read that does.
 */
let pluginPermissionCache: "granted" | "denied" | "default" = "default";
/** How many times the app asked the system for notification permission. */
let permissionRequests = 0;
/** What the person answers on the system sheet, the one time it is shown. */
let sheetAnswer: "granted" | "denied" = "granted";

const camera = vi.hoisted(() => ({
  checkPermissions: vi.fn(async (): Promise<string> => { throw new Error("no scanner"); }),
  scan: vi.fn<() => Promise<{ content: string }>>(),
  cancel: vi.fn(async () => {}),
}));
vi.mock("@tauri-apps/plugin-barcode-scanner", () => camera);

vi.mock("@tauri-apps/plugin-opener", () => ({
  openUrl: (url: string) => {
    openedUrls.push(url);
    return failOpen ? Promise.reject(`Not allowed to open url ${url}`) : Promise.resolve();
  },
}));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
  writeText: (text: string) => {
    copiedTexts.push(text);
    return failCopy ? Promise.reject("clipboard refused") : Promise.resolve();
  },
}));
vi.mock("@tauri-apps/plugin-haptics", () => ({
  impactFeedback: (style: string) => {
    impacts.push(style);
    return Promise.resolve(null);
  },
}));
vi.mock("@tauri-apps/plugin-biometric", () => ({
  checkStatus: () => biometricStatus(),
  authenticate: (reason: string, options?: unknown) => biometricAuth(reason, options),
}));
/** What the system file picker answers, or `undefined` when it is dismissed. */
let pickedPath: string | undefined;
vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: () => Promise.resolve(pickedPath ?? null),
}));
vi.mock("@tauri-apps/plugin-notification", () => ({
  // Mirrors the real plugin: `true` granted, `false` denied, `null` while the
  // system has not been asked — despite the `Promise<boolean>` it is typed as.
  isPermissionGranted: () => {
    if (pluginPermissionCache === "default") pluginPermissionCache = notificationPermission;
    return Promise.resolve(
      pluginPermissionCache === "granted"
        ? true
        : pluginPermissionCache === "denied"
          ? false
          : null,
    );
  },
  // Like the OS: the sheet decides once; every later request answers that decision.
  requestPermission: () => {
    permissionRequests += 1;
    if (notificationPermission === "default") notificationPermission = sheetAnswer;
    pluginPermissionCache = notificationPermission;
    return Promise.resolve(notificationPermission);
  },
  sendNotification: (options: unknown) => {
    sentNotifications.push(options);
  },
}));

/** The channel the app listens for alert taps on (`push_activations`). */
let pushActivationChannel: { onmessage?: (activation: import("./pushActivation").PushActivation) => void } | undefined;
let launchTap: import("./pushActivation").PushActivation | undefined;

vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {
    onmessage?: (message: unknown) => void;
  },
  invoke: (command: string, args: Record<string, unknown> = {}) => {
    invocations.push({ command, args });
    switch (command) {
      case "push_activations":
        pushActivationChannel = args.channel as typeof pushActivationChannel;
        if (launchTap) pushActivationChannel?.onmessage?.(launchTap);
        return Promise.resolve();
      case "list_servers":
        if (failServerList) return Promise.reject(new Error("store locked"));
        if (holdServerList) {
          holdServerList = false;
          return new Promise((resolve) => {
            releaseServerList = () => resolve({ version: 3, servers: serverRows ?? [serverRow()] });
          });
        }
        return Promise.resolve({ version: 3, servers: serverRows ?? [serverRow()] });
      case "reset_device":
        if (failReset) {
          failReset = false;
          return Promise.reject(new Error("reset failed"));
        }
        hubRows = [];
        return Promise.resolve();
      case "save_server":
        if (failServerMutation) {
          failServerMutation = false;
          return Promise.reject(new Error("save failed"));
        }
        if (holdServerMutation === "save") {
          holdServerMutation = undefined;
          return new Promise((resolve) => {
            releaseServerMutation = () => resolve({ version: 3, servers: [args.entry] });
          });
        }
        return Promise.resolve({ version: 3, servers: [args.entry] });
      case "add_ssh_host": {
        const draft = args.draft as Record<string, unknown> & {
          id: string;
          label: string;
          host: string;
          port: number;
          username: string;
        };
        sshHostDrafts.push(draft);
        if (sshHostUnreachable) {
          return Promise.reject({
            code: "hmux_ssh_connect_failed",
            message: "연결하지 못했습니다",
          });
        }
        return Promise.resolve({
          listing: {
            version: 3,
            servers: [
              {
                ...draft,
                // 지문은 호스트가 준 것이다 — 폼은 그것을 묻지 않는다.
                host_key_fingerprint: "SHA256:learned",
                paired: false,
                attach_key_confinement: "",
                has_attach_key: true,
                has_list_key: true,
              },
            ],
          },
        });
      }
      case "delete_server":
        if (holdServerMutation === "delete") {
          holdServerMutation = undefined;
          return new Promise((resolve) => {
            releaseServerMutation = () => resolve({ version: 3, servers: [] });
          });
        }
        return Promise.resolve({ version: 3, servers: [] });
      case "server_public_key":
        if (failPublicKey) {
          return Promise.reject({ code: "identity_missing", message: "저장된 키가 없습니다" });
        }
        return Promise.resolve(storedPublicKeyLine);
      case "read_ssh_private_key":
        return Promise.resolve(PICKED_PRIVATE_KEY_PEM);
      case "save_identity": {
        // The public half follows the stored key: a replaced attach key is a
        // different line from then on.
        if (args.role === "attach") storedPublicKeyLine = REPLACED_PUBLIC_KEY_LINE;
        const row = serverRow();
        return Promise.resolve({
          version: 3,
          servers: [
            {
              ...row,
              has_attach_key: true,
              has_list_key: args.role === "list" || row.has_list_key,
            },
          ],
        });
      }
      case "client_runtime_info":
        return Promise.resolve({
          protocol_major: 1,
          protocol_minor: 0,
          withheld_over_relay: ["shared_terminal_input"],
          limitations: [{ kind: "read_only", message: "읽기 전용" }],
          install_source: installSource,
        });
      case "device_identity_status":
        return Promise.resolve({
          state: "not_provisioned",
          reason: "하드웨어 키 없음",
          planned_algorithm: "ecdsa-sha2-nistp256",
        });
      case "discover_sessions":
        if (discoveryError !== undefined) return Promise.reject(discoveryError);
        if (holdServerDiscovery) {
          holdServerDiscovery = false;
          return new Promise((resolve, reject) => {
            releaseServerDiscovery = (reachable) =>
              reachable
                ? resolve(discoveredSessions ?? [remoteSession()])
                : reject(new Error("old endpoint unavailable"));
          });
        }
        return Promise.resolve(discoveredSessions ?? [remoteSession()]);
      case "resolve_session_successor":
      case "resolve_hub_session_successor":
        if (holdSuccessor) return new Promise((resolve, reject) => {
          releaseSuccessor = () => successorError ? reject(successorError) : resolve(successorResolution);
        });
        if (successorError) return Promise.reject(successorError);
        return Promise.resolve(successorResolution);
      case "take_session_census":
        if (holdCensus) {
          holdCensus = false;
          return new Promise((resolve) => {
            releaseCensus = () => resolve(censusReports);
          });
        }
        return Promise.resolve(censusReports);
      case "pairing_flow_for": {
        // 스캔한 텍스트로 흐름을 가른다. 접두사 판별은 Rust 가 하므로 여기서는
        // 그 계약만 흉내낸다.
        const scanned = String((args as { scanned?: string }).scanned ?? "");
        if (scanned.startsWith("dure-hub:")) return Promise.resolve("hub");
        if (scanned.startsWith("https://") || scanned.startsWith("http://")) {
          return Promise.resolve("link");
        }
        return Promise.resolve(scanned.startsWith("hmux-pair:2") ? "offline" : "online");
      }
      case "hub_list":
        if (failHubList) return Promise.reject(new Error("store locked"));
        if (holdHubList) {
          holdHubList = false;
          return new Promise((resolve) => {
            releaseHubList = () => resolve(hubRows);
          });
        }
        return Promise.resolve(hubRows);
      case "hub_layouts":
        return Promise.resolve(hubLayouts);
      case "hub_preview":
        if (hubPreviewError) return Promise.reject(hubPreviewError);
        // Decoded, not connected: the confirm screen runs before any socket
        // opens, so this answers from the payload alone.
        return Promise.resolve({
          box_label: "맥북",
          endpoint: "192.168.0.12:47821",
          fingerprint: HUB_ID,
          relay_offered: true,
        });
      case "hub_probe":
        return hubProbeAnswer();
      case "hub_open":
        // 노트북이 꺼져 있는 상태. 이 폰은 그 컴퓨터의 로컬 세션을 못 본다.
        if (hubUnreachable) return Promise.reject(hubOpenError);
        // 느린 연결을 흉내낸다. 참이면 `releaseHubOpen()`을 부를 때까지 답이
        // 오지 않는다 — 실제로 12초까지 걸리는 호출이다.
        if (!holdHubOpen) {
          const catalog = hubProbe();
          lateCatalog?.();
          lateCatalog = undefined;
          return Promise.resolve(catalog);
        }
        return new Promise((resolve) => {
          releaseHubOpen = () => resolve(hubProbe());
        });
      case "hub_forget": {
        if (rejectHubForget) return Promise.reject(new Error("store locked"));
        const id = String((args as { id?: string }).id ?? "");
        const before = hubRows.length;
        hubRows = hubRows.filter((row) => row.id !== id);
        return Promise.resolve(hubRows.length !== before);
      }
      case "pairing_code_length":
        return Promise.resolve(6);
      case "pairing_code_normalize": {
        const typed = String((args as { typed?: string }).typed ?? "")
          .replace(/[\s-]/g, "")
          .toUpperCase();
        return Promise.resolve(typed.length === 6 ? typed : null);
      }
      case "pair_offline":
        offlineCalls.push(args as { scanned: string; code: string });
        if (pairOfflineError !== undefined) return Promise.reject(pairOfflineError);
        return Promise.resolve({
          device_id: "",
          adopted: [serverRow()],
          refused: [],
          key_algorithm: "ssh-ed25519",
        });
      case "pair_from_scan":
        if (pairFromScanError !== undefined) return Promise.reject(pairFromScanError);
        return Promise.resolve({
          device_id: "device-1",
          adopted: [serverRow()],
          refused: [
            {
              label: "오래된 서버",
              host: "old.example",
              port: 22,
              detail: "hmux 설치 실패",
            },
          ],
          key_algorithm: "ssh-ed25519",
        });
      case "attach_session":
      case "attach_hub_session": {
        if (command === "attach_hub_session" && hubFailures.length) return Promise.reject(hubFailures.shift());
        const attachmentId = `test-attach-${++nextAttachment}`;
        const attached = {
          session_id:
            (args.session as { session_id?: string } | undefined)?.session_id ?? SESSION_ID,
          attestation: "relayed (no colocation witness)",
          granted_capabilities: grantedTerminalCapabilities,
          withheld_over_relay: [
            "shared_terminal_input",
            "standalone_termination_v1",
            "agent_state_report_v1",
          ],
          role: args.writable ? "controller" : "observer",
          terminal: {
            attachment_id: attachmentId,
            terminal_epoch: "epoch-1",
            through_output_seq: "1",
            state_revision: "1",
            initial_delivery_record_count: 1,
          },
        };
        const activate = () => {
          activeAttachmentId = attachmentId;
          return attached;
        };
        if (holdNextWritableAttach && args.writable) {
          holdNextWritableAttach = false;
          return new Promise((resolve, reject) => {
            releaseHeldWritableAttach = (outcome) => {
              if (outcome === "success") {
                resolve(activate());
                return;
              }
              reject({
                code: "terminal_attach_superseded",
                message: "A newer terminal attach started",
              });
            };
          });
        }
        if (refuseWritableAttach && args.writable) {
          return Promise.reject({
            code: "hmux_controller_conflict",
            message: "Another client controls this Hmux session",
          });
        }
        return Promise.resolve(activate());
      }
      case "next_terminal_record": {
        const attachmentId = String(args.attachmentId ?? "");
        const reads = terminalReads.get(attachmentId) ?? 0;
        terminalReads.set(attachmentId, reads + 1);
        if (reads > 0) {
          const queued = queuedRecords[reads - 1];
          if (!queued) return new Promise<ArrayBuffer>((resolve, reject) => {
            pendingTerminalReads.set(attachmentId, { resolve, reject });
          });
          return Promise.resolve(
            queued.buffer.slice(queued.byteOffset, queued.byteOffset + queued.byteLength),
          );
        }
        const record = viewportFrameRecord({
          terminalEpoch: "epoch-1",
          stateRevision: 1n,
          throughOutputSeq: 1n,
          texts: ["ready"],
        });
        return Promise.resolve(
          record.buffer.slice(record.byteOffset, record.byteOffset + record.byteLength),
        );
      }
      case "send_terminal_record":
        sentTerminalRecords.push(Uint8Array.from(args.record as number[]));
        if (rejectNextTerminalSend) {
          rejectNextTerminalSend = false;
          return Promise.reject({ code: "hmux_transport_interrupted", message: "Write interrupted" });
        }
        return Promise.resolve("ok");
      case "detach_session": {
        const detach = () => {
          const attachmentId = args.attachmentId;
          if (
            attachmentId === null ||
            attachmentId === undefined ||
            attachmentId === activeAttachmentId
          ) {
            const detached = activeAttachmentId;
            activeAttachmentId = undefined;
            return detached ?? null;
          }
          return null;
        };
        if (!holdNextDetach) return Promise.resolve(detach());
        holdNextDetach = false;
        return new Promise((resolve) => {
          releaseHeldDetach = () => resolve(detach());
        });
      }
      case "ssh_create_session":
        // 상자가 세션을 하나 만들고 그것을 돌려준다. 켜지 않은 키였다면
        // `started:false` 와 상자의 문장이 온다 — 그 갈래는 아래 시험이 본다.
        return Promise.resolve(
          createRefusal
            ? {
                started: false,
                session: null,
                code: "authorization_denied",
                detail:
                  "a forced-command gateway cannot create remote processes without --allow-create",
              }
            : {
                started: true,
                session: remoteSession(),
                code: null,
                detail: null,
              },
        );
      case "hub_git_status":
        return Promise.resolve(scmStatus());
      case "hub_scm_write":
        return new Promise((resolve) => {
          finishScmWrite = (failure) => resolve({
            ...scmStatus(),
            read: failure === undefined,
            detail: failure ?? null,
          });
        });
      case "hub_browse_folder":
        return Promise.resolve({
          ok: true,
          path: (args.path as string | null) ?? "/Users/me",
          entries: [
            { name: "dev", path: "/Users/me/dev" },
            { name: "Projects", path: "/Users/me/Projects" },
          ],
          detail: null,
          code: null,
        });
      case "hub_create_folder":
        return Promise.resolve({
          ok: true,
          path: `${args.parent as string}/${args.name as string}`,
          entries: [],
          detail: null,
          code: null,
        });
      case "hub_provider_move":
        return providerMoveAnswer(args.input as ProviderMoveInput);
      case "hub_session_accounts":
        return Promise.resolve({
          outcome: "listed",
          accounts: [
            { current: false, pending: false },
            {
              account_id: "acct-work",
              label: "Work",
              current: true,
              pending: false,
              usage: { used_percent: 100, window: "five_hour", resets_in: "1h 20m" },
            },
            { account_id: "acct-spare", label: "Spare", current: false, pending: false },
          ],
          detail: null,
          code: null,
        });
      case "hub_set_agent_setting": {
        if (refuseNextAgentSetting !== undefined) {
          const code = refuseNextAgentSetting;
          refuseNextAgentSetting = undefined;
          return Promise.resolve({ applied: false, detail: null, code });
        }
        // The computer applies it to the agent its catalog row names.
        const { agentId, setting } = args.input as {
          agentId: string;
          setting:
            | { kind: "notifications_muted"; muted: boolean }
            | { kind: "follow_pull_request"; following: boolean };
        };
        const publish = () => {
          hubCatalogSessions = hubCatalogSessions?.map((session) => {
            if (session.presentation?.agentId !== agentId) return session;
            const patch =
              setting.kind === "follow_pull_request"
                ? { followPullRequest: setting.following ? (true as const) : undefined }
                : { notificationsMuted: setting.muted };
            return { ...session, presentation: { ...session.presentation, ...patch } };
          });
        };
        if (catalogLagsAgentSetting) lateCatalog = publish;
        else publish();
        return Promise.resolve({ applied: true, detail: null, code: null });
      }
      case "hub_remove_agent": {
        if (refuseNextAgentRemove !== undefined) {
          const code = refuseNextAgentRemove;
          refuseNextAgentRemove = undefined;
          return Promise.resolve({ removed: false, detail: null, code });
        }
        const { agentId } = args.input as { agentId: string; actionId: string };
        if (agentId === "agent-dead-1") removedFailed = true;
        hubCatalogSessions = hubCatalogSessions?.filter(
          (session) => session.presentation?.agentId !== agentId,
        );
        return Promise.resolve({ removed: true, detail: null, code: null });
      }
      case "hub_resume_session":
        return resumeAnswer?.();
      case "hub_switch_session_account": {
        if (rejectNextAccountSwitch) {
          rejectNextAccountSwitch = false;
          return Promise.reject(new Error("response lost"));
        }
        // Naming the account in use takes the waiting switch back (#3902).
        const stays = (args.input as { accountId: string | null }).accountId === "acct-work";
        return Promise.resolve({
          outcome: stays ? "switched" : "scheduled",
          accounts: [
            { current: false, pending: false },
            { account_id: "acct-work", label: "Work", current: true, pending: false },
            { account_id: "acct-spare", label: "Spare", current: false, pending: !stays },
          ],
          detail: null,
          code: null,
        });
      }
      case "ssh_conversation_transcript":
        if (sshTranscriptError !== undefined) return Promise.reject(sshTranscriptError);
        return Promise.resolve({
          hub_conversation_version: 1,
          outcome: "transcript",
          provider: "claude",
          conversation_id: "server-conversation",
          entries: [
            sshFirstEntry,
            { role: "agent", text: "Deployed." },
          ],
          history_complete: true,
          cursor: {
            terminal_epoch: "epoch-1",
            conversation_id: "server-conversation",
            turn_completed_count: 1,
            turn_open: false,
            runtime_revision: 1,
          },
        });
      case "ssh_agent_prompt":
        return Promise.resolve({ state: "written_to_pty", record_id: "server-record-1" });
      case "ssh_conversation_images":
        // Each by its place, as the phone's reader gives them.
        return Promise.resolve([
          { index: 0, hub_conversation_version: 1, outcome: "image", media_type: "image/png", data_b64: "iVBORw0KGgo=" },
          { index: 1, hub_conversation_version: 1, outcome: "image", media_type: "image/png", data_b64: "iVBORw0KGgo=" },
        ]);
      case "hub_mark_agent_read":
        return Promise.resolve({ applied: true, readThrough: (args.input as { readThrough: number }).readThrough, code: null });
      case "hub_agent_chat_context":
        return Promise.reject({ code: "conversation_no_answer", message: "No answer" });
      case "hub_agent_chat_timeline":
        return Promise.resolve({
          outcome: "timeline",
          timeline: {
            provider_id: "claude",
            items: [
              { kind: "message", sequence: 1, role: "user", text: "Fix the build" },
              { kind: "tool", sequence: 2, name: "Bash", state: "completed" },
              { kind: "message", sequence: 3, role: "agent", text: "The build passes." },
            ],
            older: null,
            history_complete: true,
            latest: 3,
            turn: null,
            live_text: null,
            pending: [],
            queued: [],
          },
        });
      case "hub_conversation_transcript":
        return Promise.resolve({
          outcome: "transcript",
          provider: "claude",
          conversation_id: "conversation-1",
          entries: [
            { role: "user", text: "Run the tests" },
            { role: "agent", text: "All tests pass:\n\n```\npnpm test --run\n```" },
          ],
          history_complete: true,
          cursor: {
            terminal_epoch: "epoch-1",
            conversation_id: "conversation-1",
            turn_completed_count: 1,
            turn_open: false,
            runtime_revision: 1,
          },
        });
      case "sync_push_notifications":
        return Promise.resolve({ supported: pushSupported,
          outcomes: [{ id: "hub-1", computer: "Laptop", error: pushFailure, code: pushCode }] });
      case "push_reconcile_delivered_alerts":
        return Promise.resolve();
      case "plugin:notification|is_permission_granted":
        return Promise.resolve(
          notificationPermission === "granted"
            ? true
            : notificationPermission === "denied"
              ? false
              : null,
        );
      default:
        return Promise.reject(new Error(`unexpected command ${command}`));
    }
  },
}));

const SESSION_ID = "standalone_e55ac90d5fa4";
/** The `authorized_keys` line the fake phone derives from its stored key. */
const PUBLIC_KEY_LINE = "ssh-ed25519 AAAA… dure-mobile";
/** The public half of a key saved over the generated one. */
const REPLACED_PUBLIC_KEY_LINE = "ssh-ed25519 BBBB… pasted-key";
/** What `server_public_key` answers right now — the generated line until a save replaces it. */
let storedPublicKeyLine = PUBLIC_KEY_LINE;
/** What `read_ssh_private_key` answers for the picked file. */
const PICKED_PRIVATE_KEY_PEM =
  "-----BEGIN OPENSSH PRIVATE KEY-----\npicked\n-----END OPENSSH PRIVATE KEY-----";

function serverRow(overrides: Partial<ReturnType<typeof baseServerRow>> = {}) {
  return { ...baseServerRow(), ...overrides };
}

function baseServerRow() {
  return {
    id: "lab",
    label: "Loopback lab",
    host: "127.0.0.1",
    port: 22237,
    username: "kattpish",
    host_key_fingerprint: "SHA256:krpKSjgWfSmiaJCRvXm2jSibE95Y4/hDhN2FJDsr3Wk",
    paired: true,
    attach_key_confinement: "account_wide",
    has_attach_key: true,
    has_list_key: true,
  };
}

/** 첫 화면이 곧 여러 서버를 합친 세션 목록이다. */
let censusReports: unknown[] = [];

const HUB_ID = "SHA256:krpKSjgWfSmiaJCRvXm2jSibE95Y4/hDhN2FJDsr3Wk";

/**
 * 저장된 컴퓨터. 기본은 **비어 있다** — 컴퓨터를 보는 시험만 자기 것을 채운다.
 */
let hubFailures: { code: string; message: string }[] = [];
let hubRows: {
  id: string;
  box_label: string;
  endpoint: string;
  relay_offered: boolean;
}[] = [];

/** 폰이 기억하고 있는 묶음. 비어 있으면 화면은 묶지 않고 한 줄씩 그린다. */
let hubLayouts: Record<
  string,
  {
    placements: Record<
      string,
      { desktop: string; project: string; order: number; branch?: string }
    >;
    desktop_order: string[];
  }
> = {};

/** 참이면 `hub_open`이 실패한다 — 노트북이 꺼진 상태다. */
let hubUnreachable = false;

/** 참이면 `hub_open`이 `releaseHubOpen()`을 부를 때까지 답하지 않는다. */
let holdHubOpen = false;
let hubPreviewError: CommandError | undefined;
let hubProbeError: { code: string; message: string } | undefined;
/** The computer is paired, and its first session list failed with this. */
let hubProbeListError: { code: string; message: string } | undefined;
/** The computer is paired, and its servers could not be added. */
let hubProbeServersError: { code: string; message: string } | undefined;
/** Set to hold `hub_probe` until `releaseHubProbe()`. */
let holdHubProbe = false;
let releaseHubProbe: (() => void) | undefined;

function hubProbeAnswer(): Promise<unknown> {
  if (holdHubProbe) {
    holdHubProbe = false;
    return new Promise((resolve) => {
      releaseHubProbe = () => resolve(hubProbeAnswer());
    });
  }
  if (hubProbeError) return Promise.reject(hubProbeError);
  const probe = { ...hubProbe(), direct_pairing_error: hubProbeServersError ?? null };
  return Promise.resolve(
    hubProbeListError
      ? { ...probe, sessions: [], layout: null, list_error: hubProbeListError }
      : probe,
  );
}

/** The newest phone feature the computer serves while this phone shows less. */
let hubNewerPhoneFeature: number | undefined;
/** The version Apple's lookup lists for Dure, or an offline phone without one. */
let appStoreVersion: string | undefined;
/** Where the phone's native half says this copy of Dure came from. */
let installSource: "app_store" | "testflight" | "unknown" = "app_store";
/** What `hub_open` fails with while `hubUnreachable`. */
let hubOpenError: unknown = new Error("연결하지 못했습니다");
let releaseHubOpen: (() => void) | undefined;

function hubRow() {
  return {
    id: HUB_ID,
    box_label: "맥북",
    endpoint: "192.168.0.12:47821",
    relay_offered: true,
  };
}

/** 허브에 붙어 받은 목록. 세션 하나는 살아 있고 하나는 끝나 있다. */
function hubProbe() {
  return {
    ...(hubNewOffered ? { agent_spawn: { version: 1, capabilities: ["agent_spawn.start.v1"] }, personal: true } : {}),
    id: HUB_ID,
    box_label: "맥북",
    device_label: "내 폰",
    relay_offered: true,
    layout: hubLayouts[HUB_ID] ?? null,
    layout_note: null,
    direct_pairing: null,
    direct_pairing_error: null,
    sessions: hubCatalogSessions ?? [
      {
        ...remoteSession(),
        session_id: "hub-live",
        session_name: "배선",
        workspace_id: "agent-ide",
        provider_id: "claude-code",
        launch_program: null,
        box_id: "this-laptop",
        box_label: "맥북",
      },
      {
        ...remoteSession(),
        session_id: "hub-done",
        session_name: "끝난 것",
        workspace_id: "agent-ide",
        provider_id: "local-shell",
        launch_program: "ssh",
        lifecycle: "exited",
        ready: false,
        box_id: "this-laptop",
        box_label: "맥북",
      },
    ],
    unreachable: [],
    ...(hubNewerPhoneFeature === undefined ? {} : { newer_phone_feature: hubNewerPhoneFeature }),
  };
}

function remoteSession() {
  return {
    session_id: SESSION_ID,
    session_name: "lab",
    workspace_id: "workspace_64532e59deecf7bb",
    session_class: "standalone",
    lifecycle: "ready",
    provider_id: "shell",
    runner_principal: "local-user",
    runner_instance: "runner_0bed43765b3f47b38e957f9aa9837e79",
    channel_epoch: "1",
    host_instance_id: "host_5dd6168dbe204e5e88a116a7cf66e0f8",
    terminal_epoch: "terminal_68a626fe60be4c069dd3337c4be98535",
    capabilities: ["terminal_surface_v1"],
    ready: true,
  };
}

/** A managed Claude Code agent on the server, whose Host serves Chat. */
function serverAgentSession() {
  return {
    ...remoteSession(),
    session_name: "deploy",
    session_class: "managed",
    provider_id: "claude",
    capabilities: [
      "terminal_surface_v1",
      "agent_runtime_state_v1",
      "provider_conversation_identity_v1",
      "agent_prompt_v1",
    ],
  };
}

function scmStatus() {
  return {
    read: true,
    branch: scmBranch,
    files_read: true,
    files: [{ path: "mobile-qa.txt", status: "?", added: 1, deleted: 0, old_path: null, uncommitted: true }],
    ahead: 0,
    behind: 0,
    base_ref: "main",
    code: null,
    detail: null,
  };
}

/**
 * 버튼을 구조로 찾는다. 라벨로 찾지 않는 이유: `t()`가 jsdom의
 * `navigator.language`("en-US")를 보고 영어를 돌려주기 때문에, 한국어 원문으로
 * 찾으면 시험이 로케일에 묶인다. 번역을 하나 고칠 때마다 시험이 깨지는 것은
 * 배선이 깨진 것과 구별되지 않는다.
 */
function pick<T extends HTMLElement = HTMLButtonElement>(root: HTMLElement, selector: string): T {
  const found = root.querySelector<T>(selector);
  if (!found) throw new Error(`no ${selector} in: ${root.textContent}`);
  return found;
}

/** 설정 화면의 행을 순서가 아니라 id로 찾는다 — 행이 끼어들어도 시험이 그 행을 가리킨다. */
function settingsRow(root: HTMLElement, id: string): HTMLButtonElement {
  return pick(root, `.settings__row[data-row="${id}"]`);
}

/**
 * 손가락 하나로 목록을 끌어내리는 제스처.
 *
 * jsdom 에는 `TouchEvent` 생성자가 없어서 `touches` 를 직접 얹는다. 핸들러가
 * 읽는 것은 `touches[0].clientY` 하나뿐이라 이걸로 충분하고, 진짜 이벤트 경로를
 * 지나므로 배선이 끊기면 이 시험이 먼저 깨진다.
 */
/**
 * 손가락을 줄 위에 얹고 기다린다.
 *
 * jsdom 은 배치를 하지 않으므로 `getBoundingClientRect` 는 전부 0을 준다 — 메뉴가
 * 어디 그려지는지는 `sessionRowMenuPlacement.test.ts` 가 순수 산술로 잡고, 여기서
 * 보는 것은 배선이다.
 */
async function holdRow(row: HTMLElement | undefined): Promise<void> {
  if (!row) throw new Error("no row to hold");
  row.dispatchEvent(
    new PointerEvent("pointerdown", { clientX: 0, clientY: 0, pointerId: 1, bubbles: true }),
  );
  // 진짜 시계로 기다린다. 이 파일은 가짜 타이머를 쓰지 않고, 여기서 켜면 앱이
  // 스스로 걸어 둔 타이머들까지 함께 멈춘다.
  await new Promise((resolve) => setTimeout(resolve, HOLD_DELAY_MS + 20));
}

async function pullDown(root: HTMLElement, distance = 200): Promise<void> {
  const home = root.querySelector<HTMLElement>(".home__body");
  if (!home) throw new Error(`no .home in: ${root.textContent}`);
  const send = (type: string, clientY?: number) => {
    const event = new Event(type, { bubbles: true });
    Object.defineProperty(event, "touches", {
      value: clientY === undefined ? [] : [{ clientY }],
    });
    home.dispatchEvent(event);
  };
  send("touchstart", 0);
  send("touchmove", distance);
  send("touchend");
  await settle();
}

/** 대기 중인 마이크로태스크와 `queueMicrotask` 렌더를 흘려보낸다. */
async function settle(): Promise<void> {
  for (let index = 0; index < 5; index += 1) await Promise.resolve();
  await new Promise((resolve) => setTimeout(resolve, 0));
}

function tapGroup(hub = HUB_ID): void {
  if (!pushActivationChannel?.onmessage) throw new Error("The phone is not listening for taps");
  pushActivationChannel.onmessage({ hub, sessionId: "gone", openWork: true });
}

function holdAnswer() {
  let resume!: () => void;
  const pending = new Promise<void>((resolve) => { resume = resolve; });
  return { pending, resume };
}

async function openTerminal(): Promise<HTMLElement> {
  const root = await launch();
  pick(root, ".work-row__open").click();
  await settle();
  return root;
}

/** Native Return reaches the keyboard adapter through beforeinput after keydown. */
function pressReturn(field: HTMLElement): void {
  field.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", code: "Enter", bubbles: true }));
  field.dispatchEvent(new InputEvent("beforeinput", {
    inputType: "insertLineBreak", bubbles: true, cancelable: true,
  }));
}

interface SentInputSummary {
  case: string;
  text?: string;
  key?: string;
  code?: string;
  ctrlKey?: boolean;
  altKey?: boolean;
}

function sentInputIntents(): SentInputSummary[] {
  const summaries: SentInputSummary[] = [];
  for (const encoded of sentTerminalRecords) {
    const body = decodeTerminalStateRecord(encoded).record.body;
    if (body.case !== "inputIntent") continue;
    const intent = body.value.intent;
    if (intent.case === "text") {
      summaries.push({
        case: "text",
        text: new TextDecoder().decode(intent.value.utf8),
      });
    } else if (intent.case === "key") {
      summaries.push({
        case: "key",
        key: intent.value.key,
        code: intent.value.code,
        ctrlKey: (intent.value.modifiers & (1 << 2)) !== 0,
        altKey: (intent.value.modifiers & (1 << 1)) !== 0,
      });
    } else {
      summaries.push({ case: intent.case ?? "unknown" });
    }
  }
  return summaries;
}

function terminalInput(root: HTMLElement): HTMLTextAreaElement {
  const input = root.querySelector<HTMLTextAreaElement>(".structured-terminal__input");
  if (!input) throw new Error(`no terminal input in: ${root.textContent}`);
  return input;
}

/**
 * The paste screen, reached the way a person reaches it.
 *
 * Through 설정 › 컴퓨터 › 컴퓨터 연결: the tab strip's "+" stands only when the
 * strip has a tab (2026-09-15), and these tests start with an empty session
 * list, so the settings door is the one that is always there.
 *
 * The scan button opens the camera screen first; jsdom has no barcode plugin,
 * so the scan reports itself unavailable and the screen offers the paste route
 * — the same door the mockup puts there for a phone whose camera is refused.
 */
async function openPairing(): Promise<HTMLElement> {
  const root = await launch();
  pick(root, ".work-foot__settings").click();
  await settle();
  pick(root, '.settings__row[data-row="computers"]').click();
  await settle();
  pick(root, ".host-settings__add").click();
  await settle();
  pick(root, ".scan__paste").click();
  await settle();
  return root;
}

async function openAllSessions(): Promise<HTMLElement> {
  return launch();
}

// 파일 전체에 건다. describe 마다 손으로 되돌리면, 새로 추가된 describe 하나가
// 앞선 시험이 채워 둔 컴퓨터 목록을 물려받아 홈의 첫 줄이 서버가 아니게 된다 —
// 그 증상은 이 파일 어디에서도 컴퓨터를 언급하지 않는 시험이 깨지는 모양으로
// 나타난다.
beforeEach(() => {
  invocations.length = 0;
  hubFailures = [];
  hubRows = [];
  hubNewOffered = false;
  removedFailed = false;
  pushActivationChannel = undefined;
  launchTap = undefined;
  rejectNextAccountSwitch = false;
  providerMoveAnswer = async () => ({ outcome: "refused", code: "unsupported" });
  refuseNextAgentSetting = undefined;
  catalogLagsAgentSetting = false;
  lateCatalog = undefined;
  hubCatalogSessions = undefined;
  resumeAnswer = undefined;
  sshTranscriptError = undefined;
  sshFirstEntry = { role: "user", text: "Deploy the fix" };
  discoveredSessions = undefined;
  discoveryError = undefined;
  successorResolution = { state: "unknown" };
  successorError = undefined;
  holdSuccessor = false;
  releaseSuccessor = undefined;
  hubLayouts = {};
  hubUnreachable = false;
  holdHubOpen = false;
  pairFromScanError = undefined;
  hubPreviewError = undefined;
  hubProbeError = undefined;
  hubProbeListError = undefined;
  hubProbeServersError = undefined;
  holdHubProbe = false;
  hubOpenError = new Error("연결하지 못했습니다");
  hubNewerPhoneFeature = undefined;
  appStoreVersion = undefined;
  installSource = "app_store";
  vi.stubGlobal("fetch", async (input: RequestInfo | URL) => {
    if (appStoreVersion === undefined || !String(input).startsWith("https://itunes.apple.com/lookup?"))
      throw new TypeError("offline");
    return Response.json({ resultCount: 1, results: [{ version: appStoreVersion }] });
  });
  releaseHubOpen = undefined;
  holdNextWritableAttach = false;
  releaseHeldWritableAttach = undefined;
  holdNextDetach = false;
  releaseHeldDetach = undefined;
  document.documentElement.removeAttribute("data-keyboard");
  sentTerminalRecords.length = 0;
  grantedTerminalCapabilities = ["terminal_surface_v1"];
  queuedRecords.length = 0;
  terminalReads.clear();
  pendingTerminalReads.clear();
  rejectNextTerminalSend = false;
  holdHubList = false;
  releaseHubList = undefined;
  failHubList = false;
  holdServerList = false;
  releaseServerList = undefined;
  failServerList = false;
  holdServerMutation = undefined;
  releaseServerMutation = undefined;
  failServerMutation = false;
  holdServerDiscovery = false;
  releaseServerDiscovery = undefined;
  holdCensus = false;
  releaseCensus = undefined;
  failReset = false;
  serverRows = undefined;
  failPublicKey = false;
  rejectHubForget = false;
  nextAttachment = 0;
  activeAttachmentId = undefined;
  finishScmWrite = undefined;
  scmBranch = "main";
  openedUrls.length = 0;
  failOpen = false;
  copiedTexts.length = 0;
  failCopy = false;
  impacts.length = 0;
  biometricStatus = () => Promise.reject(new Error("plugin not found"));
  biometricAuth = () => Promise.reject(new Error("plugin not found"));
  pickedPath = undefined;
  storedPublicKeyLine = PUBLIC_KEY_LINE;
  sentNotifications.length = 0;
  notificationPermission = "default";
  pushSupported = false;
  pushFailure = null;
  pushCode = undefined;
  pluginPermissionCache = "default";
  permissionRequests = 0;
  sheetAnswer = "granted";
  localStorage.clear();
});

describe("네이티브 플러그인 흉내", () => {
  it("플러그인 모듈은 모듈 단위로 흉내낸다", async () => {
    invocations.length = 0;
    const { openUrl } = await import("@tauri-apps/plugin-opener");
    await openUrl("https://x/");
    expect(openedUrls).toEqual(["https://x/"]);
    expect(invocations).toEqual([]);
  });

  it("알림 플러그인도 모듈 단위로 흉내낸다", async () => {
    invocations.length = 0;
    const { isPermissionGranted, sendNotification } = await import("@tauri-apps/plugin-notification");
    expect(await isPermissionGranted()).toBeNull();
    sendNotification({ title: "x" });
    expect(sentNotifications).toEqual([{ title: "x" }]);
    expect(invocations).toEqual([]);
  });
});

let disposeApp: (() => void) | undefined;
afterEach(() => {
  // A terminal's field polls its caret while it is focused, and a poll left
  // running past the last test fires after the file's document is gone. Leave
  // the field, as a person would, and say the selection changed: a field the
  // screen has already re-rendered away lets go of its poll on that.
  (document.activeElement as HTMLElement | null)?.blur();
  disposeApp?.();
  disposeApp = undefined;
  document.dispatchEvent(new Event("selectionchange"));
});

// The first `import("./app")` loads the whole app. On a cold checkout that
// takes seconds, and it used to come out of the time limit of whichever test
// started the app first (#3641). Loading is collection work, as a static
// import is, so it happens here, where no test's or hook's limit runs. Every
// later `import("./app")`, also after `vi.resetModules()`, only evaluates
// the loaded modules again.
await import("./app");

async function launch(): Promise<HTMLElement> {
  disposeApp?.();
  const { startApp } = await import("./app");
  const root = document.createElement("div");
  document.body.replaceChildren(root);
  disposeApp = startApp(root);
  await settle();
  return root;
}

/**
 * 키보드가 화면 아래를 `covered` 만큼 덮은 것으로 뷰포트를 세우고 알린다.
 *
 * 앱은 포커스가 아니라 **레이아웃 뷰포트와 보이는 뷰포트의 차이**로 키보드를
 * 읽는다(`publishViewport`). 0 을 주면 키보드가 내려간 것이다.
 */
function coverViewport(covered: number): void {
  Object.defineProperty(window, "visualViewport", {
    configurable: true,
    value: {
      height: window.innerHeight - covered,
      offsetTop: 0,
      scale: 1,
      addEventListener: () => {},
      removeEventListener: () => {},
    },
  });
  window.dispatchEvent(new Event("resize"));
}

function clearViewport(): void {
  Object.defineProperty(window, "visualViewport", {
    configurable: true,
    value: undefined,
  });
}

describe("세션 출력 배선", () => {
  beforeEach(() => {
    invocations.length = 0;
    refuseWritableAttach = false;
    censusReports = [
      {
        server_id: "lab",
        server_label: "Loopback lab",
        outcome: { state: "listed", sessions: [remoteSession()] },
      },
    ];
    vi.resetModules();
  });

  it("attach까지 도달하면 터미널이 서버가 말한 크기로 열린다", async () => {
    const root = await openTerminal();

    expect(invocations.map((entry) => entry.command)).toContain("attach_session");
    expect(root.querySelector(".terminal")).not.toBeNull();
    await vi.waitFor(() => expect(root.textContent).toContain("ready"));
    // 쓰기로 붙는 것이 기본이므로 읽기 전용 경고는 없어야 한다.
    expect(root.textContent).not.toContain(
      t("읽기 전용({role}) — 입력은 전달되지 않습니다", { role: "observer" }),
    );
  });

  it("opens a managed agent on a server on Chat over the phone's own SSH connection", async () => {
    censusReports = [{
      server_id: "lab",
      server_label: "Loopback lab",
      outcome: { state: "listed", sessions: [serverAgentSession()] },
    }];
    const root = await openTerminal();

    expect(pick(root, '.session__view[data-view="chat"]').getAttribute("aria-selected")).toBe("true");
    await vi.waitFor(() => expect(root.querySelectorAll(".chat__row")).toHaveLength(2));
    expect(root.textContent).toContain("Deployed.");
    const asked = invocations.find((entry) => entry.command === "ssh_conversation_transcript");
    expect(asked?.args).toMatchObject({
      serverId: "lab",
      session: {
        session_id: SESSION_ID,
        workspace_id: "workspace_64532e59deecf7bb",
        terminal_epoch: "terminal_68a626fe60be4c069dd3337c4be98535",
      },
    });
    expect(invocations.map((entry) => entry.command)).not.toContain("hub_conversation_transcript");
    // The terminal keeps running under the chat on the same writable attach.
    const attaches = invocations.filter((entry) => entry.command === "attach_session");
    expect(attaches).toHaveLength(1);
    expect(attaches[0].args.writable).toBe(true);

    pick(root, '.session__view[data-view="terminal"]').click();
    await settle();
    expect(root.querySelector(".chat")).toBeNull();
    expect(root.querySelector(".tray")).not.toBeNull();
  });

  it("shows an image a server's transcript names, read from the server over SSH", async () => {
    censusReports = [{
      server_id: "lab",
      server_label: "Loopback lab",
      outcome: { state: "listed", sessions: [serverAgentSession()] },
    }];
    sshFirstEntry = {
      role: "user",
      text: "[Image #1] [Image #2] Deploy the fix",
      images: [
        { record: 4096, index: 0, media_type: "image/png", byte_size: 8, paste_id: 1 },
        { record: 4096, index: 1, media_type: "image/png", byte_size: 8, paste_id: 2 },
      ],
    };
    const root = await openTerminal();

    await vi.waitFor(() => expect(root.querySelectorAll(".chat__image-picture")).toHaveLength(2));
    // One read of the message's record for both of its thumbnails.
    const asked = invocations.filter((entry) => entry.command === "ssh_conversation_images");
    expect(asked).toHaveLength(1);
    expect(asked[0].args).toEqual({
      serverId: "lab",
      session: expect.objectContaining({ session_id: SESSION_ID }),
      conversationId: "server-conversation",
      record: 4096,
      attached: false,
    });
    expect(invocations.map((entry) => entry.command)).not.toContain("hub_conversation_image");
    expect(root.textContent).toContain("Deploy the fix");
    expect(root.textContent).not.toContain("[Image #");
  });

  it("gives way to the terminal when the server's Dure CLI predates Chat", async () => {
    censusReports = [{
      server_id: "lab",
      server_label: "Loopback lab",
      outcome: { state: "listed", sessions: [serverAgentSession()] },
    }];
    sshTranscriptError = {
      code: "conversation_server_update_required",
      message: "unsupported protocol version",
    };
    const root = await openTerminal();

    await vi.waitFor(() =>
      expect(pick(root, '.session__view[data-view="terminal"]').getAttribute("aria-selected")).toBe("true"),
    );
    expect(root.textContent).toContain(t("chat.fallback.updateServer"));
    expect(root.querySelector(".tray")).not.toBeNull();
  });

  describe("a message to a server's agent while it works (#2007)", () => {
    /** The server's Host reports the agent mid-turn, and the program says it works. */
    const working = (): Uint8Array =>
      new TextEncoder().encode(
        JSON.stringify({
          kind: "control",
          body: {
            kind: "agent_runtime_state",
            payload: {
              terminal_epoch: "epoch-1",
              revision: "2",
              observed_through_output_seq: "1",
              lifecycle: "running",
              activity: "working",
              attention: "none",
              turn_completed_count: "1",
              source: "provider_event",
              program_status: { state: "working" },
            },
          },
        }),
      );
    const listing = (capabilities: readonly string[]) => [{
      server_id: "lab",
      server_label: "Loopback lab",
      outcome: { state: "listed" as const, sessions: [{ ...serverAgentSession(), capabilities: [...capabilities] }] },
    }];
    const sendFromChat = (root: HTMLElement, text: string) => {
      const input = root.querySelector<HTMLTextAreaElement>(".chat__input");
      if (!input) throw new Error("no chat composer");
      input.value = text;
      input.dispatchEvent(new Event("input"));
      pick(root, ".chat__send").click();
    };

    it("sends at once, declaring that the provider's prompt takes it, where the server's Host does", async () => {
      censusReports = listing([...serverAgentSession().capabilities, "agent_prompt_while_working_v1"]);
      queuedRecords.push(working());
      const root = await openTerminal();
      await vi.waitFor(() => expect(root.querySelectorAll(".chat__row")).toHaveLength(2));
      await settle();

      sendFromChat(root, "Also lint");
      await vi.waitFor(() => expect(root.textContent).toContain(t("chat.sentWhileWorking")));
      expect(invocations.find((entry) => entry.command === "ssh_agent_prompt")?.args).toMatchObject({
        serverId: "lab",
        session: { session_id: SESSION_ID },
        text: "Also lint",
        acceptsInputWhileWorking: true,
      });
    });

    it("keeps the message on the phone where the server's Host predates it", async () => {
      censusReports = listing(serverAgentSession().capabilities);
      queuedRecords.push(working());
      const root = await openTerminal();
      await vi.waitFor(() => expect(root.querySelectorAll(".chat__row")).toHaveLength(2));
      await settle();

      sendFromChat(root, "Also lint");
      await settle();
      expect(root.querySelector(".chat__row--queued")?.textContent).toContain("Also lint");
      expect(invocations.map((entry) => entry.command)).not.toContain("ssh_agent_prompt");
    });
  });

  it("keeps a shell on a server on the terminal only", async () => {
    const root = await openTerminal();
    expect(root.querySelector(".session__views")).toBeNull();
    expect(invocations.map((entry) => entry.command)).not.toContain("ssh_conversation_transcript");
  });

  it("passes the attached Host's wheel capability through to mobile finger scrolling", async () => {
    grantedTerminalCapabilities = ["terminal_surface_v1", "terminal_viewport_wheel_v1"];
    const root = await openTerminal();
    await vi.waitFor(() => expect(root.textContent).toContain("ready"));
    const input = terminalInput(root);
    const host = input.parentElement!;
    for (const [type, clientY] of [["touchstart", 100], ["touchmove", 180], ["touchend", 180]] as const) {
      const event = new Event(type, { bubbles: true, cancelable: true });
      Object.defineProperty(event, "touches", { value: [{ identifier: 1, clientX: 100, clientY }] });
      host.dispatchEvent(event);
    }
    await vi.waitFor(() => expect(sentTerminalRecords.some(bytes => {
      const body = decodeTerminalStateRecord(bytes).record.body;
      return body.case === "viewportIntent" && body.value.intent.case === "wheel" && body.value.intent.value.wheelDeltaY < 0;
    })).toBe(true));
  });

  /** The Work list is the way to another session (#3089): what the terminal's Space-grouped switcher reached stands on it. */
  it("lists a computer's plain shell and an SSH host's terminals, and goes from one terminal to another in two taps", async () => {
    hubRows = [hubRow()];
    hubCatalogSessions = [{ ...remoteSession(), session_id: "hub-shell", session_name: "zsh-box", provider_id: "local-shell", box_id: "this-laptop", box_label: "맥북" }];
    censusReports = [
      {
        server_id: "lab",
        server_label: "Loopback lab",
        outcome: { state: "listed", sessions: [remoteSession(), { ...remoteSession(), session_id: "other-session", session_name: "other" }] },
      },
    ];
    const root = await launch();
    const row = (name: string) =>
      [...root.querySelectorAll<HTMLButtonElement>(".work-row__open")].find((open) => open.querySelector(".work-row__name")?.textContent === name);
    const title = () => root.querySelector(".session__header .session__title")?.textContent;
    await vi.waitFor(() => expect(["zsh-box", "lab", "other"].map((name) => Boolean(row(name)))).toEqual([true, true, true]));
    pick(root, ".work-row__open:not(:disabled)[data-session-id='hub-shell']").click();
    await settle();
    expect(title()).toBe("zsh-box");

    for (const name of ["lab", "other"]) {
      pick(root, ".session__header .session__back").click();
      await settle();
      row(name)?.click();
      await settle();
      expect(title()).toBe(name);
    }
  });

  it("goes back to the Work list from a session started in a host's settings, one tap from another terminal", async () => {
    createRefusal = false;
    censusReports = [
      {
        server_id: "lab",
        server_label: "Loopback lab",
        outcome: { state: "listed", sessions: [{ ...remoteSession(), session_id: "other-session", session_name: "other" }] },
      },
    ];
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    pick(root, ".settings__host").click();
    pick(root, ".host-settings__list-row").click();
    await settle();
    pick(root, ".host-settings__start").click();
    await settle();
    expect(root.querySelector(".session__header .session__title")?.textContent).toBe("lab");

    pick(root, ".session__header .list-back").click();
    await settle();
    pick(root, ".work-row__open[data-session-id='other-session']").click();
    await settle();
    expect(root.querySelector(".session__header .session__title")?.textContent).toBe("other");
  });

  it("늦은 attach 실패가 더 최근에 연 세션을 관찰 attach로 덮지 않는다", async () => {
    censusReports = [
      {
        server_id: "lab",
        server_label: "Loopback lab",
        outcome: {
          state: "listed",
          sessions: [
            remoteSession(),
            {
              ...remoteSession(),
              session_id: "newer-session",
              session_name: "newer",
            },
          ],
        },
      },
    ];
    holdNextWritableAttach = true;
    const root = await launch();

    root.querySelectorAll<HTMLButtonElement>(".work-row__open")[0]?.click();
    await Promise.resolve();
    root.querySelectorAll<HTMLButtonElement>(".work-row__open")[1]?.click();
    await settle();
    expect(root.textContent).toContain("newer");

    releaseHeldWritableAttach?.("superseded");
    await settle();

    const attaches = invocations.filter((entry) => entry.command === "attach_session");
    expect(attaches.map((entry) => entry.args.writable)).toEqual([true, true]);
    expect(root.textContent).toContain("newer");
    expect(root.querySelector(".terminal")).not.toBeNull();
  });

  /**
   * 붙는 데는 네트워크 너머 노트북이 필요하고 몇 초가 걸린다. 그동안 화면이
   * 전혀 변하지 않으면 느린 연결과 빗나간 터치를 구별할 수 없다.
   *
   * 눌린 그 줄이 말한다 — 상태 점 자리에 로더가 선다.
   */
  it("붙는 동안 그 줄이 로더로 답한다", async () => {
    holdNextWritableAttach = true;
    const root = await launch();

    expect(root.querySelector(".dure-loader:not(.session__state)")).toBeNull();

    pick(root, ".work-row__open").click();
    await settle();

    const spinning = root.querySelector(".work-row__open .dure-loader");
    expect(spinning).not.toBeNull();
    // 시안 스펙: 점 여섯 개, 12시부터 60°씩.
    expect(spinning?.querySelectorAll("i")).toHaveLength(6);
    // 로더는 상태 점을 **대신한다** — 둘 다 서면 한 줄이 두 가지를 주장한다.
    expect(root.querySelector(".work-row__open .agent-status-dot")).toBeNull();

    releaseHeldWritableAttach?.("success");
    await settle();

    expect(root.querySelector(".dure-loader:not(.session__state)")).toBeNull();
  });

  /**
   * 실패해도 로더는 내려가야 한다. 영원히 도는 점은 앱이 멈춘 것으로 읽힌다.
   */
  it("붙지 못해도 로더는 내려간다", async () => {
    refuseWritableAttach = true;
    holdNextWritableAttach = true;
    const root = await launch();

    pick(root, ".work-row__open").click();
    await settle();
    releaseHeldWritableAttach?.("success");
    await settle();

    expect(root.querySelector(".dure-loader:not(.session__state)")).toBeNull();
  });

  it("attach 중 뒤로 가면 늦게 성공한 controller 연결을 즉시 놓는다", async () => {
    holdNextWritableAttach = true;
    const root = await launch();

    pick(root, ".work-row__open").click();
    await Promise.resolve();
    pick(root, ".work-foot__settings").click();
    await settle();
    releaseHeldWritableAttach?.("success");
    await settle();

    expect(root.querySelector(".terminal")).toBeNull();
    expect(invocations.map((entry) => entry.command)).toContain("detach_session");
    const attaches = invocations.filter((entry) => entry.command === "attach_session");
    expect(attaches.map((entry) => entry.args.writable)).toEqual([true]);
  });

  it("늦은 attach 정리가 그 뒤에 열린 세션을 끊지 않는다", async () => {
    censusReports = [
      {
        server_id: "lab",
        server_label: "Loopback lab",
        outcome: {
          state: "listed",
          sessions: [
            remoteSession(),
            {
              ...remoteSession(),
              session_id: "newer-session",
              session_name: "newer",
            },
          ],
        },
      },
    ];
    holdNextWritableAttach = true;
    const root = await launch();
    root.querySelectorAll<HTMLButtonElement>(".work-row__open")[0]?.click();
    await Promise.resolve();
    pick(root, ".work-foot__settings").click();
    await settle();

    holdNextDetach = true;
    releaseHeldWritableAttach?.("success");
    await settle();

    // Back out of the 설정 screen the header button opened.
    pick(root, ".settings .icon-tap").click();
    await settle();
    root.querySelectorAll<HTMLButtonElement>(".work-row__open")[1]?.click();
    await settle();
    const newerAttachmentId = activeAttachmentId;

    releaseHeldDetach?.();
    await settle();

    expect(activeAttachmentId).toBe(newerAttachmentId);
    expect(root.querySelector(".session__title")?.textContent).toBe("newer");
    const detach = invocations.find(
      (entry) => entry.command === "detach_session" && entry.args.attachmentId !== null,
    );
    expect(detach?.args.attachmentId).not.toBe(newerAttachmentId);
  });

  it("지연된 Back 정리가 다시 연 세션을 끊지 않는다", async () => {
    censusReports = [
      {
        server_id: "lab",
        server_label: "Loopback lab",
        outcome: {
          state: "listed",
          sessions: [
            remoteSession(),
            {
              ...remoteSession(),
              session_id: "newer-session",
              session_name: "newer",
            },
          ],
        },
      },
    ];
    const root = await launch();
    root.querySelectorAll<HTMLButtonElement>(".work-row__open")[0]?.click();
    await settle();

    holdNextDetach = true;
    // 세션 화면의 뒤로 가기. 시안의 유리 헤더로 바뀌면서 선택자가 옮겨졌다.
    const back = pick(root, ".session__header .icon-tap");
    back.click();
    back.click();
    await settle();

    root.querySelectorAll<HTMLButtonElement>(".work-row__open")[1]?.click();
    await settle();
    const newerAttachmentId = activeAttachmentId;

    releaseHeldDetach?.();
    await settle();

    expect(activeAttachmentId).toBe(newerAttachmentId);
    expect(root.querySelector(".session__title")?.textContent).toBe("newer");
  });

  it.each([
    ["en", "Enable input", "Waiting for response"],
    ["ko", "입력 켜기", "응답 대기"],
  ] as const)("localizes the watch-only action and announcements in %s", async (language, action, status) => {
    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
    refuseWritableAttach = true;
    const root = await openTerminal();
    expect(document.documentElement.lang).toBe(language);
    expect(pick(root, ".banner__action").textContent).toBe(action);
    expect(root.querySelector(".session__state")?.getAttribute("aria-label")).toBe(status);
    expect(terminalInput(root).disabled).toBe(true);
  });

  /**
   * 관찰로 떨어진 attach는 키를 보내지 않는다.
   *
   * 보내고 서버에서 거부당하는 것과, 아예 보내지 않는 것은 다르다. 앞의 것은
   * 사용자가 고칠 수 없는 오류를 터미널에 찍는다. 그리고 관찰 attach는 리스를
   * 쥐지 않는다는 것이 이 앱이 노트북에게 하는 약속이라, 그 약속을 코드가
   * 아니라 시험이 지켜야 한다.
   */
  it("관찰로 떨어지면 키 입력 경로가 아예 걸리지 않는다", async () => {
    refuseWritableAttach = true;

    const root = await openTerminal();
    const input = terminalInput(root);
    expect(input.disabled).toBe(true);
    input.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", code: "Escape" }));
    await settle();

    expect(sentInputIntents().some((intent) => intent.case === "key")).toBe(false);
  });

  it("기본 attach에서 텍스트와 Enter가 semantic intent로 간다", async () => {
    const root = await openTerminal();
    const input = terminalInput(root);
    input.value = "안녕";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    pressReturn(input);
    await settle();

    expect(sentInputIntents()).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ case: "text", text: "안녕" }),
        expect.objectContaining({ case: "key", key: "Enter", code: "Enter" }),
      ]),
    );
    expect(invocations.map((entry) => entry.command)).not.toContain("send_session_input");
  });

  /**
   * 거부된 "입력 켜기"가 화면을 죽은 attach 위에 남기지 않는다.
   *
   * 이 시험이 잡는 실패: 승격 실패를 직전 화면으로 되돌리는 것. `attach_session`은
   * 실패할 수 있는 어떤 일보다 *먼저* 기존 attach를 끊으므로, 터미널 화면에서
   * 거부되면 직전 화면 = 이미 죽은 attach를 가리키는 터미널이다. 사용자에게는
   * 읽기 전용 배너와 다시는 바이트가 오지 않는 빈 터미널로 보인다.
   *
   * 그리고 이건 드문 거부가 아니다 — 노트북 소유자가 그 세션의 리스를 쥐고
   * 있으면 ControllerConflict가 나고, 그게 이 버튼의 가장 흔한 실패다.
   */
  it("입력 켜기가 거부되면 관찰로 되돌아가고 이유를 남긴다", async () => {
    refuseWritableAttach = true;
    const root = await openTerminal();

    pick(root, ".banner__action").click();
    await settle();

    const attaches = invocations.filter((entry) => entry.command === "attach_session");
    // 최초 attach(쓰기 시도 → 거부 → 관찰), 그리고 버튼이 같은 일을 한 번 더.
    expect(attaches.map((entry) => entry.args.writable)).toEqual([true, false, true, false]);
    // 화면이 살아있는 attach 위에 있어야 한다.
    expect(root.querySelector(".terminal")).not.toBeNull();
    // 그리고 왜 켤 수 없었는지가 남아야 한다 — 사람이 읽는 말로.
    expect(root.textContent).toContain(t("읽기 전용 — 다른 곳에서 입력 중입니다"));
    // 프로토콜 문장은 화면에 나오지 않는다. 예전에는 위쪽 빨간 배너에
    // `Hmux Host refused attach (ControllerConflict): … (hmux_controller_conflict)`
    // 가 그대로 떴고, 세션이 **열렸는데도** 열리지 않은 것처럼 읽혔다.
    expect(root.textContent).not.toContain("hmux_controller_conflict");
    expect(root.querySelector(".toast--destructive")).toBeNull();
  });
});

/**
 * 첫 화면이 무엇을 말하는가.
 *
 * 이 앱의 핵심 약속은 "노트북이 꺼져 있어도 폰이 서버에 직접 물어본다"이고,
 * 그 약속이 깨지는 방식은 조용하다 — 한 서버가 대답하지 못하면 목록이 짧아질
 * 뿐이고, 사용자는 없는 세션을 죽은 세션으로 읽는다.
 */
describe("전체 세션 화면", () => {
  beforeEach(() => {
    invocations.length = 0;
    censusReports = [];
    vi.resetModules();
  });

  it("앱을 열면 버튼을 누르지 않아도 모든 서버에 물어본다", async () => {
    censusReports = [
      {
        server_id: "lab",
        server_label: "Loopback lab",
        outcome: { state: "listed", sessions: [remoteSession()] },
      },
    ];

    const root = await launch();

    expect(invocations.map((entry) => entry.command)).toContain("take_session_census");
    expect(root.querySelector(".work-row__name")?.textContent).toBe("lab");
  });

  /** 다른 기계의 같은 이름 세션을 구분할 수 있어야 한다. */
  it("names the server of each of two sessions that have one name", async () => {
    censusReports = [
      {
        server_id: "a",
        server_label: "가 서버",
        outcome: { state: "listed", sessions: [{ ...remoteSession(), session_id: "session-a" }] },
      },
      {
        server_id: "b",
        server_label: "나 서버",
        outcome: { state: "listed", sessions: [{ ...remoteSession(), session_id: "session-b" }] },
      },
    ];

    const root = await openAllSessions();

    // Two rows named "lab": each says which server it is on.
    const rows = [...root.querySelectorAll(".work-row__open")].map((node) => node.textContent ?? "");
    expect(rows).toHaveLength(2);
    for (const location of ["가 서버", "나 서버"])
      expect(rows.some((row) => row.includes(location))).toBe(true);
  });

  // QA606: Home no longer duplicates connection failures as server cards.
  it("keeps sessions without rendering unanswered-server cards", async () => {
    censusReports = [
      {
        server_id: "a",
        server_label: "가 서버",
        outcome: { state: "listed", sessions: [remoteSession()] },
      },
      {
        server_id: "b",
        server_label: "죽은 서버",
        outcome: {
          state: "not_provisioned",
          detail: "bash: hmux: command not found",
        },
      },
      {
        server_id: "c",
        server_label: "느린 서버",
        outcome: { state: "timed_out", seconds: 12 },
      },
    ];

    const root = await openAllSessions();

    const failures = root.querySelector(".failures");
    expect(failures).toBeNull();
    expect(root.textContent).not.toContain("죽은 서버");
    expect(root.textContent).not.toContain("느린 서버");
    expect(root.textContent).not.toContain("command not found");
    // 그래도 살아 있는 세션은 목록에 남아 있어야 한다.
    expect(root.querySelectorAll(".work-row__open").length).toBe(1);
  });

  it("아무도 대답하지 않은 것을 세션이 없는 것으로 말하지 않는다", async () => {
    censusReports = [
      {
        server_id: "a",
        server_label: "가 서버",
        outcome: { state: "unreachable", code: "x", detail: "y" },
      },
    ];

    const root = await openAllSessions();

    expect(root.textContent).toContain(t("연결하지 못했습니다"));
    expect(root.textContent).not.toContain(t("실행 중인 세션이 없습니다"));
  });
});

describe("페어링", () => {
  beforeEach(() => {
    invocations.length = 0;
    censusReports = [];
    pairFromScanError = undefined;
    vi.resetModules();
  });

  /**
   * 카메라 없이 같은 경로를 끝까지 태운다. 페어링 명령이 스캔한 *문자열*만 받기
   * 때문에 가능한 일이고, 그것이 이 흐름을 폰 없이 검증할 수 있게 하는 설계다.
   */
  it("붙여넣은 코드로 페어링하면 서버 목록과 실패한 서버가 함께 나온다", async () => {
    const root = await openPairing();

    const area = root.querySelector("textarea");
    if (!area) throw new Error("no paste field");
    // `hmux pair start --print-payload`가 실제로 찍는 문자열 모양. JSON이 아니다.
    area.value = "hmux-pair:1?a=192.168.0.12&p=47821&t=dG9rZW4&k=ssh-ed25519&f=Zg&e=1800000000000";
    pick(root, ".paste__submit").click();
    await settle();

    const call = invocations.find((entry) => entry.command === "pair_from_scan");
    expect(call?.args.scanned).toContain("hmux-pair:1?");
    expect(root.textContent).toContain("Loopback lab");
    // 노트북이 등록하지 못한 서버는 반드시 이름을 부른다.
    expect(root.textContent).toContain("오래된 서버");
    expect(root.textContent).toContain("hmux 설치 실패");
  });

  it("영어 화면은 잘못된 페어링 코드의 백엔드 한국어를 노출하지 않는다", async () => {
    pairFromScanError = {
      code: "pairing_not_a_code",
      message: "hmux 페어링 코드가 아닙니다",
    };
    const root = await openPairing();
    const area = root.querySelector("textarea");
    if (!area) throw new Error("no paste field");
    area.value = "not-a-pairing-code";

    pick(root, ".paste__submit").click();
    await settle();

    expect(root.querySelector(".toast__title")?.textContent).toBe(
      "This is not a Dure pairing code. Show a pairing code in Dure on your computer under Settings › Phone.",
    );
    expect(root.querySelector(".toast__detail")).toBeNull();
  });

  it("says to reset the device when this phone could not save the pairing key", async () => {
    pairFromScanError = {
      code: "identity_not_kept",
      message: "keep the SSH key failed: the keychain refused (-26276); Reset device in Settings, then pair again",
    };
    const root = await openPairing();
    const area = root.querySelector("textarea");
    if (!area) throw new Error("no paste field");
    area.value = "hmux-pair:1?a=192.168.0.12&p=47821&t=dG9rZW4&k=ssh-ed25519&f=Zg&e=1800000000000";

    pick(root, ".paste__submit").click();
    await settle();

    expect(root.querySelector(".toast__title")?.textContent).toBe(t("pairing.error.keyNotSaved"));
    expect(root.querySelector(".toast__detail")?.textContent).toBe("identity_not_kept");
  });

  it.each(["not-a-pairing-code", ""])("keeps live pairing edits when dismissing an error (initial=%s)", async (initial) => {
    pairFromScanError = { code: "pairing_not_a_code", message: "Invalid pairing code" };
    const root = await openPairing();
    const area = root.querySelector<HTMLTextAreaElement>(".paste__payload")!;
    area.value = initial;
    pick(root, ".paste__submit").click();
    await settle();
    const draft = root.querySelector<HTMLTextAreaElement>(".paste__payload")!;
    const name = root.querySelector<HTMLInputElement>(".paste__label")!;
    draft.value = `${initial}-edited`;
    draft.dispatchEvent(new Event("input", { bubbles: true }));
    name.value = "Edited phone";
    name.dispatchEvent(new Event("input", { bubbles: true }));
    expect(root.querySelector(".paste__payload")).toBe(draft);
    pick(root, ".toast__close").click();
    expect(root.querySelector<HTMLTextAreaElement>(".paste__payload")?.value).toBe(`${initial}-edited`);
    expect(root.querySelector<HTMLInputElement>(".paste__label")?.value).toBe("Edited phone");
  });

  /**
   * 스캔은 windowed 모드라 화면을 떠난 뒤에도 카메라가 계속 읽는다. 떠난
   * 화면의 답이 도착해 지금 화면을 갈아끼우면, 폰이 제멋대로 움직이는 것으로
   * 보인다 — 방금 붙여넣던 칸이 사라지는 식이다.
   */
  it("떠난 스캔의 늦은 답이 화면을 빼앗지 않는다", async () => {
    const root = await launch();

    pick(root, ".work-foot__settings").click();
    await settle();
    pick(root, '.settings__row[data-row="computers"]').click();
    await settle();
    pick(root, ".host-settings__add").click();
    // 답이 오기 전에 닫는다. 스캔 화면은 카메라를 열기 전에 이미 떠 있다.
    pick(root, ".scan .icon-tap").click();
    await settle();

    expect(root.querySelector(".scan")).toBeNull();
  });

  /** Where the private key is kept, and that it is a software key. */
  it("the pairing screen says where the key is kept", async () => {
    const root = await openPairing();

    expect(root.querySelector(".pair-warning")?.textContent).toBe(sshKeyStorageNotice());
  });
});

/**
 * 폰이 터미널을 실제로 몰 수 있는가.
 *
 * 소프트 키보드에는 Ctrl 도 Esc 도 방향키도 없다. 시안의 트레이가 그것들을
 * 보내는 자리이고, 여기서 고정하는 것은 **무엇이 전선에 나가는가**다.
 */
describe("세션 화면의 키 트레이", () => {
  beforeEach(() => {
    invocations.length = 0;
    refuseWritableAttach = false;
    censusReports = [
      {
        server_id: "lab",
        server_label: "Loopback lab",
        outcome: { state: "listed", sessions: [remoteSession()] },
      },
    ];
  });

  it("칩을 누르면 그 키의 semantic intent가 세션으로 간다", async () => {
    const root = await openTerminal();

    const esc = [...root.querySelectorAll<HTMLButtonElement>(".tray__key")].find(
      (chip) => chip.textContent === "Esc",
    );
    esc?.click();
    await settle();

    expect(sentInputIntents()).toContainEqual(
      expect.objectContaining({ case: "key", key: "Escape", code: "Escape" }),
    );
    expect(invocations.map((entry) => entry.command)).not.toContain("send_session_input");
  });

  /**
   * 손가락은 Ctrl 을 누른 채 다른 키를 못 누른다. Ctrl 은 걸어 두고 다음
   * 누름에만 붙으며, 그 자체로는 아무것도 보내지 않는다.
   */
  /**
   * 손가락은 Ctrl 을 누른 채 다른 키를 못 누른다. Ctrl 은 걸어 두고 다음
   * 누름에만 붙으며, 그 자체로는 아무것도 보내지 않는다.
   *
   * 바이트가 어떻게 변하는지는 `terminalKeys.test.ts` 가 단위로 고정한다.
   * 여기서 보는 것은 배선이다 — 눌렀을 때 화면이 걸린 상태가 되는가, 그리고
   * 그때 전선으로 아무것도 나가지 않는가.
   */
  it("Ctrl은 아무것도 보내지 않고 다음 키를 기다린다", async () => {
    const root = await openTerminal();

    const ctrl = () =>
      [...root.querySelectorAll<HTMLButtonElement>(".tray__key")].find(
        (chip) => chip.textContent === "Ctrl",
      );
    ctrl()?.click();
    await settle();

    expect(sentInputIntents().filter((intent) => intent.case === "key")).toEqual([]);
    expect(ctrl()?.getAttribute("aria-pressed")).toBe("true");

    // 다시 누르면 걸어 둔 것을 되돌린다 — 마음을 바꾼 사람이 취소할 방법.
    ctrl()?.click();
    await settle();
    expect(ctrl()?.getAttribute("aria-pressed")).toBe("false");
  });

  /**
   * 대화창을 눌러서 치기 시작하는 것이 프롬프트를 넣는 자연스러운 몸짓이다.
   * 그런데 그 탭은 터미널이 제 안에 들고 있는 칸에 포커스를 줬고, 그래서 줄이
   * **두 군데**에서 쓰였다 — 트레이는 그 줄을 몰랐다. 그 결과 프롬프트는 최근
   * 목록에 남지 않았고 보내기 단추도 나타나지 않았다(2026-09-04 사용자 보고).
   * 세션에 치는 칸은 하나다.
   */
  it("대화창을 눌러도 트레이의 칸이 올라온다", async () => {
    const root = await openTerminal();
    const box = root.querySelector<HTMLTextAreaElement>(".tray__box");
    if (!box) throw new Error("no input");

    pick(root, ".session__terminal").click();
    await settle();

    expect(document.activeElement).toBe(box);
  });

  /**
   * 엔터는 키를 치는 손이 누르는 것이다. 그 줄을 기록하느라 화면을 다시 그리면
   * 방금 친 칸이 사라지고 키보드가 명령 사이마다 내려간다.
   */
  it("엔터로 남긴 줄이 최근 목록에 들어가고 키보드는 그대로다", async () => {
    const root = await openTerminal();
    const box = root.querySelector<HTMLTextAreaElement>(".tray__box");
    if (!box) throw new Error("no input");
    box.focus();

    box.value = "git status";
    box.dispatchEvent(new Event("input", { bubbles: true }));
    pressReturn(box);
    await settle();

    expect(document.activeElement).toBe(box);
    expect(root.querySelector(".tray__box")).toBe(box);

    pick(root, ".tray__toggle--history").click();
    await settle();
    expect(root.querySelector(".history-item__text")?.textContent).toBe("git status");
  });

  it.each(["Send click", "native Enter"])(
    "clears Send visibility after %s and restores it only for new input",
    async (method) => {
      const root = await openTerminal();
      const box = root.querySelector<HTMLTextAreaElement>(".tray__box");
      if (!box) throw new Error("no input");
      const row = pick(root, ".tray__row");
      const send = pick(root, ".tray__send");
      const saves = vi.spyOn(Storage.prototype, "setItem");
      try {
        box.focus();
        expect(row.classList.contains("tray__row--sending")).toBe(false);
        for (const [index, text] of ["git status", "echo 한글"].entries()) {
          box.value = text;
          box.dispatchEvent(new Event("input", { bubbles: true }));
          expect(row.classList.contains("tray__row--sending")).toBe(true);
          if (method === "Send click") {
            send.click();
            expect(row.classList.contains("tray__row--sending")).toBe(false);
          } else {
            pressReturn(box);
          }
          await settle();
          expect(row.classList.contains("tray__row--sending")).toBe(false);
          expect(root.querySelector(".tray__box")).toBe(box);
          expect(document.activeElement).toBe(box);
          expect(saves.mock.calls.filter(([key]) => key === "hebbian.commands.v1")).toHaveLength(index + 1);
        }
        const intents = sentInputIntents();
        expect(intents.filter((intent) => intent.case === "text").map((intent) => intent.text))
          .toEqual(["git status", "echo 한글"]);
        expect(intents.filter((intent) => intent.case === "key").map((intent) => intent.key))
          .toEqual(["Enter", "Enter"]);
        pick(root, ".tray__toggle--history").click();
        expect([...root.querySelectorAll(".history-item__text")].map((item) => item.textContent))
          .toEqual(["echo 한글", "git status"]);
      } finally {
        saves.mockRestore();
      }
    },
  );

  it.each(["", "echo QA606"])("does not retain a lone surrogate after %j plus emoji Backspace", async (prefix) => {
    const root = await openTerminal();
    const box = root.querySelector<HTMLTextAreaElement>(".tray__box");
    if (!box) throw new Error("no input");
    box.focus();
    const typed = [prefix, "😀"].filter(Boolean);
    for (const text of typed) {
      box.setRangeText(text, box.selectionStart, box.selectionEnd, "end");
      box.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertText", data: text }));
    }
    box.dispatchEvent(new KeyboardEvent("keydown", { key: "Backspace", bubbles: true, cancelable: true }));
    box.setRangeText("", box.selectionStart - 2, box.selectionEnd, "end");
    box.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "deleteContentBackward" }));
    await settle();
    expect.soft(pick(root, ".tray__row").classList.contains("tray__row--sending")).toBe(prefix.length > 0);
    pressReturn(box);
    await settle();

    const intents = sentInputIntents();
    expect(intents.filter((intent) => intent.case === "text").map((intent) => intent.text))
      .toEqual(typed);
    expect(intents.filter((intent) => intent.case === "key").map((intent) => intent.key))
      .toEqual(["Backspace", "Enter"]);
    pick(root, ".tray__toggle--history").click();
    expect.soft(root.querySelector(".history-item__text")?.textContent).toBe(prefix || undefined);
    const saved = JSON.parse(localStorage.getItem("hebbian.commands.v1") ?? "[]");
    expect(saved.map((entry: { text: string }) => entry.text)).toEqual(prefix ? [prefix] : []);
  });

  /**
   * 알약의 단축키는 **치는 도중에** 누르는 것이다. 그 누름이 키보드를 내리면
   * 다음 글자를 치려고 매번 다시 올려야 한다(2026-09-04 사용자 보고).
   *
   * 두 가지가 내렸다. 하나는 단추가 기본 동작으로 포커스를 가져가는 것 —
   * 키보드는 그 포커스 때문에 올라와 있으므로 그게 내려가라는 신호다. 다른
   * 하나는 Ctrl 을 걸 때의 다시 그리기 — 트리를 통째로 갈면 키보드를 들고 있던
   * 칸도 같이 사라진다.
   */
  it("단축키를 눌러도 키보드가 내려가지 않는다", async () => {
    const root = await openTerminal();
    const box = root.querySelector<HTMLInputElement>(".tray__box");
    if (!box) throw new Error("no input");
    box.focus();

    const chips = [...root.querySelectorAll<HTMLButtonElement>(".tray__pill .tray__key")];
    const ctrl = () =>
      [...root.querySelectorAll<HTMLButtonElement>(".tray__key")].find(
        (chip) => chip.textContent === "Ctrl",
      );

    // 누르는 순간 포커스를 가져가지 않는다.
    for (const chip of chips) {
      const press = new MouseEvent("mousedown", { bubbles: true, cancelable: true });
      chip.dispatchEvent(press);
      expect(press.defaultPrevented).toBe(true);
    }

    // Ctrl 은 트레이가 하는 말을 바꾸는 유일한 누름이다. 그 말은 제자리에서
    // 바뀌어야 한다 — 다시 그리면 이 칸이 사라지고 키보드가 따라 내려간다.
    ctrl()?.click();
    await settle();

    expect(ctrl()?.getAttribute("aria-pressed")).toBe("true");
    expect(document.activeElement).toBe(box);
    expect(root.querySelector(".tray__box")).toBe(box);

    ctrl()?.click();
    await settle();
    expect(ctrl()?.getAttribute("aria-pressed")).toBe("false");
    expect(document.activeElement).toBe(box);
  });

  /**
   * 친 글자는 그 자리에서 세션으로 간다 — 줄은 터미널에만 있고 트레이는
   * 사본을 들고 있지 않다. 엔터는 개행 하나이고, 그때 비로소 그 줄이 최근
   * 목록에 이름으로 남는다.
   */
  it("친 글자가 바로 나가고, 엔터가 그 줄을 최근 목록에 남긴다", async () => {
    const root = await openTerminal();

    const box = root.querySelector<HTMLTextAreaElement>(".tray__box");
    if (!box) throw new Error("no input");
    const type = (text: string): void => {
      box.setRangeText(text, box.selectionStart, box.selectionEnd, "end");
      box.dispatchEvent(new Event("input", { bubbles: true }));
    };
    type("git ");
    type("status");
    await settle();

    expect(
      sentInputIntents()
        .filter((intent) => intent.case === "text")
        .map((intent) => intent.text),
    ).toEqual(["git ", "status"]);
    // Preserve the native text-service context until a terminal action ends it.
    expect(box.value).toContain("git status");

    pressReturn(box);
    await settle();

    expect(box.value).toBe(PAD_TEXT);
    const intents = sentInputIntents();
    expect(intents[intents.length - 1]).toMatchObject({
      case: "key",
      key: "Enter",
    });

    pick(root, ".tray__toggle--history").click();
    await settle();
    expect(root.querySelector(".history-item__text")?.textContent).toBe("git status");
  });

  /**
   * 조합 중인 한글을 그대로 흘려보내면 세션이 반쪽 글자를 받고, 그걸 지우는
   * 바이트까지 뒤따라야 한다. 조합이 끝난 뒤에 한 번만 나간다.
   */
  it("preserves iOS Korean replacement input without composition events", async () => {
    const root = await openTerminal();
    const box = root.querySelector<HTMLTextAreaElement>(".tray__box")!;
    box.focus();
    const edit = (inputType: string, text: string, remove = 0) => {
      box.dispatchEvent(new InputEvent("beforeinput", {bubbles: true, inputType, data: text}));
      box.setRangeText(text, box.selectionStart - remove, box.selectionEnd, "end");
      box.dispatchEvent(new InputEvent("input", {bubbles: true, inputType, data: text}));
    };
    edit("insertText", "ㅎ");
    // Clearing or recentering this native field ends Korean composition on iOS.
    expect(box.value).toContain("ㅎ");
    edit("deleteContentBackward", "", 1);
    edit("insertText", "하");
    edit("deleteContentBackward", "", 1);
    edit("insertText", "한");
    edit("insertText", "ㄱ");
    edit("deleteContentBackward", "", 1);
    edit("insertText", "그");
    edit("deleteContentBackward", "", 1);
    edit("insertText", "글");
    await settle();
    let prompt = "";
    for (const intent of sentInputIntents()) {
      if (intent.case === "text") prompt += intent.text;
      else if (intent.case === "key" && intent.key === "Backspace") prompt = [...prompt].slice(0, -1).join("");
    }
    expect(prompt).toBe("한글");
    expect(document.activeElement).toBe(box);
    expect(root.querySelector(".tray__box")).toBe(box);
  });

  it("조합 중인 글자는 끝나기 전에 나가지 않는다", async () => {
    const root = await openTerminal();

    const box = root.querySelector<HTMLInputElement>(".tray__box");
    if (!box) throw new Error("no input");
    box.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true }));
    box.value = "ㅎ";
    box.dispatchEvent(new Event("input", { bubbles: true }));
    box.value = "하";
    box.dispatchEvent(new Event("input", { bubbles: true }));
    await settle();

    expect(sentInputIntents().filter((intent) => intent.case === "text")).toEqual([]);

    box.value = "한";
    box.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true }));
    await settle();

    expect(sentInputIntents().filter((intent) => intent.case === "text")).toEqual([
      expect.objectContaining({ text: "한" }),
    ]);
  });

  /**
   * 키보드가 올라오면 줄은 터미널에 있다. 입력줄이 사본을 들고 남아 있으면 볼
   * 곳이 두 군데가 되고, 그만큼 터미널이 줄어든다. 시안 2820:73956 이 키보드가
   * 올라온 프레임에 없는 이유다.
   *
   * 접히는 근거는 **키보드가 올라왔다는 사실**이지 우리 입력칸의 포커스가
   * 아니다 — 클로드 대화창을 눌러도 키보드는 올라오고, 그때 그 포커스는
   * 터미널 것이다. 포커스로 판단하면 바로 그 경우에 입력줄이 키 앞을 막는다.
   */
  it("키보드가 올라오면 누가 띄웠든 입력줄이 접힌다", async () => {
    Object.defineProperty(window, "visualViewport", {
      configurable: true,
      value: {
        // 레이아웃 뷰포트는 키보드에 줄지 않는다. 그 차이가 키보드다.
        height: window.innerHeight - 336,
        offsetTop: 0,
        scale: 1,
        addEventListener: () => {},
        removeEventListener: () => {},
      },
    });
    try {
      await openTerminal();
      expect(document.documentElement.getAttribute("data-keyboard")).toBe("on");
    } finally {
      Object.defineProperty(window, "visualViewport", {
        configurable: true,
        value: undefined,
      });
    }
  });

  it("키보드가 없으면 입력줄은 그대로 선다", async () => {
    Object.defineProperty(window, "visualViewport", {
      configurable: true,
      value: {
        height: window.innerHeight,
        offsetTop: 0,
        scale: 1,
        addEventListener: () => {},
        removeEventListener: () => {},
      },
    });
    try {
      const root = await openTerminal();
      expect(document.documentElement.getAttribute("data-keyboard")).toBeNull();
      // 접는 것이지 지우는 것이 아니다 — 포커스를 잃으면 키보드가 같이 내려간다.
      expect(root.querySelector(".tray__input .tray__box")).not.toBeNull();
    } finally {
      Object.defineProperty(window, "visualViewport", {
        configurable: true,
        value: undefined,
      });
    }
  });

  /**
   * 키보드가 올라오면 iOS 는 스크롤할 수 없는 페이지 대신 **보이는 영역
   * 자체**를 위로 민다. 문서 안의 무엇도 움직이지 않고 `scrollY` 도 0 이라,
   * 높이만 맞추면 화면이 그 밀린 만큼 키보드에 못 닿는다 — 트레이와 키보드
   * 사이의 간격이 정확히 그 값이다.
   */
  it("보이는 영역의 높이와 시작점을 둘 다 알린다", async () => {
    Object.defineProperty(window, "visualViewport", {
      configurable: true,
      value: {
        height: 538,
        offsetTop: 88,
        addEventListener: () => {},
        removeEventListener: () => {},
      },
    });
    try {
      await openTerminal();
      const root = document.documentElement.style;
      expect(root.getPropertyValue("--app-viewport-height")).toBe("538px");
      expect(root.getPropertyValue("--app-viewport-top")).toBe("88px");
    } finally {
      Object.defineProperty(window, "visualViewport", {
        configurable: true,
        value: undefined,
      });
    }
  });

  /**
   * 세션 화면은 보이는 높이에 딱 맞춰야 한다. 문서가 그보다 길면 iOS 가
   * 손가락에 페이지를 끌려 보내고, 읽던 줄이 화면 밖으로 나간다.
   */
  it("세션 화면일 때만 문서 스크롤을 잠근다", async () => {
    const root = await openTerminal();
    expect(document.documentElement.getAttribute("data-screen")).toBe("session");

    pick(root, ".session__header .icon-tap").click();
    await settle();
    expect(document.documentElement.getAttribute("data-screen")).toBeNull();
  });

  /**
   * 관찰자로 붙은 화면에서 입력을 받아 놓고 삼키면, 사용자는 보냈다고 믿는다.
   */
  it("읽기 전용이면 입력을 아예 받지 않는다", async () => {
    refuseWritableAttach = true;

    const root = await openTerminal();

    expect(root.querySelector<HTMLInputElement>(".tray__box")?.disabled).toBe(true);
    // 3022:81487 의 send 는 "보낼 게 있으면" 나타난다. 쓸 수 없는 연결에서는
    // 보낼 것이 생길 수 없으므로, 비활성 버튼이 아니라 아예 서지 않는다.
    expect(root.querySelector(".tray__row--sending")).toBeNull();
  });
});

describe("terminal unavailability", () => {
  beforeEach(() => {
    invocations.length = 0;
    refuseWritableAttach = false;
    censusReports = [{ server_id: "lab", server_label: "Loopback lab",
      outcome: { state: "listed", sessions: [remoteSession()] } }];
  });
  const type = (root: HTMLElement, value: string) => {
    const field = root.querySelector<HTMLTextAreaElement>(".tray__box");
    if (!field) throw new Error("no input field");
    field.value = value;
    field.dispatchEvent(new InputEvent("input", { bubbles: true, data: value }));
  };

  const attachCalls = () => invocations.filter(({ command }) =>
    command === "attach_session" || command === "attach_hub_session");
  async function interruptTerminal() {
    pendingTerminalReads.get(activeAttachmentId!)?.reject({
      code: "hmux_transport_interrupted", message: "Read interrupted",
    });
    await settle();
  }

  it.each(["ssh", "hub-local", "hub-remote"])("reconnects to the authoritative %s rehost successor", async (transport) => {
    const selected = { ...remoteSession(), box_id: transport, box_label: "QA host" };
    if (transport !== "ssh") {
      hubRows = [hubRow()];
      hubCatalogSessions = [selected];
      censusReports = [];
    }
    const root = await openTerminal();
    await interruptTerminal();
    const successor = { ...selected, session_id: "successor-runtime", session_name: "Renamed successor",
      terminal_epoch: "successor-terminal", host_instance_id: "successor-host" };
    discoveredSessions = [successor];
    hubCatalogSessions = [successor];
    successorResolution = { state: "resolved", session: successor };
    pick(root, ".session .banner__action").click();
    await settle();
    const calls = attachCalls();
    expect(calls).toHaveLength(2);
    expect(calls[1].args.session).toMatchObject(successor);
    const lookup = invocations.find(({ command }) => command === (transport === "ssh"
      ? "resolve_session_successor" : "resolve_hub_session_successor"));
    expect(lookup?.args).toMatchObject(transport === "ssh"
      ? { serverId: "lab", session: remoteSession() }
      : { hubId: HUB_ID, boxId: transport, session: selected });
    expect(root.querySelector(".session .banner")).toBeNull();
    expect(root.querySelector<HTMLTextAreaElement>(".tray__box")?.disabled).toBe(false);
  });

  it.each(["pending", "unknown", "unsupported", "lost answer"])("preserves the transcript when successor resolution is %s", async (state) => {
    const root = await openTerminal();
    const grid = root.querySelector(".structured-terminal__grid");
    await interruptTerminal();
    discoveredSessions = [];
    if (state === "pending" || state === "unknown") successorResolution = { state };
    else successorError = { code: state === "unsupported" ? "hmux_protocol_version_unsupported" : "relay_timed_out", message: state };
    pick(root, ".session .banner__action").click();
    await settle();
    expect(attachCalls()).toHaveLength(1);
    expect(root.querySelector(".structured-terminal__grid")).toBe(grid);
    expect(root.querySelector<HTMLButtonElement>(".session .banner__action")?.disabled).toBe(false);
    if (state === "pending") expect(root.textContent).toContain(t("terminal.reconnect.rehostPending"));
    if (state === "unsupported") expect(root.textContent).toContain(t("terminal.reconnect.updateRequired"));
    expect(invocations.filter(({ command }) => command === "resolve_session_successor")).toHaveLength(1);
  });

  it.each(["new selection", "late error", "dispose"])("discards a delayed successor after %s", async (reason) => {
    const root = await openTerminal();
    await interruptTerminal();
    discoveredSessions = [];
    holdSuccessor = true;
    successorResolution = { state: "resolved", session: { ...remoteSession(), session_id: "successor-runtime" } };
    pick(root, ".session .banner__action").click();
    await settle();
    expect(releaseSuccessor).toBeDefined();
    // Repeated intent while this query owns opening must not dial another channel.
    pick(root, ".session .banner__action").click();
    expect(invocations.filter(({ command }) => command === "resolve_session_successor")).toHaveLength(1);
    if (reason === "dispose") disposeApp?.();
    else {
      pick(root, ".session__header .icon-tap").click();
      await settle();
      expect(root.querySelector('.work-row__open [role="status"]')).toBeNull();
      pick(root, ".work-row__open").click();
      await settle();
    }
    const active = activeAttachmentId;
    const before = attachCalls().length;
    if (reason === "late error") successorError = { code: "offline", message: "Old query failed" };
    releaseSuccessor?.();
    await settle();
    expect(attachCalls()).toHaveLength(before);
    expect(activeAttachmentId).toBe(active);
    expect(root.querySelector(".toast--destructive")).toBeNull();
  });

  it.each(["ssh", "hub-local", "hub-remote"])(
    "refreshes the exact %s target before explicit reconnect",
    async (transport) => {
      const selected = { ...remoteSession(), box_id: transport, box_label: "QA host" };
      if (transport !== "ssh") {
        hubRows = [hubRow()];
        hubCatalogSessions = [selected];
        censusReports = [];
      }
      const root = await openTerminal();
      expect(invocations.filter(({ command }) => command === "discover_sessions")).toHaveLength(0);
      await interruptTerminal();
      const current = {
        ...selected, runner_instance: "current-runner", channel_epoch: "2",
        host_instance_id: "current-host", terminal_epoch: "current-terminal",
      };
      discoveredSessions = [current];
      hubCatalogSessions = [
        { ...current, box_id: "unrelated-box", terminal_epoch: "wrong-box-terminal" }, current,
      ];
      pick(root, ".session .banner__action").click();
      await settle();
      const calls = attachCalls();
      const call = calls[calls.length - 1];
      expect(call.args.session).toMatchObject(current);
      expect(call.args).toMatchObject(transport === "ssh"
        ? { serverId: "lab" } : { hubId: HUB_ID, boxId: transport });
      expect(root.querySelector(".session .banner")).toBeNull();
      expect(root.querySelector<HTMLTextAreaElement>(".tray__box")?.disabled).toBe(false);
    },
  );

  it.each(["missing", "unready", "other workspace", "other principal", "different runtime", "lookup error"])(
    "does not attach a cached target after reconnect finds %s",
    async (reason) => {
      const root = await openTerminal();
      const previous = activeAttachmentId;
      const grid = root.querySelector(".structured-terminal__grid");
      await interruptTerminal();
      const current = remoteSession();
      if (reason === "unready") current.ready = false;
      if (reason === "other workspace") current.workspace_id = "other-workspace";
      if (reason === "other principal") current.runner_principal = "another-user";
      if (reason === "different runtime") current.session_id = "new-runtime-same-title";
      discoveredSessions = reason === "missing" ? [] : [current];
      if (reason === "lookup error") discoveryError = { code: "offline", message: "Lookup failed" };
      const before = attachCalls().length;
      pick(root, ".session .banner__action").click();
      await settle();
      expect(attachCalls()).toHaveLength(before);
      expect(activeAttachmentId).toBe(previous);
      expect(root.querySelector(".structured-terminal__grid")).toBe(grid);
      expect(root.querySelector<HTMLTextAreaElement>(".tray__box")?.disabled).toBe(true);
      expect(root.querySelector(".toast--destructive")).not.toBeNull();
      expect(root.querySelector<HTMLButtonElement>(".session .banner__action")?.disabled).toBe(false);
    },
  );

  it.each([true, false])("discards a late reconnect lookup (%s) after the user opens another session", async (succeeds) => {
    const root = await openTerminal();
    await interruptTerminal();
    holdServerDiscovery = true;
    pick(root, ".session .banner__action").click();
    await settle();
    expect(attachCalls()).toHaveLength(1);
    expect(root.querySelector<HTMLButtonElement>(".session .banner__action")?.disabled).toBe(true);
    pick(root, ".session__header .icon-tap").click();
    await settle();
    pick(root, ".work-row__open").click();
    await settle();
    const current = activeAttachmentId;
    const before = attachCalls().length;
    releaseServerDiscovery?.(succeeds);
    await settle();
    expect(activeAttachmentId).toBe(current);
    expect(attachCalls()).toHaveLength(before);
    expect(root.querySelector(".toast--destructive")).toBeNull();
  });

  it.each(["offline", "another box"])("preserves the old Hub transcript when the fresh lookup returns %s", async (reason) => {
    hubRows = [hubRow()];
    censusReports = [];
    const root = await openTerminal();
    const previous = activeAttachmentId;
    const grid = root.querySelector(".structured-terminal__grid");
    await interruptTerminal();
    if (reason === "offline") hubUnreachable = true;
    else hubCatalogSessions = hubProbe().sessions.map((session) => ({ ...session, box_id: "another-box" }));
    const before = attachCalls().length;
    pick(root, ".session .banner__action").click();
    await settle();
    expect(attachCalls()).toHaveLength(before);
    expect(activeAttachmentId).toBe(previous);
    expect(root.querySelector(".structured-terminal__grid")).toBe(grid);
    expect(root.querySelector(".toast--destructive")).not.toBeNull();
  });

  it("does not attach after the app is disposed during reconnect discovery", async () => {
    const root = await openTerminal();
    await interruptTerminal();
    holdServerDiscovery = true;
    pick(root, ".session .banner__action").click();
    await settle();
    const before = attachCalls().length;
    disposeApp?.();
    releaseServerDiscovery?.(true);
    await settle();
    expect(attachCalls()).toHaveLength(before);
  });

  it("clears reconnect progress when Back abandons the pending lookup", async () => {
    const root = await openTerminal();
    await interruptTerminal();
    holdServerDiscovery = true;
    pick(root, ".session .banner__action").click();
    await settle();
    pick(root, ".session__header .icon-tap").click();
    await settle();
    expect(root.querySelector('.work-row__open [role="status"]')).toBeNull();
    releaseServerDiscovery?.(true);
    await settle();
    expect(attachCalls()).toHaveLength(1);
    expect(root.querySelector('.work-row__open [role="status"]')).toBeNull();
  });

  it("uses the same exact refresh for an unavailable row's Attach action", async () => {
    hubRows = [hubRow()];
    censusReports = [];
    const root = await launch();
    await holdRow(pick(root, ".work-row__open"));
    hubUnreachable = true;
    await pullDown(root);
    const attach = [...root.querySelectorAll<HTMLButtonElement>(".row-menu button")]
      .find((button) => button.textContent?.includes(t("세션 연결")));
    expect(attach).toBeDefined();
    hubUnreachable = false;
    hubCatalogSessions = hubProbe().sessions.map((session) => ({ ...session, terminal_epoch: "row-current" }));
    const beforeCensus = invocations.filter(({ command }) => command === "take_session_census").length;
    attach?.click();
    await settle();
    const calls = attachCalls();
    expect(calls).toHaveLength(1);
    expect(calls[0].args.session).toMatchObject({ session_id: "hub-live", terminal_epoch: "row-current" });
    expect(invocations.filter(({ command }) => command === "take_session_census")).toHaveLength(beforeCensus);
  });

  it.each(["closed", "read error", "send error", "send error then rehost"])(
    "keeps %s unavailable until an explicit successful new attachment",
    async (failure) => {
      const root = await openTerminal();
      const previous = activeAttachmentId!;
      const grid = root.querySelector(".structured-terminal__grid");
      expect(root.querySelector(".session__header .session__state")?.getAttribute("aria-label")).toBe(t(AGENT_STATUS_MARK.waiting.labelKey));
      type(root, "already sent");
      const oldField = root.querySelector<HTMLTextAreaElement>(".tray__box")!;
      pressReturn(oldField);
      await settle();
      if (failure.startsWith("send error")) {
        rejectNextTerminalSend = true;
        type(root, "uncertain input");
        pressReturn(oldField);
      } else if (failure === "read error") {
        pendingTerminalReads.get(previous)?.reject({
          code: "hmux_transport_interrupted", message: "Read interrupted",
        });
      } else {
        activeAttachmentId = undefined;
        pendingTerminalReads.get(previous)?.resolve(new TextEncoder().encode(JSON.stringify({
          kind: "closed", code: "hmux_transport_closed", message: "The transport closed",
        })).buffer as ArrayBuffer);
      }
      await settle();
      expect(root.querySelector<HTMLTextAreaElement>(".tray__box")?.disabled).toBe(true);
      expect(root.querySelector(".session__header .session__state")?.getAttribute("aria-label")).toBe(t(AGENT_STATUS_MARK.unknown.labelKey));
      expect(root.querySelector(".structured-terminal__grid")).toBe(grid);
      expect(grid?.textContent).toContain("ready");
      expect(root.querySelector(".session .banner")?.textContent).toContain(
        failure === "closed" ? "hmux_transport_closed" : "hmux_transport_interrupted",
      );
      const sent = sentTerminalRecords.length;
      type(root, "must not be sent");
      oldField.value = "stale field must not send";
      oldField.dispatchEvent(new InputEvent("input", { bubbles: true }));
      pressReturn(oldField);
      pick(root, ".tray__toggle--keys").click();
      for (const key of root.querySelectorAll<HTMLButtonElement>(".tray__key, .keys-grid__key, .dpad__key")) {
        expect(key.disabled).toBe(true);
        key.click();
      }
      pick(root, ".tray__send").click();
      await settle();
      expect(sentTerminalRecords).toHaveLength(sent);
      pick(root, ".tray__toggle--history").click();
      const history = root.querySelectorAll<HTMLButtonElement>(".history-item");
      // A rejected send is uncertain, not proof the attempted command did not run.
      expect(history).toHaveLength(failure.startsWith("send error") ? 2 : 1);
      expect([...history].map((row) => row.textContent)).toContain("already sent");
      for (const row of history) {
        expect(row.disabled).toBe(true);
        row.click();
      }
      await settle();
      expect(sentTerminalRecords).toHaveLength(sent);

      const beforeReconnect = sentInputIntents().filter((intent) => intent.case !== "resize");
      if (failure === "send error then rehost") {
        const successor = { ...remoteSession(), session_id: "new-runtime", terminal_epoch: "new-terminal" };
        discoveredSessions = [successor];
        successorResolution = { state: "resolved", session: successor };
      }
      holdNextWritableAttach = true;
      pick(root, ".session .banner__action").click();
      await settle();
      expect(root.querySelector<HTMLTextAreaElement>(".tray__box")?.disabled).toBe(true);
      expect(root.querySelector(".session .banner")).not.toBeNull();
      expect(root.querySelector<HTMLButtonElement>(".session .banner__action")?.disabled).toBe(true);
      expect(root.querySelector(".session__header .session__state")?.getAttribute("aria-label")).toBe(t(AGENT_STATUS_MARK.unknown.labelKey));
      releaseHeldWritableAttach?.("success");
      await settle();
      expect(activeAttachmentId).not.toBe(previous);
      expect(root.querySelector(".session .banner")).toBeNull();
      expect(root.querySelector(".session__header .session__state")?.getAttribute("aria-label")).toBe(t(AGENT_STATUS_MARK.waiting.labelKey));
      expect(root.querySelector<HTMLTextAreaElement>(".tray__box")?.disabled).toBe(false);
      expect(sentInputIntents().filter((intent) => intent.case !== "resize")).toEqual(beforeReconnect);
      type(root, "new input after explicit reconnect");
      await settle();
      expect(sentInputIntents()).toContainEqual({ case: "text", text: "new input after explicit reconnect" });
    },
  );

  describe("a lost connection", () => {
    /** jsdom is always visible and online; the test decides what the phone reports. */
    const setPhone = ({ hidden = false, online = true }: { hidden?: boolean; online?: boolean }) => {
      Object.defineProperty(document, "visibilityState", {
        configurable: true,
        get: () => (hidden ? "hidden" : "visible"),
      });
      Object.defineProperty(navigator, "onLine", { configurable: true, get: () => online });
    };
    afterEach(() => setPhone({}));

    /** The SSH connection dropped: the client reports a close it may reconnect from. */
    const loseConnection = (attachmentId: string) => {
      activeAttachmentId = undefined;
      pendingTerminalReads.get(attachmentId)?.resolve(new TextEncoder().encode(JSON.stringify({
        kind: "closed",
        code: "hmux_transport_closed",
        message: "Hmux transport closed",
        retryDirective: "reconnect",
      })).buffer as ArrayBuffer);
    };

    const expectReconnected = (root: HTMLElement, previous: string) => {
      expect(attachCalls()).toHaveLength(2);
      expect(activeAttachmentId).toBeDefined();
      expect(activeAttachmentId).not.toBe(previous);
      expect(root.querySelector(".session .banner")).toBeNull();
      expect(root.querySelector<HTMLTextAreaElement>(".tray__box")?.disabled).toBe(false);
    };

    it("says so in a sentence and reconnects when the app returns to the foreground", async () => {
      const root = await openTerminal();
      const previous = activeAttachmentId!;
      setPhone({ hidden: true });
      loseConnection(previous);
      await settle();
      const banner = root.querySelector(".session .banner")?.textContent ?? "";
      expect(banner).toContain(t("terminal.connectionLost"));
      expect(banner).not.toContain("hmux_transport_closed");
      expect(root.querySelector(".session .banner__action")?.textContent).toBe(t("terminal.reconnectNow"));
      expect(attachCalls()).toHaveLength(1);

      setPhone({});
      document.dispatchEvent(new Event("visibilitychange"));
      await settle();
      expectReconnected(root, previous);
    });

    it("waits for the network to come back before reconnecting", async () => {
      const root = await openTerminal();
      const previous = activeAttachmentId!;
      setPhone({ online: false });
      loseConnection(previous);
      await settle();
      document.dispatchEvent(new Event("visibilitychange"));
      await settle();
      expect(attachCalls()).toHaveLength(1);
      expect(root.querySelector(".session .banner")?.textContent).toContain(t("terminal.connectionLost"));

      setPhone({});
      window.dispatchEvent(new Event("online"));
      await settle();
      expectReconnected(root, previous);
    });

    it("keeps unconfirmed input visible without replaying it across an automatic reconnect", async () => {
      const root = await openTerminal();
      const previous = activeAttachmentId!;
      type(root, "once");
      pressReturn(root.querySelector<HTMLTextAreaElement>(".tray__box")!);
      await settle();
      const inputs = () => sentInputIntents().filter(i => i.case === "text" || i.case === "key");
      const before = inputs();
      expect(before).toContainEqual({ case: "text", text: "once" });
      loseConnection(previous);
      await settle();
      expectReconnected(root, previous);
      expect(inputs()).toEqual(before);
      expect(root.querySelector(".toast__title")?.textContent).toBe(t("terminal.inputUnconfirmed"));
      pick(root, ".tray__toggle--history").click();
      expect(root.querySelector(".history-item__text")?.textContent).toBe("once");
    });

    it("reconnects at once when the loss lands with the app in front, but not in a loop", async () => {
      const root = await openTerminal();
      const previous = activeAttachmentId!;
      loseConnection(previous);
      await settle();
      expectReconnected(root, previous);

      // Dropped again as soon as it was made: the button, not another dial.
      const second = activeAttachmentId!;
      loseConnection(second);
      await settle();
      expect(attachCalls()).toHaveLength(2);
      expect(root.querySelector(".session .banner")?.textContent).toContain(t("terminal.connectionLost"));
      // Coming back to the app is a fresh sign, and still reconnects.
      document.dispatchEvent(new Event("visibilitychange"));
      await settle();
      expect(attachCalls()).toHaveLength(3);
      expect(activeAttachmentId).toBeDefined();
      expect(activeAttachmentId).not.toBe(second);
    });

    it("leaves other failures to the explicit reconnect", async () => {
      const root = await openTerminal();
      const previous = activeAttachmentId!;
      activeAttachmentId = undefined;
      pendingTerminalReads.get(previous)?.resolve(new TextEncoder().encode(JSON.stringify({
        kind: "closed", code: "hmux_io_failed", message: "read failed", retryDirective: "never",
      })).buffer as ArrayBuffer);
      await settle();
      document.dispatchEvent(new Event("visibilitychange"));
      window.dispatchEvent(new Event("online"));
      await settle();
      expect(attachCalls()).toHaveLength(1);
      expect(root.querySelector(".session .banner")?.textContent).toContain("hmux_io_failed");
    });
  });

  it("ignores a retired attachment's late read failure after a new session opens", async () => {
    const root = await openTerminal();
    const previous = activeAttachmentId!;
    const oldField = root.querySelector<HTMLTextAreaElement>(".tray__box")!;
    pick(root, ".session__header .icon-tap").click();
    await settle();
    pick(root, ".work-row__open").click();
    await settle();
    expect(activeAttachmentId).not.toBe(previous);
    pendingTerminalReads.get(previous)?.reject({ code: "old_failure", message: "Old read failed" });
    await settle();
    expect(root.querySelector(".session .banner")).toBeNull();
    expect(root.querySelector(".session__header .session__state")?.getAttribute("aria-label")).toBe(t(AGENT_STATUS_MARK.waiting.labelKey));
    oldField.value = "retired attachment input";
    oldField.dispatchEvent(new InputEvent("input", { bubbles: true }));
    pressReturn(oldField);
    type(root, "current attachment");
    await settle();
    expect(sentInputIntents()).toContainEqual({ case: "text", text: "current attachment" });
    expect(sentInputIntents()).not.toContainEqual({ case: "text", text: "retired attachment input" });
  });
});

describe("commit message input", () => {
  async function openCommit() {
    invocations.length = 0;
    hubRows = [hubRow()];
    censusReports = [];
    const root = await openTerminal();
    pick(root, ".session__icon--connection").click();
    await settle();
    pick(root, '.scm__file input[type="checkbox"]').click();
    pick(root, ".scm .prform__footer button").click();
    return root;
  }
  const messageField = (root: HTMLElement) => {
    const field = root.querySelector<HTMLTextAreaElement>(".sheet textarea");
    if (!field) throw new Error("no commit message field");
    return field;
  };
  const writes = () => invocations.filter((entry) => entry.command === "hub_scm_write");
  const type = (field: HTMLTextAreaElement, text: string) => {
    field.value = text;
    field.dispatchEvent(new InputEvent("input", { bubbles: true, data: text }));
  };

  it("follows keyboard resize and pan events without replacing the composing commit field", async () => {
    const previous = Object.getOwnPropertyDescriptor(window, "visualViewport");
    const viewport = Object.assign(new EventTarget(), {
      height: window.innerHeight, offsetTop: 0, scale: 1,
    });
    Object.defineProperty(window, "visualViewport", { configurable: true, value: viewport });
    try {
      const root = await openCommit();
      const sheet = root.querySelector(".sheet");
      const field = messageField(root);
      field.focus();
      field.dispatchEvent(new CompositionEvent("compositionstart"));
      field.value = "한";
      field.dispatchEvent(new InputEvent("input", { bubbles: true, data: "한", isComposing: true }));
      for (const [height, top, event] of [
        [430, 0, "resize"], [430, 38, "scroll"], [390, 24, "resize"], [390, 0, "scroll"],
      ] as const) {
        viewport.height = height;
        viewport.offsetTop = top;
        viewport.dispatchEvent(new Event(event));
        expect(document.documentElement.style.getPropertyValue("--app-viewport-height")).toBe(`${height}px`);
        expect(document.documentElement.style.getPropertyValue("--app-viewport-top")).toBe(`${top}px`);
        expect(root.querySelector(".sheet")).toBe(sheet);
        expect(messageField(root)).toBe(field);
        expect(document.activeElement).toBe(field);
        expect(field.value).toBe("한");
      }
      field.dispatchEvent(new CompositionEvent("compositionend", { data: "한" }));
      type(field, "한글 commit");
      pick(root, ".sheet .pair-button--solid").click();
      expect(writes()).toHaveLength(1);
      expect(writes()[0]?.args.action).toMatchObject({ message: "한글 commit" });
      finishScmWrite?.();
      await settle();
      expect(root.querySelector(".sheet")).toBeNull();
    } finally {
      disposeApp?.();
      disposeApp = undefined;
      if (previous) Object.defineProperty(window, "visualViewport", previous);
      else clearViewport();
    }
  });

  it("keeps the focused field through typing and submits the complete current draft", async () => {
    const root = await openCommit();
    const field = messageField(root);
    field.focus();
    for (const text of ["t", "test: verify ", "test: verify 한", "test: verify 한글 QA commit"]) {
      type(field, text);
      await settle();
      expect(messageField(root)).toBe(field);
      expect(document.activeElement).toBe(field);
    }
    pick(root, ".sheet .pair-button--solid").click();
    expect(writes()).toHaveLength(1);
    expect(writes()[0]?.args.action).toEqual({
      kind: "commit", paths: ["mobile-qa.txt"], message: "test: verify 한글 QA commit",
    });
    expect(messageField(root).disabled).toBe(true);
    pick(root, ".sheet .pair-button--solid").click();
    pick(root, ".sheet .pair-button--ghost").click();
    expect(writes()).toHaveLength(1);
    expect(root.querySelector(".sheet")).not.toBeNull();

    finishScmWrite?.("commit rejected");
    await settle();
    const retryField = messageField(root);
    expect(retryField.value).toBe("test: verify 한글 QA commit");
    expect(root.querySelector(".prform__error")?.textContent).toBe("commit rejected");
    retryField.focus();
    type(retryField, "test: corrected commit");
    expect(messageField(root)).toBe(retryField);
    expect(document.activeElement).toBe(retryField);
    expect(root.querySelector(".prform__error")).toBeNull();
    pick(root, ".sheet .pair-button--solid").click();
    expect(writes()[1]?.args.action).toMatchObject({ message: "test: corrected commit" });
    finishScmWrite?.();
    await settle();
    expect(root.querySelector(".sheet")).toBeNull();
  });

  it("names the live branch in the commit sheet when the catalog branch is stale", async () => {
    scmBranch = "qa606-mobile-switch";
    hubLayouts = {
      [HUB_ID]: {
        placements: {
          "hub-live": { desktop: "Main", project: "agent-ide", order: 0, branch: "main" },
        },
        desktop_order: ["Main"],
      },
    };

    const root = await openCommit();

    expect(root.querySelector(".sheet__note")?.textContent).toBe(
      "1 files · qa606-mobile-switch",
    );
  });

  it("clears cancelled drafts and keeps blank input from submitting after reopening", async () => {
    const root = await openCommit();
    type(messageField(root), "cancel this draft");
    pick(root, ".sheet .pair-button--ghost").click();
    expect(writes()).toHaveLength(0);
    pick(root, ".scm .prform__footer button").click();
    const field = messageField(root);
    expect(field.value).toBe("");
    type(field, "new draft");
    expect(pick(root, ".sheet .pair-button--solid").disabled).toBe(false);
    type(field, " \n ");
    expect(pick(root, ".sheet .pair-button--solid").disabled).toBe(true);
    pick(root, ".sheet .pair-button--solid").click();
    expect(writes()).toHaveLength(0);
  });
});

/**
 * 떠 있는 방향키 패드.
 *
 * 트레이가 아니라 화면 위에 뜨는 이유: OS 키보드가 올라오면 트레이는 키보드
 * 위로 밀리는데, 타이핑 중에 필요한 것이 바로 방향키다(이력·메뉴·완성).
 */
describe("방향키 패드", () => {
  beforeEach(() => {
    invocations.length = 0;
    refuseWritableAttach = false;
    censusReports = [
      {
        server_id: "lab",
        server_label: "Loopback lab",
        outcome: { state: "listed", sessions: [remoteSession()] },
      },
    ];
  });

  /**
   * 세션 화면은 Ctrl 을 걸 때도, 서랍을 열 때도, 방향키 패드를 켤 때도 다시
   * 그려진다. 그때마다 터미널을 버리고 새로 붙이면 읽고 있던 트랜스크립트가
   * 눈앞에서 비워졌다 다시 채워진다 — 그리고 그건 재부착이라 공짜도 아니다.
   *
   * 수명의 주인은 렌더가 아니라 **attach** 다.
   */
  it("상태가 바뀌어도 터미널을 다시 만들지 않는다", async () => {
    const root = await openTerminal();
    const transcript = root.querySelector(".session__terminal");
    expect(transcript).not.toBeNull();

    // 트레이 칩(Ctrl 걸기), 서랍 — 전부 setState 를 지나간다.
    [...root.querySelectorAll<HTMLButtonElement>(".tray__key")]
      .find((chip) => chip.textContent === "Ctrl")
      ?.click();
    await settle();
    pick(root, ".tray__toggle--history").click();
    await settle();
    pick(root, ".tray__toggle--keys").click();
    await settle();

    expect(root.querySelector(".session__terminal")).toBe(transcript);
    expect(transcript?.isConnected).toBe(true);
  });

  it("알약은 늘 트리에 있고, 드래그 중에만 켜진다", async () => {
    const root = await openTerminal();
    // 트리에는 늘 있다 — 스페이스바 드래그가 어느 방향인지 이 알약이 말한다.
    // 트레이가 아니라 터미널과 같은 층에 있다 — 키보드가 올라와도 남는다.
    expect(root.querySelector(".session__stage .dpad")).not.toBeNull();
    expect(root.querySelector(".dpad--dragging")).toBeNull();
  });

  /**
   * 스페이스바를 꾹 누르고 끌면 iOS 가 입력칸의 캐럿을 옮긴다. 그 캐럿이 지나는
   * 칸 하나가 화살표 한 번이고, 알약은 지금 가는 방향을 켠다(2026-09-03 사용자
   * 요청).
   */
  it("스페이스바 드래그는 화살표를 보내고, 알약이 그 방향을 켠다", async () => {
    const root = await openTerminal();
    pick(root, ".tray__toggle--keyboard").click();
    await settle();
    const box = root.querySelector<HTMLTextAreaElement>(".tray__box");
    if (!box) throw new Error("no input");
    expect(document.activeElement).toBe(box);

    // 두 줄 위로.
    const at = box.selectionStart - 2 * (PAD_COLS + 1);
    box.setSelectionRange(at, at);
    document.dispatchEvent(new Event("selectionchange"));
    await settle();

    expect(sentInputIntents().filter((intent) => intent.key === "ArrowUp")).toHaveLength(2);
    expect(root.querySelector(".dpad--dragging")).not.toBeNull();
    expect(pick(root, '.dpad__key[aria-label="↑"]').classList.contains("dpad__key--active")).toBe(
      true,
    );
    expect(pick(root, '.dpad__key[aria-label="↓"]').classList.contains("dpad__key--active")).toBe(
      false,
    );

    // 한 칸 오른쪽으로 — 같은 드래그는 세로에 잠겨 있으니 아무것도 안 나간다.
    box.setSelectionRange(at + 1, at + 1);
    document.dispatchEvent(new Event("selectionchange"));
    await settle();
    expect(sentInputIntents().filter((intent) => intent.key === "ArrowUp")).toHaveLength(2);
  });

  /**
   * 헤더의 깃 버튼은 Source control 을 연다(3042:80841). 전에는 권한 패널을
   * 열었는데, 깃 모양 아이콘이 권한을 여는 것은 아이콘이 거짓말을 하는 것이다.
   */
  it("깃 버튼이 Source control 을 연다", async () => {
    const root = await openTerminal();

    pick(root, ".session__icon--connection").click();
    await settle();

    expect(root.querySelector(".scm")).not.toBeNull();
    expect(root.querySelector(".scm__tab")).toBeNull();
    expect(root.querySelector(".scm__card")).not.toBeNull();

    // 뒤로 가면 세션이 그대로 있다.
    pick(root, ".session__header .icon-tap").click();
    await settle();
    expect(root.querySelector(".tray__pill")).not.toBeNull();
  });

  /**
   * The pill holds History and Command (3017:81400, 81505, 81555) and the
   * keyboard sits in the seat beside it (2026-09-15, option B): once there is
   * something to send, that seat becomes the send button, so the pill is as
   * wide in both states. Another session is on the Work list (#3089), so the
   * header keeps the git button alone.
   */
  it("holds two toggles in the pill, the keyboard in the seat beside it, and only the git button in the header", async () => {
    const root = await openTerminal();

    expect(root.querySelectorAll(".tray__pill .tray__toggle")).toHaveLength(2);
    expect(root.querySelector(".tray__pill .tray__toggle--keyboard")).toBeNull();
    expect(root.querySelector(".tray__seat .tray__toggle--keyboard")).not.toBeNull();
    expect(root.querySelector(".tray__seat .tray__send")).not.toBeNull();
    expect(root.querySelector(".tray__toggle--sessions")).toBeNull();
    expect(root.querySelectorAll(".session__icons .icon-tap")).toHaveLength(1);
    expect(root.querySelector(".session__icons .session__icon--connection")).not.toBeNull();
  });

  /**
   * 서랍은 디자인이 그린 스물넷만 그린다(3021:80643).
   *
   * 어휘 전체를 훑던 때에는 `?`, `/`, `⏎`, F1–F12 까지 들어가 세 줄짜리 자리에
   * 여덟 줄이 났다. 개수를 세는 이유는 그것이 이 변경이 고친 바로 그 사실이기
   * 때문이다 — 라벨을 세면 번역이 바뀔 때마다 깨진다.
   */
  it("명령 서랍은 키 스트립 설정의 어휘 전체를 그 순서대로 그린다", async () => {
    const root = await openTerminal();
    pick(root, ".tray__toggle--keys").click();
    await settle();

    const caps = [...root.querySelectorAll(".keys-grid__key")];
    expect(caps).toHaveLength(TERMINAL_KEYS.length);
    // The word keys the vocabulary marks wide are the ones drawn two cells wide.
    expect(root.querySelectorAll(".keys-grid__key--wide")).toHaveLength(
      TERMINAL_KEYS.filter((key) => key.wide).length,
    );
    expect(TERMINAL_KEYS.filter((key) => key.wide).map((key) => key.label)).toEqual(["⇧Tab", "Ctrl", "Home", "PgUp", "PgDn"]);
    // 첫 캡과 마지막 캡은 설정 화면의 카드 순서의 양 끝이다.
    expect(caps[0]?.textContent).toBe("Esc");
    expect(caps[caps.length - 1]?.textContent).toBe("⌥⌫");
    // 서랍에는 그리드뿐이다 — 칩 줄도, 편집 문도, 방향키 스위치도 없다.
    expect(root.querySelector(".tray__panel .tray__key")).toBeNull();
    expect(root.querySelector(".tray__edit")).toBeNull();
    expect(root.querySelector(".tray__pad")).toBeNull();
  });

  it("서랍의 수식키 캡은 걸리면 켜진다", async () => {
    const root = await openTerminal();
    pick(root, ".tray__toggle--keys").click();
    await settle();

    const ctrl = [...root.querySelectorAll<HTMLButtonElement>(".keys-grid__key")].find(
      (cap) => cap.textContent === "Ctrl",
    );
    if (!ctrl) throw new Error("no Ctrl cap");
    expect(ctrl.getAttribute("aria-pressed")).toBe("false");
    ctrl.click();
    await settle();
    expect(
      [...root.querySelectorAll<HTMLButtonElement>(".keys-grid__key")]
        .find((cap) => cap.textContent === "Ctrl")
        ?.getAttribute("aria-pressed"),
    ).toBe("true");
  });

  /**
   * 명령과 키는 이제 알약 안의 서로 다른 두 단추다(3017:81400). 아래에 있던
   * `명령|키` 분절 바는 그 둘을 한 번 더 말하는 것이라 없앴다.
   */
  it("명령과 키가 각자의 단추로 열린다", async () => {
    const root = await openTerminal();
    expect(root.querySelector(".tray__footer")).toBeNull();

    pick(root, ".tray__toggle--history").click();
    await settle();
    expect(root.querySelector(".keys-grid")).toBeNull();
    expect(pick(root, ".tray__toggle--history").getAttribute("aria-pressed")).toBe("true");

    pick(root, ".tray__toggle--keys").click();
    await settle();
    expect(root.querySelector(".keys-grid")).not.toBeNull();
    expect(pick(root, ".tray__toggle--keys").getAttribute("aria-pressed")).toBe("true");
    expect(pick(root, ".tray__toggle--history").getAttribute("aria-pressed")).toBe("false");
  });

  /**
   * 키보드 단추는 알약 안에 있다 — 3017:81400 에서 켜져 있는 것이 이 세 번째
   * 단추다. 전에는 서랍의 아래 바에만 있어서 **서랍을 먼저 열지 않으면 키보드를
   * 내릴 수 없었다.**
   */
  it("알약의 키보드 단추가 키보드를 올리고 내린다", async () => {
    const root = await openTerminal();
    expect(root.querySelector(".tray__panel")).toBeNull();

    pick(root, ".tray__toggle--keyboard").click();
    await settle();
    const box = root.querySelector<HTMLInputElement>(".tray__box");
    expect(document.activeElement).toBe(box);

    // 올라와 있으면 같은 단추가 내린다.
    document.documentElement.setAttribute("data-keyboard", "on");
    pick(root, ".tray__toggle--keyboard").click();
    await settle();
    expect(document.activeElement).not.toBe(box);
    document.documentElement.removeAttribute("data-keyboard");
  });

  /**
   * 알약의 세 단추는 같은 자리를 나눠 쓴다 — 서랍은 키보드가 차지하는 공간에
   * 열리고, 켜진 표시는 지금 그 자리에 무엇이 있는지를 말한다. 둘이 같이
   * 켜지면 그 표시는 아무것도 말하지 않는다(2026-09-03 사용자 보고).
   */
  it("서랍은 키보드가 자리를 가져가는 그 순간에 닫힌다", async () => {
    const root = await openTerminal();
    pick(root, ".tray__toggle--history").click();
    await settle();
    expect(pick(root, ".tray__toggle--history").getAttribute("aria-pressed")).toBe("true");

    pick(root, ".tray__toggle--keyboard").click();
    await settle();

    // 키보드를 부른다.
    expect(document.activeElement).toBe(root.querySelector(".tray__box"));
    // 서랍은 아직 자리를 지킨다. 여기서 닫으면 알약이 서랍 높이만큼 내려갔다가
    // 키보드가 올라올 때 다시 올라간다 — 올라가는 길에 한 번 꺼지는 셈이다.
    expect(root.querySelector(".tray__panel")).not.toBeNull();

    coverViewport(336);
    await settle();

    try {
      // 키보드가 자리를 가져간 그 순간에 닫힌다. 알약은 한 번만 움직인다.
      expect(root.querySelector(".tray__panel")).toBeNull();
      expect(pick(root, ".tray__toggle--history").getAttribute("aria-pressed")).toBe("false");
    } finally {
      clearViewport();
      document.documentElement.removeAttribute("data-keyboard");
    }
  });

  /**
   * 서랍이 키보드에 자리를 내주고 닫힐 때 트레이는 다시 그려지지 않는다 — 그리면
   * 키보드를 띄운 포커스가 풀려 키보드가 같이 내려간다. 그래서 단추가 들고 있는
   * 모델은 한 박자 낡아 있고, 열지 닫을지를 그 사본으로 정하면 다음 누름이
   * "닫기"로 읽혀 아무것도 안 켜진다(2026-09-03 사용자 보고).
   */
  it("키보드에 자리를 내준 서랍은 같은 단추로 다시 열린다", async () => {
    const root = await openTerminal();
    pick(root, ".tray__toggle--history").click();
    await settle();

    pick(root, ".tray__toggle--keyboard").click();
    await settle();
    coverViewport(336);
    await settle();
    expect(root.querySelector(".tray__panel")).toBeNull();

    try {
      pick(root, ".tray__toggle--history").click();
      await settle();
      coverViewport(0);
      await settle();

      expect(root.querySelector(".tray__panel")).not.toBeNull();
      expect(pick(root, ".tray__toggle--history").getAttribute("aria-pressed")).toBe("true");
    } finally {
      clearViewport();
      document.documentElement.removeAttribute("data-keyboard");
    }
  });

  /**
   * 서랍과 키보드는 같은 자리를 쓴다. 올라오는 키보드가 가져간 만큼 서랍이
   * 내주면 알약은 max(서랍, 키보드) 에 서 있게 되어 한 번만 올라간다 — 서랍이
   * 발밑에서 사라져 알약이 내려갔다 다시 올라오는 일이 없다.
   */
  it("올라오는 키보드가 가져간 만큼 서랍이 자리를 내준다", async () => {
    const root = await openTerminal();
    pick(root, ".tray__toggle--keys").click();
    await settle();
    // jsdom 은 배치를 하지 않아 모든 높이가 0이다. 서랍에 키를 줘야 내줄 것이
    // 생긴다.
    const height = vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(200);
    try {
      coverViewport(80);
      await settle();

      // 아직 키보드라고 부르지도 않는 높이지만, 서랍은 그만큼 이미 내준다.
      expect(document.documentElement.getAttribute("data-keyboard")).toBeNull();
      expect(root.querySelector<HTMLElement>(".tray__panel")?.style.height).toBe("120px");

      coverViewport(200);
      await settle();

      expect(root.querySelector(".tray__panel")).toBeNull();
      expect(pick(root, ".tray__toggle--keys").getAttribute("aria-pressed")).toBe("false");
    } finally {
      height.mockRestore();
      clearViewport();
      document.documentElement.removeAttribute("data-keyboard");
    }
  });

  /**
   * 키보드보다 키가 큰 서랍 — 45% 까지 자란 기록 목록 — 은 1:1 로 내주다가
   * 남는다. 키보드가 다 올라온 뒤에도 남은 조각이 서 있으면 그 단추가 키보드
   * 단추와 같이 켜져 있게 되므로, 애니메이션이 끝날 때 나머지를 넘긴다.
   */
  it("키보드보다 큰 서랍도 키보드가 다 올라오면 자리를 비운다", async () => {
    const root = await openTerminal();
    pick(root, ".tray__toggle--history").click();
    await settle();
    const height = vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(400);
    try {
      coverViewport(336);
      await settle();
      // 1:1 로는 아직 64px 이 남는다.
      expect(root.querySelector<HTMLElement>(".tray__panel")?.style.height).toBe("64px");

      await new Promise((resolve) => setTimeout(resolve, 400));

      expect(root.querySelector(".tray__panel")).toBeNull();
      expect(pick(root, ".tray__toggle--history").getAttribute("aria-pressed")).toBe("false");
    } finally {
      height.mockRestore();
      clearViewport();
      document.documentElement.removeAttribute("data-keyboard");
    }
  });

  /**
   * 키보드를 잡고 있는 것이 트레이의 칸이 아닐 수도 있다 — 대화창을 눌렀으면
   * 그 포커스는 터미널 것이고, 트레이를 다시 그려도 놓이지 않는다. 그래서 여는
   * 쪽이 직접 내린다. 트레이 밖에 선 칸으로 그 경우를 세운다.
   *
   * 열리는 것은 그 다음이다. 누르자마자 열면 서랍이 내려가는 키보드 위에 얹혀
   * 같이 미끄러져 내려온다 — 열리는 것이 아니라 딸려 내려오는 것으로 보인다.
   */
  it("서랍은 키보드를 내리고, 그 자리가 빈 뒤에 열린다", async () => {
    const root = await openTerminal();
    const outside = document.createElement("input");
    document.body.append(outside);
    try {
      coverViewport(336);
      await settle();
      outside.focus();
      expect(document.documentElement.getAttribute("data-keyboard")).toBe("on");

      pick(root, ".tray__toggle--keys").click();
      await settle();

      // 키보드는 내려간다 — 붙잡고 있던 포커스를 놓는다.
      expect(document.activeElement).not.toBe(outside);
      // 서랍은 아직이다. 그 자리에는 아직 키보드가 있다.
      expect(root.querySelector(".keys-grid")).toBeNull();

      coverViewport(0);
      await settle();

      expect(root.querySelector(".keys-grid")).not.toBeNull();
      expect(pick(root, ".tray__toggle--keys").getAttribute("aria-pressed")).toBe("true");
    } finally {
      outside.remove();
      clearViewport();
    }
  });

  /**
   * 키보드를 올린 것이 알약이 아닐 수도 있다 — 대화창을 누르면 그 포커스는
   * 터미널 것이다. 그때도 서랍은 자리를 내준다. 다시 그려서 닫으면 방금 키보드를
   * 띄운 포커스가 풀려 키보드가 같이 내려가므로, 트레이만 제자리에서 고친다.
   */
  it("다른 곳이 키보드를 올려도 서랍은 자리를 내준다", async () => {
    const root = await openTerminal();
    pick(root, ".tray__toggle--history").click();
    await settle();

    try {
      coverViewport(336);
      await settle();

      expect(document.documentElement.getAttribute("data-keyboard")).toBe("on");
      expect(root.querySelector(".tray__panel")).toBeNull();
      expect(pick(root, ".tray__toggle--history").getAttribute("aria-pressed")).toBe("false");
    } finally {
      clearViewport();
      document.documentElement.removeAttribute("data-keyboard");
    }
  });

  /**
   * 대화창을 두 번 두드리면 Tab 이다(2026-09-05 사용자 요청). 트레이의 Tab 칩과
   * 같은 키가 나가고, 한 번 두드린 것은 여전히 한 번이다.
   */
  it("대화창을 두 번 두드리면 Tab 이 나간다", async () => {
    const root = await openTerminal();
    const stage = pick(root, ".session__stage");
    const tap = (): void => {
      stage.dispatchEvent(new MouseEvent("click", { bubbles: true, clientX: 40, clientY: 80 }));
    };
    tap();
    await settle();
    expect(sentInputIntents().filter((intent) => intent.key === "Tab")).toHaveLength(0);
    tap();
    await settle();
    expect(sentInputIntents().filter((intent) => intent.key === "Tab")).toHaveLength(1);
  });

  it("누르면 그 방향의 semantic intent가 나간다", async () => {
    const root = await openTerminal();

    // 방향은 자리가 아니라 라벨이 말한다. 3021:81309 가 십자를 한 줄로 폈고,
    // 자리로 찾던 시험은 그때 조용히 다른 키를 누르게 된다.
    pick(root, '.dpad__key[aria-label="←"]').click();
    await settle();

    expect(sentInputIntents()).toContainEqual(
      expect.objectContaining({
        case: "key",
        key: "ArrowLeft",
        code: "ArrowLeft",
      }),
    );
  });

  /**
   * One light tick under a finger on a drawn key, and the key still goes out.
   * Off, silence. The double-tap Tab is a gesture, not a key, and never ticks.
   */
  it("키를 누르면 한 번 진동한다", async () => {
    const root = await openTerminal();

    pick(root, '.dpad__key[aria-label="←"]').click();
    await settle();
    expect(impacts).toEqual(["light"]);
    expect(sentInputIntents()).toContainEqual(
      expect.objectContaining({ case: "key", key: "ArrowLeft" }),
    );

    const stage = pick(root, ".session__stage");
    const tap = (): void => {
      stage.dispatchEvent(new MouseEvent("click", { bubbles: true, clientX: 40, clientY: 80 }));
    };
    tap();
    tap();
    await settle();
    expect(sentInputIntents().filter((intent) => intent.key === "Tab")).toHaveLength(1);
    expect(impacts).toEqual(["light"]);
  });

  it("햅틱을 끄면 키가 진동하지 않는다", async () => {
    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, haptics: false });
    const root = await openTerminal();

    pick(root, '.dpad__key[aria-label="←"]').click();
    await settle();
    expect(impacts).toEqual([]);
    expect(sentInputIntents()).toContainEqual(
      expect.objectContaining({ case: "key", key: "ArrowLeft" }),
    );
  });
});

/**
 * 승인 시 Face ID: the relay writes the agent's runtime state beside the
 * frames, so this phone knows when the agent is waiting for an approval. With
 * the preference on, the first input sent during that approval waits for the
 * sheet; a passed sheet sends it, and later input for the same approval goes
 * straight through.
 */
describe("승인 시 Face ID", () => {
  const runtimeRecord = (attention: "approval_required" | "none"): Uint8Array =>
    new TextEncoder().encode(
      JSON.stringify({
        kind: "control",
        body: {
          kind: "agent_runtime_state",
          payload: {
            terminal_epoch: "epoch-1",
            revision: "2",
            observed_through_output_seq: "1",
            lifecycle: "running",
            activity: "waiting",
            attention,
            ...(attention === "approval_required" ? { attention_id: "appr-1" } : {}),
            source: "provider_event",
          },
        },
      }),
    );
  /** Auth calls and the sends that followed each, in the order they happened. */
  let timeline: string[];

  beforeEach(() => {
    invocations.length = 0;
    refuseWritableAttach = false;
    timeline = [];
    censusReports = [
      {
        server_id: "lab",
        server_label: "Loopback lab",
        outcome: { state: "listed", sessions: [remoteSession()] },
      },
    ];
    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, approvalBiometric: true });
    biometricAuth = (reason) => {
      timeline.push(`auth:${reason}`);
      return Promise.resolve();
    };
  });

  /** The dpad's ArrowLeft intents sent so far — the key these tests press. */
  const arrowLefts = (): number =>
    sentInputIntents().filter((intent) => intent.key === "ArrowLeft").length;

  async function openWaitingForApproval(): Promise<HTMLElement> {
    queuedRecords.push(runtimeRecord("approval_required"));
    const root = await openTerminal();
    // Let the pump consume the runtime record after the frame.
    await settle();
    return root;
  }

  it("승인을 기다리는 동안 첫 입력 앞에 Face ID를 묻고, 같은 승인의 다음 키는 묻지 않는다", async () => {
    const root = await openWaitingForApproval();
    const before = sentTerminalRecords.length;
    const sentBeforeAuth = () => {
      timeline.push(`sent:${sentTerminalRecords.length - before}`);
    };
    biometricAuth = (reason) => {
      sentBeforeAuth();
      timeline.push(`auth:${reason}`);
      return Promise.resolve();
    };

    pick(root, '.dpad__key[aria-label="←"]').click();
    await settle();
    expect(timeline).toEqual(["sent:0", `auth:${t("approval.biometricRequired")}`]);
    expect(arrowLefts()).toBe(1);

    pick(root, '.dpad__key[aria-label="←"]').click();
    await settle();
    expect(timeline).toHaveLength(2);
    expect(arrowLefts()).toBe(2);
  });

  it("시트를 취소하면 아무것도 보내지 않고 배너로 말한다", async () => {
    biometricAuth = () => Promise.reject("userCancel");
    const root = await openWaitingForApproval();

    pick(root, '.dpad__key[aria-label="←"]').click();
    await settle();
    expect(arrowLefts()).toBe(0);
    expect(pick(root, ".toast--destructive").textContent).toBe(
      t("approval.biometricCancelled"),
    );
  });

  /**
   * A sheet the system could not show, or one the face failed, is not a
   * cancellation: the banner names what happened, or the owner is told they
   * cancelled something they did not.
   */
  it("시트를 쓸 수 없거나 확인에 실패하면 배너가 그렇게 말한다", async () => {
    biometricAuth = () => Promise.reject("Biometry unavailable");
    let root = await openWaitingForApproval();
    pick(root, '.dpad__key[aria-label="←"]').click();
    await settle();
    expect(arrowLefts()).toBe(0);
    expect(pick(root, ".toast--destructive").textContent).toBe(
      t("approval.biometricUnavailable"),
    );

    biometricAuth = () => Promise.reject("authenticationFailed");
    root = await openWaitingForApproval();
    pick(root, '.dpad__key[aria-label="←"]').click();
    await settle();
    expect(arrowLefts()).toBe(0);
    expect(pick(root, ".toast--destructive").textContent).toBe(
      t("approval.biometricFailedToSend"),
    );
  });

  it("승인을 기다리지 않으면 묻지 않는다", async () => {
    queuedRecords.push(runtimeRecord("none"));
    const root = await openTerminal();
    await settle();

    pick(root, '.dpad__key[aria-label="←"]').click();
    await settle();
    expect(timeline).toEqual([]);
    expect(arrowLefts()).toBe(1);
  });

  it("설정이 꺼져 있으면 승인 중에도 묻지 않는다", async () => {
    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, approvalBiometric: false });
    const root = await openWaitingForApproval();

    pick(root, '.dpad__key[aria-label="←"]').click();
    await settle();
    expect(timeline).toEqual([]);
    expect(arrowLefts()).toBe(1);
  });
});

describe("session header activity", () => {
  beforeEach(() => {
    censusReports = [{ server_id: "lab", server_label: "Loopback lab",
      outcome: { state: "listed", sessions: [remoteSession()] } }];
  });
  // Working is the shared status mark's green breathing dot, as on the desktop.
  const workingMark = (root: HTMLElement) =>
    root.querySelector('.session__state.agent-status-dot[data-agent-motion="breathe"]');
  async function observe(payload: Record<string, unknown>, attachmentId = activeAttachmentId!) {
    const record = new TextEncoder().encode(JSON.stringify({
      kind: "control", body: { kind: "agent_runtime_state", payload: {
        lifecycle: "running", activity: "waiting", attention: "none", revision: "1", ...payload,
      } },
    }));
    const pending = pendingTerminalReads.get(attachmentId);
    expect(pending).toBeDefined();
    pending!.resolve(record.buffer as ArrayBuffer);
    await settle();
  }

  it("does not animate a live session before work is observed or while waiting", async () => {
    const root = await openTerminal();
    expect(workingMark(root)).toBeNull();
    await observe({ activity: "waiting" });
    expect(workingMark(root)).toBeNull();
  });

  it("follows working and waiting without replacing the focused input or transcript", async () => {
    const root = await openTerminal();
    const field = root.querySelector<HTMLTextAreaElement>(".tray__box")!;
    const grid = root.querySelector(".structured-terminal__grid");
    field.focus();
    field.value = "unfinished draft";
    field.dispatchEvent(new Event("input", { bubbles: true }));
    const value = field.value;
    for (const activity of ["working", "waiting", "working", "waiting"]) {
      await observe({ activity });
      expect(workingMark(root) !== null).toBe(activity === "working");
      if (activity === "working") expect(workingMark(root)?.getAttribute("aria-label")).toBe(t("common.working"));
      expect(document.activeElement).toBe(field);
      expect(field.value).toBe(value);
      expect(root.querySelector(".structured-terminal__grid")).toBe(grid);
    }
    pressReturn(field);
    pick(root, ".tray__toggle--history").click();
    expect(root.querySelector(".history-item__text")?.textContent).toBe("unfinished draft");
  });

  // The header reads the runtime as every desktop session surface does
  // (sessionRuntimeDisplayState): an exit ends the work, a wait on the person
  // takes the accent, and a starting session shows its activity.
  it.each([
    [{ lifecycle: "exited" }, "neutral"],
    [{ attention: "approval_required" }, "attention"],
    [{ attention: "input_required" }, "attention"],
    [{ attention: "input_required", startup_gate: "login" }, "attention"],
    // A failed turn reads as the home and the desktop read it: an error.
    [{ attention: "error" }, "danger"],
  ] as const)("stops motion for %j even if activity still says working", async (payload, tone) => {
    const root = await openTerminal();
    await observe({ activity: "working" });
    expect(workingMark(root)).not.toBeNull();
    await observe({ activity: "working", ...payload });
    expect(workingMark(root)).toBeNull();
    expect(root.querySelector<HTMLElement>(".session__state")?.dataset.agentTone).toBe(tone);
  });

  it("keeps a starting session's work breathing, as the desktop does", async () => {
    const root = await openTerminal();
    await observe({ activity: "working", lifecycle: "starting" });
    expect(workingMark(root)).not.toBeNull();
  });

  it("retains the last runtime observation through drawer renders", async () => {
    const root = await openTerminal();
    await observe({ activity: "working" });
    pick(root, ".tray__toggle--history").click();
    expect(workingMark(root)).not.toBeNull();
    const drawer = root.querySelector(".tray__panel");
    expect(drawer).not.toBeNull();
    await observe({ activity: "waiting" });
    expect(workingMark(root)).toBeNull();
    expect(root.querySelector(".tray__panel")).toBe(drawer);
    pick(root, ".tray__toggle--history").click();
    expect(workingMark(root)).toBeNull();
  });

  it("stops motion on an unavailable attachment and does not inherit it on reconnect", async () => {
    const root = await openTerminal();
    await observe({ activity: "working" });
    expect(workingMark(root)).not.toBeNull();
    pendingTerminalReads.get(activeAttachmentId!)!.reject(new Error("Connection lost"));
    await settle();
    expect(workingMark(root)).toBeNull();
    pick(root, ".session__header .icon-tap").click();
    await settle();
    pick(root, ".work-row__open").click();
    await settle();
    expect(workingMark(root)).toBeNull();
  });

  it("ignores runtime records from a retired attachment", async () => {
    const root = await openTerminal();
    const retired = activeAttachmentId!;
    await observe({ activity: "working" });
    pick(root, ".session__header .icon-tap").click();
    await settle();
    pick(root, ".work-row__open").click();
    await settle();
    await observe({ activity: "waiting" });
    await observe({ activity: "working" }, retired);
    expect(workingMark(root)).toBeNull();
  });
});

/**
 * 알림: the same runtime records, read for what changed while the app was
 * not on screen. A local notification is the only way the phone can say
 * "the agent wants you" once the person has switched away; while the app is
 * visible the screen already says it.
 */
describe("알림", () => {
  const runtimeRecord = (payload: Record<string, unknown>): Uint8Array =>
    new TextEncoder().encode(
      JSON.stringify({
        kind: "control",
        body: {
          kind: "agent_runtime_state",
          payload: {
            terminal_epoch: "epoch-1",
            observed_through_output_seq: "1",
            lifecycle: "running",
            source: "provider_event",
            ...payload,
          },
        },
      }),
    );
  const working = (turn: string) =>
    runtimeRecord({
      revision: "2",
      activity: "working",
      attention: "none",
      turn_completed_count: turn,
    });
  const idle = (turn: string) =>
    runtimeRecord({
      revision: "3",
      activity: "waiting",
      attention: "none",
      turn_completed_count: turn,
    });
  const approval = runtimeRecord({
    revision: "3",
    activity: "waiting",
    attention: "approval_required",
    attention_id: "appr-1",
  });

  /** jsdom is always visible; the test decides what the phone reports. */
  const setHidden = (hidden: boolean) => {
    Object.defineProperty(document, "visibilityState", {
      configurable: true,
      get: () => (hidden ? "hidden" : "visible"),
    });
  };

  beforeEach(() => {
    censusReports = [
      {
        server_id: "lab",
        server_label: "Loopback lab",
        outcome: { state: "listed", sessions: [remoteSession()] },
      },
    ];
    notificationPermission = "granted";
  });

  afterEach(() => {
    setHidden(false);
  });

  async function openWith(...records: Uint8Array[]): Promise<HTMLElement> {
    const hidden = document.visibilityState === "hidden";
    if (hidden) setHidden(false);
    const root = await launch();
    if (hidden) setHidden(true);
    queuedRecords.push(...records);
    pick(root, ".work-row__open").click();
    await settle();
    return root;
  }

  it("syncs iOS push without opening a terminal, follows preferences, and refreshes OS permission", async () => {
    pushSupported = true;
    const root = await launch();
    const lastCall = () => invocations.filter((call) => call.command === "sync_push_notifications").pop();
    expect(lastCall()?.args.preference).toBe("all");
    expect(invocations.some((call) => call.command === "terminal_attach")).toBe(false);
    pick(root, ".work-foot__settings").click();
    await settle();
    settingsRow(root, "notifications").click();
    await settle();
    root.querySelectorAll<HTMLButtonElement>(".settings-choice__row")[1]?.click();
    await settle();
    expect(lastCall()?.args.preference).toBe("approvals");
    notificationPermission = "denied";
    setHidden(false);
    document.dispatchEvent(new Event("visibilitychange"));
    await settle();
    expect(lastCall()?.args.preference).toBeNull();
    root.querySelectorAll<HTMLButtonElement>(".settings-choice__row")[2]?.click();
    await settle();
    expect(lastCall()?.args.preference).toBeNull();
  });

  describe("asking for notifications by itself (#3462)", () => {
    const lastPreference = () =>
      invocations.filter((call) => call.command === "sync_push_notifications").pop()?.args.preference;
    const comeBack = async () => {
      document.dispatchEvent(new Event("visibilitychange"));
      await settle();
    };

    beforeEach(() => {
      pushSupported = true;
      notificationPermission = "default";
      hubRows = [hubRow()];
    });

    it("asks a paired phone once, and then tells its computers to send everything", async () => {
      await launch();
      expect(permissionRequests).toBe(1);
      expect(lastPreference()).toBe("all");
      await comeBack();
      await launch();
      expect(permissionRequests).toBe(1);
      expect(lastPreference()).toBe("all");
    });

    it("asks right after the first pairing, not before", async () => {
      hubRows = [];
      const root = await openPairing();
      expect(permissionRequests).toBe(0);
      const area = root.querySelector("textarea");
      if (!area) throw new Error("no textarea");
      area.value = "dure-hub:3.eyJib3hfbGFiZWwiOiLrp6Xrtoף";
      pick(root, ".paste__submit").click();
      await settle();
      expect(permissionRequests).toBe(0);
      hubRows = [hubRow()];
      pick(root, ".confirm__connect").click();
      await settle();
      expect(permissionRequests).toBe(1);
      expect(lastPreference()).toBe("all");
    });

    /** Picking a choice asks iOS, so "approvals" stored on a phone iOS never
     * asked is the old default, saved along with another setting. */
    it("replaces the old default nobody picked", async () => {
      saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, notifications: "approvals", fontSize: 15 });
      await launch();
      expect(permissionRequests).toBe(1);
      expect(loadSettingsPreferences()).toMatchObject({ notifications: "all", fontSize: 15 });
      expect(lastPreference()).toBe("all");
    });

    it("never asks a phone that already allowed them, and keeps its choice", async () => {
      notificationPermission = "granted";
      saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, notifications: "approvals" });
      await launch();
      expect(permissionRequests).toBe(0);
      expect(loadSettingsPreferences().notifications).toBe("approvals");
      expect(lastPreference()).toBe("approvals");
    });

    it("never asks again after a refusal", async () => {
      sheetAnswer = "denied";
      await launch();
      expect(permissionRequests).toBe(1);
      expect(lastPreference()).toBeNull();
      await comeBack();
      await launch();
      expect(permissionRequests).toBe(1);
      expect(lastPreference()).toBeNull();
    });

    it("leaves Off alone", async () => {
      saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, notifications: "off" });
      await launch();
      expect(permissionRequests).toBe(0);
      expect(loadSettingsPreferences().notifications).toBe("off");
      expect(lastPreference()).toBeNull();
    });

    /** Android takes no alerts from a computer, and reads a refusal as not asked. */
    it("asks nothing on Android", async () => {
      const userAgent = vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Android");
      try {
        await launch();
        expect(permissionRequests).toBe(0);
      } finally {
        userAgent.mockRestore();
      }
    });
  });

  it("does not duplicate remote iOS alerts with attachment-local notifications", async () => {
    pushSupported = true;
    setHidden(true);
    await openWith(working("4"), approval);
    expect(sentNotifications).toEqual([]);
  });

  it("keeps a failed push registration visible until the user successfully retries", async () => {
    pushSupported = true;
    pushFailure = "Push service unavailable";
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    await settle();
    settingsRow(root, "notifications").click();
    await settle();
    expect(pick(root, ".settings-choice__note").textContent).toContain(pushFailure);
    pushFailure = null;
    root.querySelectorAll<HTMLButtonElement>(".settings-choice__row")[1]?.click();
    await settle();
    expect(pick(root, ".settings-choice__note").textContent).not.toContain("Push service unavailable");
  });

  it("names the computer whose alerts need a newer Dure there", async () => {
    pushSupported = true;
    pushFailure = "This computer has no configured push service";
    pushCode = "computer_update";
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    await settle();
    settingsRow(root, "notifications").click();
    await settle();
    const note = pick(root, ".settings-choice__note").textContent ?? "";
    expect(note).toContain(t("notifications.push.computerUpdate", { computer: "Laptop" }));
    expect(note).not.toContain(pushFailure);
  });

  it("백그라운드에서 새 승인이 오면 세션 이름을 담아 알린다", async () => {
    setHidden(true);
    await openWith(working("4"), approval);
    expect(sentNotifications).toEqual([
      {
        title: t("승인 필요"),
        body: t("{session} 세션이 승인을 기다립니다", { session: "lab" }),
      },
    ]);
  });

  it("화면이 보이는 동안은 알리지 않는다", async () => {
    await openWith(working("4"), approval);
    expect(sentNotifications).toEqual([]);
  });

  it("승인만이면 턴이 끝나도 알리지 않는다", async () => {
    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, notifications: "approvals" });
    setHidden(true);
    await openWith(working("4"), idle("5"));
    expect(sentNotifications).toEqual([]);
  });

  it("모두면 턴이 끝날 때 알린다", async () => {
    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, notifications: "all" });
    setHidden(true);
    await openWith(working("4"), idle("5"));
    expect(sentNotifications).toEqual([
      {
        title: t("작업 완료"),
        body: t("{session} 세션의 에이전트가 턴을 마쳤습니다", { session: "lab" }),
      },
    ]);
  });

  /**
   * The first turn on the wire: the Host omits a zero counter, the approval
   * is answered on the desktop, and the agent finishes while `waiting` the
   * whole time. The counter going 0→1 is what says the turn ended.
   */
  it("모두면 첫 턴이 대기 중에 끝나도 알린다", async () => {
    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, notifications: "all" });
    setHidden(true);
    await openWith(approval, idle("1"));
    expect(sentNotifications).toEqual([
      {
        title: t("작업 완료"),
        body: t("{session} 세션의 에이전트가 턴을 마쳤습니다", { session: "lab" }),
      },
    ]);
  });

  it("끔이면 승인도 알리지 않는다", async () => {
    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, notifications: "off" });
    setHidden(true);
    await openWith(working("4"), approval);
    expect(sentNotifications).toEqual([]);
  });

  it("권한이 없으면 보내지 않는다", async () => {
    notificationPermission = "denied";
    setHidden(true);
    await openWith(working("4"), approval);
    expect(sentNotifications).toEqual([]);
  });

  it("모두나 승인만을 고르면 권한을 요청하고, 거부되면 행과 선택 화면이 그렇게 말한다", async () => {
    notificationPermission = "default";
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    await settle();
    // Never asked: the row and the note say the choice is what asks.
    expect(pick(settingsRow(root, "notifications"), ".settings__row-detail").textContent).toBe(
      t("{choice} · 권한 필요", { choice: t("모두") }),
    );
    settingsRow(root, "notifications").click();
    await settle();
    expect(pick(root, ".settings-choice__note").textContent).toBe(
      `${t("notifications.local.description")} ${t("notifications.permission.prompt")}`,
    );

    sheetAnswer = "denied";
    root.querySelectorAll<HTMLButtonElement>(".settings-choice__row")[0]?.click();
    await settle();
    expect(permissionRequests).toBe(1);
    expect(pick(root, ".settings-choice__note").textContent).toBe(
      `${t("notifications.local.description")} ${t("notifications.permission.denied")}`,
    );

    pick(root, ".settings-choice .icon-tap").click();
    await settle();
    expect(pick(settingsRow(root, "notifications"), ".settings__row-detail").textContent).toBe(
      t("{choice} · 권한 없음 — 설정에서 허용", { choice: t("모두") }),
    );

    // 끔 asks nothing and the row stops warning: there is nothing to permit.
    settingsRow(root, "notifications").click();
    await settle();
    root.querySelectorAll<HTMLButtonElement>(".settings-choice__row")[2]?.click();
    await settle();
    expect(permissionRequests).toBe(1);
    pick(root, ".settings-choice .icon-tap").click();
    await settle();
    expect(pick(settingsRow(root, "notifications"), ".settings__row-detail").textContent).toBe(
      t("끔"),
    );
  });

  it("이미 허용되어 있으면 다시 묻지 않고, 행은 선택만 보여 준다", async () => {
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    await settle();
    expect(pick(settingsRow(root, "notifications"), ".settings__row-detail").textContent).toBe(
      t("모두"),
    );
    settingsRow(root, "notifications").click();
    await settle();
    expect(pick(root, ".settings-choice__note").textContent).toBe(
      t("notifications.local.description"),
    );
    root.querySelectorAll<HTMLButtonElement>(".settings-choice__row")[1]?.click();
    await settle();
    expect(permissionRequests).toBe(0);
  });

  it("Android에서는 iOS 백그라운드 안내를 노출하지 않는다", async () => {
    const root = await launch();
    const userAgent = vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Android");
    try {
      pick(root, ".work-foot__settings").click();
      await settle();
      settingsRow(root, "notifications").click();
      await settle();

      expect(pick(root, ".settings-choice__note").textContent).toBe(
        t("notifications.local.description"),
      );
      expect(root.textContent).not.toContain("iOS");
    } finally {
      userAgent.mockRestore();
    }
  });

  it("처음 묻는 시트에서 허용하면 경고가 사라진다", async () => {
    notificationPermission = "default";
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    await settle();
    settingsRow(root, "notifications").click();
    await settle();
    root.querySelectorAll<HTMLButtonElement>(".settings-choice__row")[1]?.click();
    await settle();
    expect(permissionRequests).toBe(1);
    expect(pick(root, ".settings-choice__note").textContent).toBe(
      t("notifications.local.description"),
    );
    pick(root, ".settings-choice .icon-tap").click();
    await settle();
    expect(pick(settingsRow(root, "notifications"), ".settings__row-detail").textContent).toBe(
      t("승인만"),
    );
  });

  it("설정 화면은 현재 권한 상태를 읽어 행에 보여 준다", async () => {
    notificationPermission = "denied";
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    await settle();
    expect(pick(settingsRow(root, "notifications"), ".settings__row-detail").textContent).toBe(
      t("{choice} · 권한 없음 — 설정에서 허용", { choice: t("모두") }),
    );
  });

  /**
   * The plugin's own `isPermissionGranted` answers from a snapshot taken at
   * page load, so an allowance made in the system settings while the app was
   * away never reached it: the row kept saying 권한 없음 and every notice was
   * dropped until the app was killed (2026-09-06). The app reads the live
   * state instead — the row and the notice both follow it without a restart.
   */
  it("시스템 설정에서 허용하면 재시작 없이 행과 알림이 따라온다", async () => {
    notificationPermission = "denied";
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    await settle();
    expect(pick(settingsRow(root, "notifications"), ".settings__row-detail").textContent).toBe(
      t("{choice} · 권한 없음 — 설정에서 허용", { choice: t("모두") }),
    );
    // The plugin's snapshot is taken; the person now allows it in 설정 and comes back.
    notificationPermission = "granted";
    pick(root, ".settings .icon-tap").click();
    await settle();
    pick(root, ".work-foot__settings").click();
    await settle();
    expect(pick(settingsRow(root, "notifications"), ".settings__row-detail").textContent).toBe(
      t("모두"),
    );
    expect(permissionRequests).toBe(0);

    pick(root, ".settings .icon-tap").click();
    await settle();
    setHidden(true);
    await openWith(working("4"), approval);
    expect(sentNotifications).toHaveLength(1);
  });
});

/**
 * 트레이에 어떤 키를 둘지 고르는 시트. 저장은 이 폰에만 남는다.
 */
describe("키 트레이 편집", () => {
  beforeEach(() => {
    invocations.length = 0;
    refuseWritableAttach = false;
    localStorage.clear();
    censusReports = [
      {
        server_id: "lab",
        server_label: "Loopback lab",
        outcome: { state: "listed", sessions: [remoteSession()] },
      },
    ];
  });

  /** 설정 → 키 스트립. 서랍의 편집 문은 없어졌다(3211:82211). */
  async function openStrip(): Promise<HTMLElement> {
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    await settle();
    settingsRow(root, "key-strip").click();
    await settle();
    if (!root.querySelector(".key-strip")) throw new Error("no key strip");
    return root;
  }

  function cell(root: HTMLElement, label: string): HTMLButtonElement {
    const found = [...root.querySelectorAll<HTMLButtonElement>(".key-strip__cell")].find(
      (candidate) => candidate.textContent === label,
    );
    if (!found) throw new Error(`no ${label} cell in the key strip`);
    return found;
  }

  it("고른 키가 곧바로 트레이에 선다", async () => {
    const root = await openStrip();

    // ^D 를 넣고 Esc 를 뺀다 (^C·Esc 는 기본 스트립에 이미 있다).
    cell(root, "^D").click();
    await settle();
    cell(root, "Esc").click();
    await settle();

    // 저장된 스트립은 이 폰의 것이다: 다음에 여는 세션이 그것을 그린다.
    const session = await openTerminal();
    const tray = [...session.querySelectorAll(".tray__pill .tray__key")].map(
      (chip) => chip.textContent,
    );
    expect(tray).toContain("^D");
    expect(tray).not.toContain("Esc");
  });

  /**
   * 저장 버튼이 없는 화면이므로 누른 그 순간 저장돼야 한다 — 뒤로 가서야
   * 반영되는 미리보기는 미리보기가 아니라 두 번째 스트립이다.
   */
  it("누른 즉시 이 폰에 저장된다", async () => {
    const root = await openStrip();

    cell(root, "Esc").click();
    await settle();

    expect(localStorage.getItem("hebbian.keytray.v1")).not.toContain('"esc"');
  });

  /** 미리보기 칩을 탭하면 그 키가 스트립에서 빠진다. */
  it("미리보기 칩을 탭하면 빠진다", async () => {
    const root = await openStrip();

    const chip = [...root.querySelectorAll<HTMLButtonElement>(".key-strip__chip")].find(
      (candidate) => candidate.textContent === "Esc",
    );
    chip?.click();
    await settle();

    expect(
      [...root.querySelectorAll(".key-strip__chip")].map((node) => node.textContent),
    ).not.toContain("Esc");
  });

  /**
   * 재설정은 먼저 묻는다 (Figma 3202:81879). 손으로 맞춘 스트립을 버리는
   * 누름이라, 물어보지 않는 버튼이면 잘못 스친 손가락이 되돌릴 수 없다.
   */
  it("기본값 버튼은 먼저 묻고, 취소하면 스트립이 그대로다", async () => {
    const root = await openStrip();

    cell(root, "Esc").click();
    await settle();
    pick(root, ".key-strip__reset").click();
    await settle();

    expect(root.querySelector(".confirm-dialog")).not.toBeNull();
    // 묻는 동안에는 아무것도 되돌리지 않는다.
    expect(
      [...root.querySelectorAll(".key-strip__chip")].map((node) => node.textContent),
    ).not.toContain("Esc");

    pick(root, ".confirm-dialog__button:not(.confirm-dialog__button--confirm)").click();
    await settle();

    expect(root.querySelector(".confirm-dialog")).toBeNull();
    expect(
      [...root.querySelectorAll(".key-strip__chip")].map((node) => node.textContent),
    ).not.toContain("Esc");
  });

  it("재설정을 누르면 처음 스트립이 돌아오고 저장된다", async () => {
    const root = await openStrip();

    cell(root, "Esc").click();
    await settle();
    pick(root, ".key-strip__reset").click();
    await settle();
    pick(root, ".confirm-dialog__button--confirm").click();
    await settle();

    expect(root.querySelector(".confirm-dialog")).toBeNull();
    expect(
      [...root.querySelectorAll(".key-strip__chip")].map((node) => node.textContent),
    ).toContain("Esc");
    expect(localStorage.getItem("hebbian.keytray.v1")).toContain('"esc"');
  });

  /** 설정 → 키보드 → 키스트립. 세션을 열지 않고도 같은 화면에 닿는다. */
  it("설정의 키스트립 행이 같은 화면을 연다", async () => {
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    await settle();

    const strip = settingsRow(root, "key-strip");
    // 그려지는 칩의 수다 — 이 빌드가 못 읽는 id 를 센 숫자를 옆 화면이 반증한다.
    expect(strip.querySelector(".settings__row-detail")?.textContent).toBe(
      t("키 {count}개", { count: 8 }),
    );
    strip.click();
    await settle();

    expect(root.querySelector(".key-strip")).not.toBeNull();
    expect([...root.querySelectorAll(".key-strip__chip")].map((chip) => chip.textContent)).toEqual([
      "⇧Tab",
      "?",
      "/",
      "Esc",
      "Tab",
      "Ctrl",
      "Opt",
      "^C",
    ]);

    pick(root, ".key-strip__bar .icon-tap").click();
    await settle();
    expect(root.querySelector(".settings")).not.toBeNull();
  });
});

describe("연결의 실제 권한", () => {
  beforeEach(() => {
    invocations.length = 0;
    censusReports = [
      {
        server_id: "lab",
        server_label: "Loopback lab",
        outcome: { state: "listed", sessions: [remoteSession()] },
      },
    ];
    vi.resetModules();
  });

  /**
   * 쓰기가 기본이 된 뒤에도, 읽기 전용으로 *떨어졌을 때*는 화면이 그렇게
   * 말해야 한다. 평상시에 늘 떠 있는 문장은 읽히지 않고, 읽히지 않는 문장은
   * 정작 예외가 생겼을 때 그것을 가린다.
   */
  it("쓰기가 거부되어 관찰자로 떨어지면 화면이 그렇게 말한다", async () => {
    refuseWritableAttach = true;

    const root = await openTerminal();

    // 이유를 아는 경우에는 역할이 아니라 그 이유를 말한다 — 다음에 할 일이
    // 코드마다 다르기 때문이다.
    expect(root.textContent).toContain(t("읽기 전용 — 다른 곳에서 입력 중입니다"));
  });

  it("저장한 글꼴 크기와 스크롤 속도를 터미널 생성에 적용한다", async () => {
    saveSettingsPreferences({
      ...DEFAULT_SETTINGS_PREFERENCES,
      fontSize: 15,
      scrollSpeed: "fast",
    });

    const root = await openTerminal();
    await vi.waitFor(() => expect(root.textContent).toContain("ready"));
    const grid = root.querySelector<HTMLElement>(".structured-terminal__grid");
    const transcript = root.querySelector<HTMLElement>(".session__terminal");
    expect(grid?.style.fontSize).toBe("15px");
    if (!transcript) throw new Error("no transcript");
    Object.defineProperties(transcript, {
      clientHeight: { value: 400 },
      scrollHeight: { value: 1_000 },
    });
    transcript.scrollTop = 10;
    const touch = (type: string, clientY: number): Event => {
      const event = new Event(type, { bubbles: true, cancelable: true });
      Object.defineProperty(event, "touches", {
        value: [{ identifier: 1, clientX: 100, clientY }],
      });
      return event;
    };
    transcript.dispatchEvent(touch("touchstart", 100));
    transcript.dispatchEvent(touch("touchmove", 80));
    expect(transcript.scrollTop).toBe(42);
  });

  /**
   * 홀드 드래그가 무장한 뒤의 손가락은 화살표의 것이다. 속도 오버레이가 그
   * 밑에서 트랜스크립트를 밀면 빠르게에서는 0.6배로 미끄러지고 느리게에서는
   * 거꾸로 간다 — 오버레이는 취소된 이동에 양보해야 한다.
   */
  it("빠르게로 두어도 홀드 드래그 중에는 트랜스크립트가 밀리지 않는다", async () => {
    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, scrollSpeed: "fast" });

    const root = await openTerminal();
    await vi.waitFor(() => expect(root.textContent).toContain("ready"));
    const transcript = root.querySelector<HTMLElement>(".session__terminal");
    if (!transcript) throw new Error("no transcript");
    vi.useFakeTimers();
    try {
      transcript.dispatchEvent(
        new MouseEvent("pointerdown", { bubbles: true, clientX: 100, clientY: 100 }),
      );
      vi.advanceTimersByTime(HOLD_MS);
      transcript.scrollTop = 10;
      const touch = (type: string, clientY: number): Event => {
        const event = new Event(type, { bubbles: true, cancelable: true });
        Object.defineProperty(event, "touches", { value: [{ clientY }] });
        return event;
      };
      transcript.dispatchEvent(touch("touchstart", 100));
      const move = touch("touchmove", 80);
      transcript.dispatchEvent(move);
      expect(move.defaultPrevented).toBe(true);
      expect(transcript.scrollTop).toBe(10);
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("startup store reads", () => {
  const computersError = "Could not read the saved computers: Error: store locked";
  const serversError = "Could not read the server list: Error: store locked";

  beforeEach(() => {
    serverRows = [];
    censusReports = [];
  });

  function expectNoFirstRun(root: HTMLElement): void {
    expect(root.querySelector(".first-run")).toBeNull();
    expect(root.textContent).not.toContain("Connect your desktop");
  }

  function expectPlainBackground(root: HTMLElement): void {
    expectNoFirstRun(root);
    expect(root.querySelector(".read-failed, .toast")).toBeNull();
    expect(root.textContent).toBe("");
    expect(root.querySelector(":scope > .view:only-child:empty")).not.toBeNull();
  }

  function expectReadFailure(root: HTMLElement, message: string, busy = false): HTMLButtonElement {
    expectNoFirstRun(root);
    expect(root.querySelector(".toast")).toBeNull();
    const page = pick(root, ".read-failed");
    expect(page.querySelector(".pair-bar.first-run__bar .dure-wordmark")).not.toBeNull();
    expect(pick(page, ".read-failed__message").textContent).toBe(message);
    expect(page.querySelectorAll("button")).toHaveLength(1);
    const retry = pick(page, "button.pair-button--solid");
    expect(retry.textContent).toBe("Try again");
    expect(retry.disabled).toBe(busy);
    return retry;
  }

  it("shows only the background until a paired computer opens Home ahead of the server list", async () => {
    hubRows = [hubRow()];
    holdHubList = true;
    holdServerList = true;
    const root = await launch();
    expectPlainBackground(root);

    releaseHubList?.();
    await settle();
    expect(releaseServerList).toBeDefined();
    expect(root.querySelector(".workspace__list .home")).not.toBeNull();
    expectNoFirstRun(root);

    releaseServerList?.();
    await settle();
    expectNoFirstRun(root);
  });

  it("goes straight from the background to Home when only SSH servers are saved", async () => {
    serverRows = [serverRow()];
    holdServerList = true;
    const root = await launch();
    expect(releaseServerList).toBeDefined();
    expectPlainBackground(root);

    releaseServerList?.();
    await settle();
    expect(root.querySelector(".workspace__list .home")).not.toBeNull();
    expectNoFirstRun(root);
  });

  it("shows first run as soon as both stores answer empty without a network census", async () => {
    holdServerList = true;
    const root = await launch();
    expectPlainBackground(root);

    releaseServerList?.();
    await settle();
    expect(root.querySelector(".first-run")?.textContent).toContain("Connect your desktop");
    const commands = invocations.map(({ command }) => command);
    expect(commands).not.toContain("take_session_census");
    expect(commands).not.toContain("hub_open");
  });

  it("waits for the server list before showing a computer read failure", async () => {
    failHubList = true;
    holdServerList = true;
    const root = await launch();
    expect(releaseServerList).toBeDefined();
    expectPlainBackground(root);

    releaseServerList?.();
    await settle();
    expectReadFailure(root, computersError);
  });

  it("keeps the retry disabled across both reads and starts only one retry", async () => {
    failHubList = true;
    const root = await launch();
    failHubList = false;
    holdHubList = holdServerList = true;
    const reads = () => invocations.map(({ command }) => command)
      .filter((command) => command === "hub_list" || command === "list_servers");
    expectReadFailure(root, computersError).click();
    const disabled = expectReadFailure(root, computersError, true);
    disabled.click();
    disabled.dispatchEvent(new MouseEvent("click"));
    await settle();
    expect(reads()).toEqual(["hub_list", "list_servers", "hub_list"]);

    releaseHubList?.();
    await settle();
    expectReadFailure(root, computersError, true);
    expect(reads()).toEqual(["hub_list", "list_servers", "hub_list", "list_servers"]);

    releaseServerList?.();
    await settle();
    expect(root.querySelector(".first-run")?.textContent).toContain("Connect your desktop");
    expect(root.querySelector(".read-failed, .toast")).toBeNull();
    expect(invocations.map(({ command }) => command)).not.toContain("take_session_census");
  });

  it("opens Home and loads sessions without a stale error when retry finds a computer", async () => {
    failServerList = true;
    const root = await launch();
    failServerList = false;
    hubRows = [hubRow()];
    holdServerList = true;
    expectReadFailure(root, serversError).click();
    await settle();
    expectReadFailure(root, serversError, true);
    releaseServerList?.();
    await settle();
    expect(root.querySelector(".workspace__list .home")).not.toBeNull();
    expect(root.querySelector(".read-failed, .toast")).toBeNull();
    expectNoFirstRun(root);
    const commands = invocations.map(({ command }) => command);
    expect(commands).toContain("take_session_census");
    expect(commands).toContain("hub_open");
    expect(root.textContent).toContain("배선");
  });

  it("clears the previous failure when retry finds only an SSH server", async () => {
    failHubList = true;
    const root = await launch();
    failHubList = false;
    serverRows = [serverRow()];
    expectReadFailure(root, computersError).click();
    await settle();
    expect(root.querySelector(".workspace__list .home")).not.toBeNull();
    expect(root.querySelector(".read-failed, .toast")).toBeNull();
    expect(invocations.map(({ command }) => command)).toContain("take_session_census");
  });

  it("updates the reason and enables another retry when the other store fails", async () => {
    failHubList = true;
    const root = await launch();
    failHubList = false;
    failServerList = true;
    expectReadFailure(root, computersError).click();
    await settle();
    expectReadFailure(root, serversError);
  });

  it("remembers the computer read failure after dismissing it and deleting the last server", async () => {
    failHubList = true;
    serverRows = [serverRow()];
    const root = await launch();
    pick(root, ".toast__close").click();
    pick(root, ".work-foot__settings").click();
    pick(root, ".settings__host").click();
    pick(root, ".host-settings__list-row").click();
    await settle();
    pick(root, ".host-settings__remove").click();
    pick(root, ".confirm-dialog__button--confirm").click();
    await settle();
    expect(invocations.map(({ command }) => command)).toContain("delete_server");
    pick(root, ".host-settings .icon-tap").click();
    pick(root, ".settings .icon-tap").click();
    expectReadFailure(root, computersError);
  });

  it("clears the saved read failure after a successful device reset", async () => {
    failServerList = true;
    hubRows = [hubRow()];
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    settingsRow(root, "reset").click();
    pick(root, ".confirm-dialog__button--confirm").click();
    await settle();
    expect(root.querySelector(".first-run")?.textContent).toContain("Connect your desktop");
    expect(root.querySelector(".read-failed, .toast")).toBeNull();
  });

  describe.each([
    { store: "hub_list", message: computersError },
    { store: "list_servers", message: serversError },
  ])("when $store fails", ({ store, message }) => {
    beforeEach(() => {
      failHubList = store === "hub_list";
      failServerList = store === "list_servers";
    });

    it("shows the failure and retry action on the page when nothing is listed", async () => {
      expectReadFailure(await launch(), message);
    });

    it("keeps the error on Home through startup until a manual refresh", async () => {
      if (failHubList) serverRows = [serverRow()];
      else hubRows = [hubRow()];
      const root = await launch();
      expect(invocations.map(({ command }) => command)).toContain("take_session_census");
      expect(pick(root, ".toast--destructive").textContent).toBe(message);
      expect(root.querySelector(".workspace__list .home")).not.toBeNull();
      expect(root.querySelector(".read-failed")).toBeNull();
      expectNoFirstRun(root);

      pick(root, ".home__refresh").click();
      await settle();
      expect(root.querySelector(".toast--destructive")).toBeNull();
    });
  });
});

describe("홈 화면", () => {
  beforeEach(() => {
    invocations.length = 0;
  });

  it("첫 화면에 서버 선택 없이 세션 이름이 나온다", async () => {
    censusReports = [
      {
        server_id: "lab",
        server_label: "Loopback lab",
        outcome: { state: "listed", sessions: [remoteSession()] },
      },
    ];

    const root = await launch();

    const text = root.textContent ?? "";
    expect(root.querySelector(".work-row__name")?.textContent).toBe("lab");
    expect(text).toContain("lab");
  });

  it("설정 버튼이 Figma의 그룹형 설정 화면을 연다", async () => {
    hubRows = [hubRow(), { ...hubRow(), id: ` ${HUB_ID}-2`, endpoint: "192.168.0.13:47821" }];
    const root = await launch();

    pick(root, ".work-foot__settings").click();
    await settle();

    expect(root.querySelector(".settings")).not.toBeNull();
    expect(settingsRow(root, "hosts").querySelector(".settings__row-detail")?.textContent).toBe(
      "Loopback lab",
    );
    expect(
      [...root.querySelectorAll(".settings__label")].map((label) => label.textContent),
    ).toEqual(["연결", "일반", "키보드", "터미널", "보안", "도움말"].map((label) => t(label)));
    expect(
      [...root.querySelectorAll<HTMLButtonElement>('[role="switch"]')].map((toggle) => [
        toggle.getAttribute("aria-checked"),
        toggle.disabled,
      ]),
    ).toEqual([
      ["true", false],
      ["false", true],
      ["true", false],
    ]);
  });

  it("햅틱 스위치를 누르면 저장되고 되돌릴 수 있다", async () => {
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    await settle();

    settingsRow(root, "haptics").click();
    await settle();
    expect(settingsRow(root, "haptics").getAttribute("aria-checked")).toBe("false");
    expect(loadSettingsPreferences().haptics).toBe(false);
    // Turning it off gives no tick: there is nothing to preview.
    expect(impacts).toEqual([]);

    settingsRow(root, "haptics").click();
    await settle();
    expect(settingsRow(root, "haptics").getAttribute("aria-checked")).toBe("true");
    expect(loadSettingsPreferences().haptics).toBe(true);
    // Turning it on is the one preview a setting with no visible effect can give.
    expect(impacts).toEqual(["light"]);
  });

  /**
   * Face ID is a device fact before it is a preference: the row is a live
   * switch only where the plugin says a sensor exists, and it is drawn
   * disabled, with the reason, everywhere else — the desktop shell included.
   */
  it("Face ID 행은 센서가 있을 때만 살아 있는 스위치다", async () => {
    biometricStatus = () => Promise.resolve({ isAvailable: true, biometryType: 2 });
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    await settle();

    const row = settingsRow(root, "face-id");
    expect(row.disabled).toBe(false);
    expect(row.textContent).toContain(t("settings.security.approvalBiometric"));
    expect(row.textContent).not.toContain("Face ID");
    expect(row.getAttribute("aria-checked")).toBe("true");
    expect(row.querySelector(".settings__row-detail")).toBeNull();
  });

  /**
   * #625: alert details are a plain switch, on by default, and the native
   * mirror follows it, so the notification service keeps alerts generic
   * from the next alert on.
   */
  it("the alert details switch keeps phone alerts generic and tells the native mirror", async () => {
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    await settle();

    const row = settingsRow(root, "alert-details");
    expect(row.textContent).toContain(t("settings.security.alertDetails"));
    expect(row.getAttribute("aria-checked")).toBe("true");
    row.click();
    await settle();
    expect(loadSettingsPreferences().alertDetails).toBe(false);
    expect(settingsRow(root, "alert-details").getAttribute("aria-checked")).toBe("false");
    const mirrored = invocations.filter(({ command }) => command === "push_alert_actions");
    expect(mirrored[mirrored.length - 1]?.args.actions).toMatchObject({ details: false });
  });

  it("센서가 없으면 Face ID 행은 꺼진 채 이유를 말한다", async () => {
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    await settle();

    const row = settingsRow(root, "face-id");
    expect(row.disabled).toBe(true);
    expect(row.getAttribute("aria-checked")).toBe("false");
    expect(row.querySelector(".settings__row-detail")?.textContent).toBe(
      t("이 기기에서 사용할 수 없음"),
    );
  });

  /**
   * Arming and disarming both go through the sheet. A dismissed sheet leaves
   * the preference where it was — turning the lock off must not be a plain tap.
   */
  it("Face ID 스위치는 켤 때도 끌 때도 확인을 거친다", async () => {
    biometricStatus = () => Promise.resolve({ isAvailable: true, biometryType: 2 });
    const reasons: string[] = [];
    biometricAuth = (reason) => {
      reasons.push(reason);
      return Promise.resolve();
    };
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    await settle();

    // On by default, so the first tap turns it off.
    settingsRow(root, "face-id").click();
    await settle();
    expect(reasons.splice(0)).toEqual([t("settings.security.disableApprovalBiometricReason")]);
    expect(loadSettingsPreferences().approvalBiometric).toBe(false);
    expect(settingsRow(root, "face-id").getAttribute("aria-checked")).toBe("false");

    settingsRow(root, "face-id").click();
    await settle();
    expect(reasons).toEqual([t("settings.security.enableApprovalBiometricReason")]);
    expect(loadSettingsPreferences().approvalBiometric).toBe(true);
    expect(settingsRow(root, "face-id").getAttribute("aria-checked")).toBe("true");

    biometricAuth = (reason) => {
      reasons.push(reason);
      return Promise.reject("userCancel");
    };
    settingsRow(root, "face-id").click();
    await settle();
    expect(reasons[1]).toBe(t("settings.security.disableApprovalBiometricReason"));
    expect(loadSettingsPreferences().approvalBiometric).toBe(true);
    expect(settingsRow(root, "face-id").getAttribute("aria-checked")).toBe("true");
    expect(root.querySelector(".toast--destructive")).toBeNull();

    biometricAuth = () => Promise.reject(new Error("authenticationFailed"));
    settingsRow(root, "face-id").click();
    await settle();
    expect(loadSettingsPreferences().approvalBiometric).toBe(true);
    expect(pick(root, ".toast--destructive").textContent).toBe(
      t("settings.security.biometricFailed"),
    );
  });

  /** #3572: Android says a phone has no passcode only when the sheet is asked. */
  it("a tap on a phone with no passcode turns the row into what it is, and changes nothing", async () => {
    biometricStatus = () =>
      Promise.resolve({ isAvailable: false, biometryType: 1, errorCode: "biometryNotEnrolled" });
    biometricAuth = () => Promise.reject({ code: "passcodeNotSet", message: "No screen lock is set." });
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    await settle();
    expect(settingsRow(root, "face-id").disabled).toBe(false);

    settingsRow(root, "face-id").click();
    await settle();
    expect(settingsRow(root, "face-id").disabled).toBe(true);
    expect(settingsRow(root, "face-id").textContent).toContain(t("이 기기에서 사용할 수 없음"));
    expect(root.querySelector(".toast--destructive")).toBeNull();
    expect(loadSettingsPreferences().approvalBiometric).toBe(true);
  });

  it("네 설정 선택 화면이 한 저장값을 즉시 갱신한다", async () => {
    const root = await launch();
    pick(root, ".work-foot__settings").click();

    const openMainRow = async (id: string) => {
      settingsRow(root, id).click();
      await settle();
    };
    const choose = async (index: number) => {
      root.querySelectorAll<HTMLButtonElement>(".settings-choice__row")[index]?.click();
      await settle();
      pick(root, ".settings-choice .icon-tap").click();
      await settle();
    };

    await openMainRow("language");
    await choose(1);
    await openMainRow("notifications");
    await choose(2);
    await openMainRow("font-size");
    await choose(4);
    await openMainRow("scroll");
    await choose(2);

    expect(loadSettingsPreferences()).toEqual({
      language: "ko",
      notifications: "off",
      fontSize: 15,
      scrollSpeed: "fast",
      haptics: true,
      approvalBiometric: true,
      alertDetails: true,
    });
  });

  /**
   * 언어는 저장값 하나가 아니라 화면 전체다: 고르는 순간 제목이 그 언어로 바뀌고,
   * `<html lang>`이 따라와야 보조 기술과 글꼴 선택이 같은 언어를 본다.
   * jsdom의 navigator.language는 en-US라 자동은 English다.
   */
  it("언어를 고르면 화면이 그 언어로 다시 그려진다", async () => {
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    await settle();
    expect(pick(root, ".pair-bar__title").textContent).toBe("Settings");

    settingsRow(root, "language").click();
    await settle();
    expect(pick(root, ".pair-bar__title").textContent).toBe("Language");

    root.querySelectorAll<HTMLButtonElement>(".settings-choice__row")[1]?.click();
    await settle();
    expect(pick(root, ".pair-bar__title").textContent).toBe("언어");
    expect(document.documentElement.lang).toBe("ko");

    pick(root, ".settings-choice .icon-tap").click();
    await settle();
    expect(pick(root, ".pair-bar__title").textContent).toBe("설정");
    expect(settingsRow(root, "language").querySelector(".settings__row-detail")?.textContent).toBe(
      "한국어",
    );

    settingsRow(root, "language").click();
    await settle();
    root.querySelectorAll<HTMLButtonElement>(".settings-choice__row")[2]?.click();
    await settle();
    expect(pick(root, ".pair-bar__title").textContent).toBe("Language");
    expect(document.documentElement.lang).toBe("en");
  });

  /**
   * 화살표로 고르면 화면이 다시 그려지고, 이 화면이 포커스했던 행은 떨어져 나간다.
   * 새 트리의 고른 행에 포커스가 내려앉아야 다음 화살표가 이어진다.
   */
  it("선택 화면에서 화살표로 옮겨도 고른 행이 포커스를 지킨다", async () => {
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    await settle();
    settingsRow(root, "scroll").click();
    await settle();

    const checkedIndex = () =>
      [...root.querySelectorAll<HTMLButtonElement>(".settings-choice__row")].findIndex(
        (row) => row.getAttribute("aria-checked") === "true",
      );
    const arrow = (key: string) =>
      document.activeElement?.dispatchEvent(
        new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }),
      );

    pick(root, '.settings-choice__row[aria-checked="true"]').focus();
    expect(checkedIndex()).toBe(1);
    arrow("ArrowDown");
    await settle();
    expect(checkedIndex()).toBe(2);
    expect(document.activeElement).toBe(pick(root, '.settings-choice__row[aria-checked="true"]'));
    expect(loadSettingsPreferences().scrollSpeed).toBe("fast");

    arrow("ArrowUp");
    await settle();
    expect(checkedIndex()).toBe(1);
    expect(document.activeElement).toBe(pick(root, '.settings-choice__row[aria-checked="true"]'));
    expect(loadSettingsPreferences().scrollSpeed).toBe("normal");

    // 언어 화면은 고를 때마다 다른 언어로 다시 그려진다 — 그래도 포커스는 이어진다.
    pick(root, ".settings-choice .icon-tap").click();
    await settle();
    settingsRow(root, "language").click();
    await settle();
    pick(root, '.settings-choice__row[aria-checked="true"]').focus();
    arrow("ArrowDown");
    await settle();
    expect(pick(root, ".pair-bar__title").textContent).toBe("언어");
    arrow("ArrowDown");
    await settle();
    expect(pick(root, ".pair-bar__title").textContent).toBe("Language");
    expect(document.activeElement).toBe(pick(root, '.settings-choice__row[aria-checked="true"]'));
    expect(document.activeElement?.querySelector(".settings-choice__label")?.textContent).toBe(
      "English",
    );
  });

  /**
   * The notifications screen redraws once more when the system answers the
   * permission read. That redraw must not drop the row a keyboard user just
   * moved to, or the next arrow goes nowhere.
   */
  it("알림 화면은 권한 응답으로 다시 그려져도 고른 행이 포커스를 지킨다", async () => {
    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, notifications: "approvals" });
    notificationPermission = "default";
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    await settle();
    settingsRow(root, "notifications").click();
    await settle();
    const arrow = (key: string) =>
      document.activeElement?.dispatchEvent(
        new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }),
      );

    // Not yet decided: the sheet answers, the note changes, the screen
    // redraws — focus still holds.
    pick(root, '.settings-choice__row[aria-checked="true"]').focus();
    arrow("ArrowUp");
    await settle();
    expect(loadSettingsPreferences().notifications).toBe("all");
    expect(permissionRequests).toBe(1);
    expect(document.activeElement).toBe(pick(root, '.settings-choice__row[aria-checked="true"]'));

    // Already granted: nothing changes, nothing redraws, focus still holds.
    arrow("ArrowDown");
    await settle();
    expect(loadSettingsPreferences().notifications).toBe("approvals");
    expect(permissionRequests).toBe(1);
    expect(document.activeElement).toBe(pick(root, '.settings-choice__row[aria-checked="true"]'));
  });

  /** A switch stays where focus was: flipping 햅틱 twice from the keyboard must work. */
  it("스위치 행은 켜고 끌 때 포커스를 지킨다", async () => {
    biometricStatus = () => Promise.resolve({ isAvailable: true, biometryType: 2 });
    biometricAuth = () => Promise.resolve();
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    await settle();

    settingsRow(root, "haptics").focus();
    settingsRow(root, "haptics").click();
    await settle();
    expect(settingsRow(root, "haptics").getAttribute("aria-checked")).toBe("false");
    expect(document.activeElement).toBe(settingsRow(root, "haptics"));
    settingsRow(root, "haptics").click();
    await settle();
    expect(settingsRow(root, "haptics").getAttribute("aria-checked")).toBe("true");
    expect(document.activeElement).toBe(settingsRow(root, "haptics"));

    settingsRow(root, "face-id").focus();
    settingsRow(root, "face-id").click();
    await settle();
    expect(settingsRow(root, "face-id").getAttribute("aria-checked")).toBe("false");
    expect(document.activeElement).toBe(settingsRow(root, "face-id"));
  });

  it("선택 화면에서 탭으로 고르면 포커스를 옮기지 않는다", async () => {
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    await settle();
    settingsRow(root, "scroll").click();
    await settle();

    root.querySelectorAll<HTMLButtonElement>(".settings-choice__row")[1]?.click();
    await settle();
    expect(document.activeElement?.matches(".settings-choice__row")).not.toBe(true);
  });

  it("도움말 행이 시스템 브라우저로 도움말 주소를 연다", async () => {
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    await settle();
    invocations.length = 0;

    const help = settingsRow(root, "help");
    expect(help.disabled).toBe(false);
    help.click();
    await settle();

    expect(openedUrls).toEqual([HELP_URL]);
    expect(invocations.some((call) => call.command.startsWith("plugin:opener"))).toBe(false);
    expect(root.querySelector(".settings")).not.toBeNull();
  });

  it("도움말을 열지 못하면 배너로 알린다", async () => {
    failOpen = true;
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    await settle();

    settingsRow(root, "help").click();
    await settle();

    expect(pick(root, ".toast--destructive").textContent).toBe(
      t("링크를 열지 못했습니다: {message}", { message: `Not allowed to open url ${HELP_URL}` }),
    );
    expect(root.querySelector(".settings")).not.toBeNull();
  });

  it("피드백 보내기 행이 이슈 페이지를 연다", async () => {
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    await settle();

    settingsRow(root, "feedback").click();
    await settle();

    expect(openedUrls).toHaveLength(1);
    expect(openedUrls[0]?.startsWith("https://github.com/hebbianai/hebbian-releases/issues/new?")).toBe(
      true,
    );
    expect(openedUrls[0]).toContain(encodeURIComponent(packageMetadata.version));
    expect(root.querySelector(".settings")).not.toBeNull();
  });

  it("the Privacy policy row opens the policy in the system browser, in the app's language", async () => {
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    await settle();

    settingsRow(root, "privacy-policy").click();
    await settle();

    expect(openedUrls).toEqual([privacyPolicyUrl(currentLanguage())]);
    expect(root.querySelector(".settings")).not.toBeNull();
  });

  it("호스트 상세 저장은 화면에 없는 키와 식별자를 보존한다", async () => {
    censusReports = [
      {
        server_id: "lab",
        server_label: "Loopback lab",
        outcome: { state: "listed", sessions: [remoteSession()] },
      },
    ];
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    pick(root, ".settings__host").click();
    pick(root, ".host-settings__list-row").click();
    await settle();

    const port = root.querySelector<HTMLInputElement>('[name="port"]');
    if (!port) throw new Error("host port input missing");
    port.value = "2222";
    port.dispatchEvent(new Event("input", { bubbles: true }));
    pick(root, ".host-settings__save").click();
    await settle();

    const saved = invocations.find((entry) => entry.command === "save_server")?.args.entry as
      | ReturnType<typeof serverRow>
      | undefined;
    expect(saved?.port).toBe(2222);
    expect(saved?.id).toBe("lab");
    expect(saved?.host_key_fingerprint).toBe(serverRow().host_key_fingerprint);

    pick(root, ".host-settings__list-row").click();
    await settle();
    expect(root.querySelector(".host-settings__status--connected")).not.toBeNull();
  });

  /**
   * 폰은 이 상자에 SSH 로 직접 닿는다. 시작만 노트북을 거치던 것은 게이트웨이가
   * 강제 명령 키의 생성을 거절했기 때문이고, 운영자가 `--allow-create` 를 켜면
   * 이 경로가 열린다 — 노트북이 꺼져 있어도.
   */
  it("서버 화면에서 세션을 시작하면 그 상자에 만들고 곧장 붙는다", async () => {
    createRefusal = false;
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    pick(root, ".settings__host").click();
    pick(root, ".host-settings__list-row").click();
    await settle();

    pick(root, ".host-settings__start").click();
    await settle();

    const created = invocations.find((entry) => entry.command === "ssh_create_session");
    expect((created?.args as { serverId?: string } | undefined)?.serverId).toBe("lab");
    // 만든 뒤 그 세션에 붙는다 — 만들고 목록으로 돌아가면 방금 만든 것을
    // 사람이 다시 찾아야 한다.
    expect(invocations.map((entry) => entry.command)).toContain("attach_session");
  });

  /**
   * 켜지 않은 키의 거절은 숨기지 않는다. 그 문장이 어느 플래그를 켜야 하는지
   * 말하고, 그것을 켤 수 있는 사람이 지금 화면을 보고 있다.
   */
  it("생성을 허용하지 않은 상자의 거절 문장을 그대로 보여준다", async () => {
    createRefusal = true;
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    pick(root, ".settings__host").click();
    pick(root, ".host-settings__list-row").click();
    await settle();

    pick(root, ".host-settings__start").click();
    await settle();

    expect(root.querySelector(".toast")?.textContent).toContain("--allow-create");
    expect(invocations.map((entry) => entry.command)).not.toContain("attach_session");
    createRefusal = false;
  });

  it("편집 전 호스트 확인 결과를 새 엔드포인트 상태로 재사용하지 않는다", async () => {
    censusReports = [];
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    pick(root, ".settings__host").click();
    holdServerDiscovery = true;
    pick(root, ".host-settings__list-row").click();
    await settle();

    const port = root.querySelector<HTMLInputElement>('[name="port"]');
    if (!port) throw new Error("host port input missing");
    port.value = "2222";
    port.dispatchEvent(new Event("input", { bubbles: true }));
    pick(root, ".host-settings__save").click();
    await settle();

    releaseServerDiscovery?.(false);
    await settle();

    expect(root.querySelector(".host-settings__offline")).toBeNull();
  });

  it("호스트 저장 중에는 이전 엔드포인트 재시도를 취소한다", async () => {
    censusReports = [];
    const clearTimeout = vi.spyOn(window, "clearTimeout");
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    pick(root, ".settings__host").click();
    holdServerDiscovery = true;
    pick(root, ".host-settings__list-row").click();
    await settle();
    releaseServerDiscovery?.(false);
    await settle();

    const retry = pick(root, ".host-settings__retry");
    const port = root.querySelector<HTMLInputElement>('[name="port"]');
    if (!port) throw new Error("host port input missing");
    port.value = "2222";
    port.dispatchEvent(new Event("input", { bubbles: true }));
    holdServerMutation = "save";
    pick(root, ".host-settings__save").click();
    await settle();

    retry.click();
    expect(root.querySelector(".host-settings__retry")).toBeNull();
    expect(invocations.filter((entry) => entry.command === "discover_sessions")).toHaveLength(1);
    expect(clearTimeout).toHaveBeenCalled();

    releaseServerMutation?.();
    await settle();
    clearTimeout.mockRestore();
  });

  it("호스트 저장 실패 뒤 편집한 값을 그대로 둔다", async () => {
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    pick(root, ".settings__host").click();
    pick(root, ".host-settings__list-row").click();
    await settle();

    const port = root.querySelector<HTMLInputElement>('[name="port"]');
    if (!port) throw new Error("host port input missing");
    port.value = "2222";
    port.dispatchEvent(new Event("input", { bubbles: true }));
    failServerMutation = true;
    pick(root, ".host-settings__save").click();
    await settle();

    expect(root.querySelector<HTMLInputElement>('[name="port"]')?.value).toBe("2222");
  });

  it("호스트 저장이 무효화한 census의 로딩 상태를 남기지 않는다", async () => {
    holdCensus = true;
    const root = await launch();
    expect(root.querySelector(".home__pull--busy")).not.toBeNull();
    pick(root, ".work-foot__settings").click();
    pick(root, ".settings__host").click();
    pick(root, ".host-settings__list-row").click();
    await settle();

    const port = root.querySelector<HTMLInputElement>('[name="port"]');
    if (!port) throw new Error("host port input missing");
    port.value = "2222";
    port.dispatchEvent(new Event("input", { bubbles: true }));
    pick(root, ".host-settings__save").click();
    await settle();
    pick(root, ".host-settings .icon-tap").click();
    pick(root, ".settings .icon-tap").click();

    expect(root.querySelector(".home__pull--busy")).toBeNull();
    releaseCensus?.();
    await settle();
    expect(root.querySelector(".home__pull--busy")).toBeNull();
  });

  /**
   * 시안에는 "시작된 Agents 1,284", "Agent 시간 142h", "생성된 PR 96" 같은
   * 통계와 계정 사용량 바가 있었다. 이 앱은 그 어느 것도 세지 않는다. 그럴듯한
   * 숫자를 렌더하면 화면이 측정하지 않은 것을 측정했다고 주장하고, 그 화면을
   * 보고 사람이 판단한다. 자리만 잡아두는 회색 상자도 두지 않는다 — 영원히
   * 비어 있는 카드는 고장으로 읽힌다.
   */
  it("세지 않은 숫자를 홈에 적지 않는다", async () => {
    censusReports = [
      {
        server_id: "a",
        server_label: "가 서버",
        outcome: { state: "listed", sessions: [remoteSession()] },
      },
    ];

    const root = await launch();

    const text = root.textContent ?? "";
    // 한국어와 영어 양쪽을 검사한다 — 한쪽만 막으면 다른 로케일에서 가짜
    // 숫자가 되살아나도 시험이 통과한다.
    for (const claim of [
      "시작된",
      "Agent 시간",
      "생성된 PR",
      "계정 사용량",
      "워크트리",
      "Agents started",
      "Agent hours",
      "PRs opened",
      "worktree",
    ]) {
      expect(text).not.toContain(claim);
    }
  });

  it("shows connection failure without a separate server card on empty Home", async () => {
    censusReports = [
      {
        server_id: "lab",
        server_label: "Loopback lab",
        outcome: { state: "unreachable", code: "x", detail: "y" },
      },
    ];

    const root = await launch();

    const text = root.textContent ?? "";
    expect(text).not.toContain("Loopback lab");
    expect(root.querySelector(".failures")).toBeNull();
    expect(text).toMatch(/Could not connect|연결하지 못했습니다/);
  });
});

describe("v2 페어링 — QR과 코드가 둘 다 있어야", () => {
  beforeEach(() => {
    invocations.length = 0;
    offlineCalls.length = 0;
    pairOfflineError = undefined;
  });

  const V2 = "hmux-pair:2?s=AAAAAAAAAAAAAAAAAAAAAA&c=BBBBBBBBBBBBBBBBBBBBBBBBBBBB";

  /**
   * v1 QR 을 스캔한 사람에게 코드를 물으면 답이 없는 질문이 되고, v2 QR 을 v1
   * 으로 다루면 "노트북에 연결할 수 없습니다"라는 틀린 진단이 나온다. 흐름을
   * 가르는 것이 이 화면의 첫 일이다.
   */
  it("v2 QR을 스캔하면 노트북에 붙지 않고 코드를 묻는다", async () => {
    const root = await openPairing();

    const area = root.querySelector("textarea");
    if (!area) throw new Error("no textarea");
    area.value = V2;
    pick(root, ".paste__submit").click();
    await settle();

    // 코드 입력 칸이 떴고, v1 경로는 건드리지 않았다.
    expect(root.querySelector(".form__input--code")).not.toBeNull();
    expect(invocations.find((entry) => entry.command === "pair_from_scan")).toBeUndefined();
  });

  /**
   * 노트북 1단계의 QR 은 앱 설치 페이지 주소다. 앱을 이미 깐 폰이 그것을 대면
   * SSH 해독기까지 내려가 "hmux 페어링 코드가 아닙니다" 로 끝났다 — 맞는
   * 말이지만 다음에 무엇을 할지 말해 주지 않는다(2026-09-04 사용자 보고).
   */
  it("설치 페이지 주소를 스캔하면 무엇을 해야 하는지 말해 준다", async () => {
    const root = await openPairing();

    const area = root.querySelector("textarea");
    if (!area) throw new Error("no textarea");
    area.value = "https://github.com/hebbianai/hebbian-releases/releases/latest";
    pick(root, ".paste__submit").click();
    await settle();

    expect(root.querySelector(".toast")?.textContent).toBe(
      t("앱을 내려받는 주소입니다. 노트북에서 '이 컴퓨터와 페어링'을 눌러 다음 코드를 띄우세요."),
    );
    // SSH 해독기까지 내려가지 않는다.
    expect(invocations.find((entry) => entry.command === "pair_from_scan")).toBeUndefined();
  });

  it("입력한 코드가 정규화되어 넘어간다", async () => {
    const root = await openPairing();
    const area = root.querySelector("textarea");
    if (!area) throw new Error("no textarea");
    area.value = V2;
    pick(root, ".paste__submit").click();
    await settle();

    const code = root.querySelector<HTMLInputElement>(".form__input--code");
    if (!code) throw new Error("no code input");
    // 사람이 화면을 보고 치는 방식: 소문자에 하이픈.
    code.value = "k7f2-q0";
    pick(root, ".pair__code").click();
    await settle();

    expect(offlineCalls).toEqual([{ scanned: V2, code: "K7F2Q0" }]);
  });

  /**
   * 유도 비용을 치르기 전에 되돌려 준다. 그리고 페이로드를 잃지 않는다 — 틀린
   * 것은 코드 한 글자인데 QR 을 다시 스캔하게 만들면 사용자는 노트북으로
   * 돌아간다.
   */
  it("코드가 여섯 글자가 아니면 유도를 걸지 않고 화면에 남는다", async () => {
    const root = await openPairing();
    const area = root.querySelector("textarea");
    if (!area) throw new Error("no textarea");
    area.value = V2;
    pick(root, ".paste__submit").click();
    await settle();

    const code = root.querySelector<HTMLInputElement>(".form__input--code");
    if (!code) throw new Error("no code input");
    code.value = "K7F2";
    pick(root, ".pair__code").click();
    await settle();

    expect(offlineCalls).toEqual([]);
    // 여전히 코드 화면이고, 이유가 적혀 있다.
    expect(root.querySelector(".form__input--code")).not.toBeNull();
    expect(root.textContent ?? "").toMatch(/6|six/);
  });

  /**
   * A key this phone's secure store does not keep: the code screen says what
   * to do in the phone's own sentence, as online pairing does, and keeps the
   * payload so a retry after the reset needs no rescan.
   */
  it("says to reset the device when this phone could not save the pairing key", async () => {
    pairOfflineError = {
      code: "identity_not_kept",
      message: "keep the SSH key failed: the keychain refused (-26276); Reset device in Settings, then pair again",
    };
    const root = await openPairing();
    const area = root.querySelector("textarea");
    if (!area) throw new Error("no textarea");
    area.value = V2;
    pick(root, ".paste__submit").click();
    await settle();
    const code = root.querySelector<HTMLInputElement>(".form__input--code");
    if (!code) throw new Error("no code input");
    code.value = "K7F2QX";
    pick(root, ".pair__code").click();
    await settle();

    expect(root.querySelector(".form__input--code")).not.toBeNull();
    const notice = pick(root, ".paste__form .pair-notice");
    expect([...notice.children].map((line) => line.textContent)).toEqual([
      t("pairing.error.keyNotSaved"),
      "identity_not_kept",
    ]);
  });

  /** v1 QR 은 예전 경로 그대로여야 한다. */
  it("v1 QR은 코드를 묻지 않고 노트북에 붙는다", async () => {
    const root = await openPairing();
    const area = root.querySelector("textarea");
    if (!area) throw new Error("no textarea");
    area.value = "hmux-pair:1?a=192.0.2.10&p=47821&t=abc&k=ssh-ed25519&f=x&e=1";
    pick(root, ".paste__submit").click();
    await settle();

    expect(invocations.find((entry) => entry.command === "pair_from_scan")).toBeDefined();
    expect(offlineCalls).toEqual([]);
  });
});

/**
 * 페어링한 컴퓨터(허브) 경로.
 *
 * 이 배선이 없던 동안 Rust 는 붙는 데 성공한 컴퓨터를 저장하고 있었는데 화면이
 * 그것을 읽지 않아서, 사용자는 앱을 켤 때마다 책상으로 돌아가 QR 을 다시
 * 스캔했다 — 그리고 그 사실은 코드 어디에도 드러나지 않았다. 여기 시험들이
 * 고정하는 것이 그 한 줄이다.
 */
describe("페어링한 컴퓨터", () => {
  beforeEach(() => {
    invocations.length = 0;
    refuseWritableAttach = false;
    censusReports = [];
    vi.resetModules();
  });

  it("앱을 켜면 저장된 컴퓨터의 세션이 재스캔 없이 뜬다", async () => {
    hubRows = [hubRow()];

    const root = await launch();

    expect(invocations.map((entry) => entry.command)).toContain("hub_list");
    const text = root.textContent ?? "";
    expect(text).toContain("배선");
  });

  it("연결 경로와 무관하게 컴퓨터 선택 줄을 만들지 않는다", async () => {
    hubRows = [{ ...hubRow(), relay_offered: false }];

    const root = await launch();

    expect(root.textContent ?? "").not.toContain(hubRow().endpoint);
    expect(root.textContent ?? "").toContain("배선");
  });

  it("컴퓨터를 고르지 않아도 통합 목록을 자동으로 갱신한다", async () => {
    hubRows = [hubRow()];
    const root = await launch();

    const commands = invocations.map((entry) => entry.command);
    expect(commands).toContain("hub_open");
    expect(commands).not.toContain("hub_probe");
    expect(root.textContent ?? "").toContain("배선");
  });

  it("leaving while the hub opens interrupts the wait before a late answer", async () => {
    hubRows = [hubRow()];
    holdNextWritableAttach = true;
    const root = await launch();
    pick(root, ".work-row__open").click();
    await settle();
    pick(root, ".work-foot__settings").click();
    await settle();
    expect(invocations.some(({ command, args }) => command === "detach_session" && args.attachmentId === null)).toBe(true);
    releaseHeldWritableAttach?.("superseded");
    await settle();
    expect(root.querySelector(".session")).toBeNull();
    expect(invocations.filter(({ command }) => command === "attach_hub_session")).toHaveLength(1);
  });

  it.each(["Back", "dispose"])("%s interrupts a Retry waiting for the hub", async (action) => {
    hubRows = [hubRow()];
    hubFailures = [{ code: "hub_attach_failed", message: "verify" }];
    const root = await launch();
    pick(root, ".work-row__open").click();
    await settle();
    holdNextWritableAttach = true;
    pick(root, ".session .banner__action").click();
    await settle();
    expect(releaseHeldWritableAttach).toBeDefined();
    if (action === "Back") pick(root, ".session__back").click();
    else disposeApp?.();
    await settle();
    expect(invocations.some(({ command, args }) => command === "detach_session" && args.attachmentId === null)).toBe(true);
    releaseHeldWritableAttach?.("superseded");
    await settle();
    expect(root.querySelector(".terminal")).toBeNull();
    expect(invocations.filter(({ command }) => command === "attach_hub_session")).toHaveLength(2);
  });

  it.each([
    "verify", "capabilities", "start", "not_told", "password", "rsa_host_key", "rsa_login",
    "no_key_file", "key_locked", "key_unusable", "untrusted", "revoked", "route",
    "other_host_key", "login_refused", "unreachable", "other_host", "future", "unknown", "lost",
  ])("shows the last terminal opening failure in place and retries (%s)", async (reason) => {
    hubRows = [hubRow()];
    const failed = (message: string) => ({ code: "hub_attach_failed", message });
    const known = !["future", "unknown", "lost"].includes(reason);
    const failure = reason === "lost"
      ? { code: "hmux_transport_interrupted", message: "the Hmux transport read was interrupted" } : failed(reason);
    hubFailures = known ? [failure] : [failure, failure];
    const root = await launch();
    pick(root, ".work-row__open").click();
    await settle();
    const roles = () => invocations.filter(({ command }) => command === "attach_hub_session").map(({ args }) => args.writable);
    expect(roles()).toEqual(known ? [true] : [true, false]);
    const key = known ? `terminal.attach.${reason}` : "terminal.connectionLost";
    const banner = pick(root, ".session .banner");
    expect(en[key]).toBeTruthy();
    expect(ko[key]).toMatch(/[가-힣]/);
    expect(banner.textContent).toContain(t(key));
    expect(root.querySelector(".terminal")).toBeNull();
    pick(root, ".session .banner__action").click();
    await settle();
    expect(roles()).toEqual(known ? [true, true] : [true, false, true]);
    expect(root.querySelector(".session .banner")).toBeNull();
    expect(root.querySelector(".terminal")).not.toBeNull();
  });

  it("shows the observer's reason after a controller conflict", async () => {
    hubRows = [hubRow()];
    hubFailures = [
      { code: "hmux_controller_conflict", message: "Another client controls the session" },
      { code: "hub_attach_failed", message: "login_refused" },
    ];
    const root = await launch();
    pick(root, ".work-row__open").click();
    await settle();
    expect(invocations.filter(({ command }) => command === "attach_hub_session").map(({ args }) => args.writable)).toEqual([true, false]);
    expect(pick(root, ".session .banner").textContent).toContain(t("terminal.attach.login_refused"));
  });

  it.each([
    ["hmux_transport_closed", "Hmux Host refused attach (TransportClosed): local Hmux attach failed"],
    ["hmux_transport_closed", "Hmux could not deliver the initial terminal viewport: queue unavailable"],
    ["hmux_unexpected_frame", "Hmux Host sent output while client expected hello_ack"],
    ["hmux_transport_write_not_started", "The frame was refused before admission"],
    ["hmux_transport_interrupted", "the Hmux transport read was interrupted"],
  ])("keeps the Hmux diagnostic in session info and preserves refusal placement (%s, %s)", async (code, message) => {
    hubRows = [hubRow()];
    hubFailures = [{ code, message: "First failure" }, { code, message }];
    const root = await launch();
    pick(root, ".work-row__open").click();
    await settle();
    expect(invocations.filter(({ command }) => command === "attach_hub_session").map(({ args }) => args.writable)).toEqual([true, false]);
    const diagnostic = `${message} (${code})`;
    if (code === "hmux_transport_interrupted") {
      expect(pick(root, ".session .banner").textContent).toContain(t("terminal.connectionLost"));
      pick(root, ".session__back").click();
      await settle();
    } else {
      expect(root.querySelector(".session .banner")).toBeNull();
      expect(pick(root, ".toast--destructive .toast__title").textContent).toBe(diagnostic);
    }
    await holdRow(pick(root, ".work-row__open"));
    await settle();
    [...root.querySelectorAll<HTMLButtonElement>(".row-menu__item")].find((item) => item.textContent === t("sessionInfo.action"))?.click();
    await settle();
    expect(pick(root, '.session-info [data-fact="lastError"] dd').textContent).toContain(diagnostic);
  });

  it("살아 있는 허브 세션을 누르면 터미널을 연다", async () => {
    hubRows = [hubRow()];
    const root = await launch();

    const rows = () => [...root.querySelectorAll<HTMLButtonElement>(".work-row__open")];
    const row = (title: string) => rows().find((candidate) => candidate.textContent?.includes(title));
    // The ended session is not in the Work list; Search finds it, and there
    // it does not open.
    expect(row("끝난 것")).toBeUndefined();
    pick(root, ".work-search").click();
    await settle();
    expect(row("끝난 것")?.disabled).toBe(true);
    pick(root, ".work-search__cancel").click();
    await settle();
    expect(row("끝난 것")).toBeUndefined();
    const live = row("배선");
    expect(live?.disabled).toBe(false);

    live?.click();
    await settle();

    const opened = invocations.find((entry) => entry.command === "attach_hub_session");
    expect(opened).toBeDefined();
    if (!opened) throw new Error("attach_hub_session was not invoked");
    expect(opened.args.hubId).toBe(HUB_ID);
    expect(opened.args.boxId).toBe("this-laptop");
    expect((opened.args.session as { session_id?: string }).session_id).toBe("hub-live");
    expect(root.querySelector(".terminal")).not.toBeNull();
    // A session without a conversation has the terminal only.
    expect(root.querySelector(".session__views")).toBeNull();
    await vi.waitFor(() => expect(root.textContent).toContain("ready"));

    const input = terminalInput(root);
    input.value = "pwd";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    await settle();
    expect(sentInputIntents()).toContainEqual(
      expect.objectContaining({ case: "text", text: "pwd" }),
    );
  });

  /** A session that reports a conversation, opened from the list: on Chat. */
  async function openConversation(offers?: Partial<HubProbeSession>): Promise<HTMLElement> {
    hubRows = [hubRow()];
    hubCatalogSessions = [{
      ...remoteSession(),
      session_id: "hub-live",
      session_name: "배선",
      workspace_id: "agent-ide",
      provider_id: "claude-code",
      launch_program: null,
      box_id: "this-laptop",
      box_label: "맥북",
      conversation: true,
      ...offers,
    }];
    const root = await launch();
    [...root.querySelectorAll<HTMLButtonElement>(".work-row__open")]
      .find((row) => row.textContent?.includes("배선"))?.click();
    await settle();
    await vi.waitFor(() => expect(root.querySelectorAll(".chat__row")).toHaveLength(2));
    return root;
  }

  it.each(["waiting", "writing"] as const)("reconnects the old terminal while a handover is %s", async (phase) => {
    const { ipc } = await import("./ipc");
    const watch = vi.spyOn(ipc, "hubConversationWatch").mockImplementation(async (_, _target, _notice, read) => {
      read?.({ agent_load_v1: true, agent_load: {
        can_handover: false, can_compact: false, handover: { episode: "h", state: phase },
      } });
      return () => {};
    });
    let online = false;
    const connectivity = vi.spyOn(navigator, "onLine", "get").mockImplementation(() => online);
    try {
      const root = await openConversation({
        chat_watch: true, presentation: { kind: "agent", agentId: "river", displayState: "waiting" },
      });
      expect(watch).toHaveBeenCalledTimes(1);
      const previous = activeAttachmentId!;
      await vi.waitFor(() => expect(pendingTerminalReads.has(previous)).toBe(true));
      activeAttachmentId = undefined;
      pendingTerminalReads.get(previous)?.resolve(new TextEncoder().encode(JSON.stringify({
        kind: "closed", code: "hmux_transport_closed", message: "Transport closed", retryDirective: "reconnect",
      })).buffer);
      await settle();
      expect(root.querySelector(".session .banner__action")?.textContent).toBe(t("terminal.reconnectNow"));
      online = true;
      window.dispatchEvent(new Event("online"));
      await vi.waitFor(() => expect(activeAttachmentId).toBeDefined());
      expect(activeAttachmentId).not.toBe(previous);
      expect(root.querySelector(".session .banner")).toBeNull();
    } finally {
      connectivity.mockRestore();
      watch.mockRestore();
    }
  });

  it.each(["Chat", "terminal"])("follows a %s handover past an empty listing with the draft intact", async (kind) => {
    const { ipc } = await import("./ipc");
    const owned = kind === "Chat";
    const row = {
      ...serverAgentSession(), box_id: "this-laptop", box_label: "Laptop", session_name: "River",
      session_id: owned ? "river" : "old", agent_chat: owned, conversation: !owned, chat_watch: true,
      prompt_images: true, presentation: { kind: "agent", agentId: "river", displayState: "waiting" },
    } as HubProbeSession;
    hubRows = [hubRow()];
    let restarting = false;
    let reads = 0;
    const probe = vi.spyOn(ipc, "hubOpen").mockImplementation(async (id) => ({
      ...hubProbe(), id, boxes: [], sessions: !restarting ? [row] : ++reads === 1 ? [] :
        [{ ...row, session_id: owned ? "river" : "new", terminal_epoch: "new-epoch" }],
    }) as never);
    const timeline = vi.spyOn(ipc, "hubAgentChatTimeline").mockImplementation(async () => ({
      outcome: "timeline", timeline: { provider_id: "claude", history_complete: true, latest: 1, pending: [], queued: [],
        items: [{ kind: "message", sequence: 1, role: "agent", text: reads >= 2 ? "New chat" : "Old chat" }] },
    }));
    const transcript = vi.spyOn(ipc, "hubConversationTranscript").mockImplementation(async (_, target) => ({
      outcome: "transcript", conversation_id: target.sessionId, history_complete: true,
      entries: [{ role: "agent", text: target.sessionId === "new" ? "New chat" : "Old chat" }],
    }));
    let report: Parameters<typeof ipc.hubAgentChatWatch>[3];
    const watch = owned
      ? vi.spyOn(ipc, "hubAgentChatWatch").mockImplementation(async (_, _target, _notice, onLoad) => {
          report = onLoad;
          return () => {};
        })
      : vi.spyOn(ipc, "hubConversationWatch").mockImplementation(async (_, _target, _notice, onLoad) => {
          report = onLoad;
          return () => {};
        });
    try {
      if (!owned) {
        const { queueKey, saveReturnedDraft } = await import("./chatQueue");
        saveReturnedDraft(localStorage, queueKey(HUB_ID, row.box_id, row.workspace_id, row.session_id),
          "Review", "identity_changed", [{ id: "shot", mediaType: "image/png", dataB64: "iVBORw0K" }]);
      }
      const root = await launch();
      pick(root, ".work-row__open").click();
      await vi.waitFor(() => expect(root.querySelector(".chat__messages")?.textContent).toContain("Old chat"));
      const input = () => pick<HTMLTextAreaElement>(root, ".chat__input");
      input().value = "Still typing";
      input().dispatchEvent(new Event("input"));
      expect(report).toBeTypeOf("function");
      const status = { can_handover: false, can_compact: false };
      report?.({ agent_load_v1: true, agent_load: { ...status, handover: { episode: "h", state: "writing" } } });
      restarting = true;
      report?.({ agent_load_v1: true, agent_load: null });
      await settle();
      expect(input().value).toBe("Still typing");
      if (!owned) {
        expect(root.querySelectorAll(".chat__pictures img")).toHaveLength(1);
        expect(pick<HTMLButtonElement>(root, ".chat__send").disabled).toBe(true);
      }
      expect(root.textContent).not.toContain(t("chat.ended"));
      expect(root.textContent).not.toContain(t("agentChat.wait.agentNotFound"));
      expect(root.textContent).not.toContain(t("chat.status.exited"));
      await vi.waitFor(() => expect(root.querySelector(".chat__messages")?.textContent).toContain("New chat"), { timeout: 4_000 });
      expect(reads).toBeGreaterThanOrEqual(2);
      expect(input().value).toBe("Still typing");
      if (!owned) expect(root.querySelectorAll(".chat__pictures img")).toHaveLength(1);
      expect(root.querySelector(".chat__messages")?.textContent).not.toContain("Old chat");
      expect(root.querySelector(".chat__send:disabled")).toBeNull();
      if (!owned) {
        // The replacement watch may still see the same handover starting.
        const arrived = reads;
        report?.({ agent_load_v1: true, agent_load: { ...status, handover: { episode: "h", state: "starting" } } });
        report?.({ agent_load_v1: true, agent_load: null });
        await settle();
        expect(reads).toBe(arrived);
      }
    } finally {
      disposeApp?.(); disposeApp = undefined;
      for (const mock of [watch, probe, timeline, transcript]) mock.mockRestore();
    }
  });

  it("opens a session that reports a conversation on Chat, with the terminal one tap away", async () => {
    const root = await openConversation();

    expect(pick(root, '.session__view[data-view="chat"]').getAttribute("aria-selected")).toBe("true");
    expect(root.querySelector(".tray")).toBeNull();
    const asked = invocations.find((entry) => entry.command === "hub_conversation_transcript");
    expect(asked?.args).toMatchObject({
      id: HUB_ID,
      input: { boxId: "this-laptop", workspaceId: "agent-ide", sessionId: "hub-live", personViews: true },
    });
    // The terminal keeps running under the chat: same writable attach, records still read.
    const attaches = invocations.filter((entry) => entry.command === "attach_hub_session");
    expect(attaches).toHaveLength(1);
    expect(attaches[0].args.writable).toBe(true);
    expect(invocations.map((entry) => entry.command)).toContain("next_terminal_record");

    pick(root, '.session__view[data-view="terminal"]').click();
    await settle();
    expect(root.querySelector(".chat")).toBeNull();
    expect(root.querySelector(".tray")).not.toBeNull();
    const input = terminalInput(root);
    input.value = "pwd";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    await settle();
    expect(sentInputIntents()).toContainEqual(
      expect.objectContaining({ case: "text", text: "pwd" }),
    );

    // Back to Chat: the same messages, no second attach.
    pick(root, '.session__view[data-view="chat"]').click();
    await settle();
    expect(root.querySelectorAll(".chat__row")).toHaveLength(2);
    expect(invocations.filter((entry) => entry.command === "attach_hub_session")).toHaveLength(1);
  });

  it.each(["waiting", "working"] as const)("times an attached turn on the computer listed as %s until disconnect", async (displayState) => {
    const { ipc } = await import("./ipc");
    const now = Date.now() - 7 * 60_000;
    const open = ipc.hubOpen;
    const probe = vi.spyOn(ipc, "hubOpen").mockImplementation(async (id) => ({ ...await open(id), now_unix_ms: now }));
    try {
      const root = await openConversation({
        presentation: { displayState, workingSinceMs: displayState === "working" ? now - 100 * 60_000 : undefined },
      });
      const record = new TextEncoder().encode(JSON.stringify({
        kind: "control", body: { kind: "agent_runtime_state", payload: {
          lifecycle: "running", activity: "working", attention: "none", revision: "2",
          quiet_since_unix_ms: now - 83 * 60_000,
        } },
      }));
      pendingTerminalReads.get(activeAttachmentId!)!.resolve(record.buffer);
      await settle();
      const line = () => root.querySelector(".chat__status .working-turn--quiet");
      expect(line()?.textContent).toBe("No output · 1 hr 23 min");
      pendingTerminalReads.get(activeAttachmentId!)!.reject(new Error("Connection lost"));
      await settle();
      expect(line()).toBeNull();
    } finally {
      probe.mockRestore();
    }
  });

  it("opens the terminal straight from the card of an approval that is answered there", async () => {
    hubRows = [hubRow()];
    hubCatalogSessions = [{
      ...remoteSession(),
      session_id: "hub-live",
      workspace_id: "agent-ide",
      provider_id: "claude",
      launch_program: null,
      box_id: "this-laptop",
      box_label: "맥북",
      conversation: true,
      approval_answer: true,
      presentation: {
        displayState: "blocked",
        approval: { attentionId: "attention-3", request: { toolName: "Bash", summary: "cargo test", choices: [] } },
      },
    }];
    const root = await launch();
    const open = pick(root, ".needs-you__card .needs-you__action--primary");
    expect(open.textContent).toBe(t("chat.openTerminal"));
    open.click();
    await settle();

    expect(pick(root, '.session__view[data-view="terminal"]').getAttribute("aria-selected")).toBe("true");
    expect(root.querySelector(".chat")).toBeNull();
    expect(root.querySelector(".tray")).not.toBeNull();
    expect(invocations.filter((entry) => entry.command === "attach_hub_session")).toHaveLength(1);
    pick(root, ".session__header .session__back").click();
    await settle();
    expect(root.querySelector(".workspace--drawer .needs-you__card")).not.toBeNull();
    expect(root.querySelector(".terminal")).toBeNull();
  });

  it("copies a code block from the agent's answer onto the clipboard", async () => {
    const root = await openConversation();

    pick(root, ".chat__code-copy").click();
    await settle();
    expect(copiedTexts).toEqual(["pnpm test --run"]);
    expect(root.querySelector(".toast--destructive")).toBeNull();
  });

  // The answer stays selectable; the banner says to select it rather than
  // pretending the copy happened.
  it("says to long-press when the clipboard refuses a code block", async () => {
    failCopy = true;
    const root = await openConversation();

    pick(root, ".chat__code-copy").click();
    await settle();
    expect(pick(root, ".toast--destructive").textContent).toBe(
      t("복사하지 못했습니다 — 길게 눌러 선택하세요"),
    );
    expect(root.querySelector(".chat__code-copy")).not.toBeNull();
  });


  it.each([false, true])("opens a failed answer reply in the agent composer without losing a draft (Chat %s)", async (chat) => {
    hubRows = [hubRow()];
    hubCatalogSessions = [{
      ...remoteSession(), session_id: "hub-live", session_name: "First agent",
      workspace_id: chat ? "" : "agent-ide", provider_id: "claude", box_id: "this-laptop", box_label: "Laptop",
      ...(chat ? { session_class: "chat_owned", agent_chat: true } : { conversation: true }),
    }];
    const root = await launch();
    const tap = (text: string) => pushActivationChannel?.onmessage?.({
      hub: HUB_ID, sessionId: "hub-live", unsent: { text },
    });
    tap("My first reply");
    await settle();
    const input = () => pick<HTMLTextAreaElement>(root, ".chat__input");
    expect(input().value).toBe("My first reply");
    input().value = "Already here";
    input().dispatchEvent(new Event("input"));
    tap("My next reply");
    await settle();
    if (chat) {
      // The first returned reply is being edited. The next one waits apart
      // until the first has been sent or deliberately cleared.
      expect(input().value).toBe("Already here");
      input().value = "";
      input().dispatchEvent(new Event("input"));
      expect(input().value).toBe("My next reply");
    } else {
      expect(input().value).toContain("Already here");
      expect(input().value).toContain("My next reply");
    }
    expect(invocations.some(({ command }) => command === "hub_agent_chat_action" || command === "hub_agent_prompt")).toBe(false);
  });


  it("retries the unedited Chat reply under the same press and conversation", async () => {
    hubRows = [hubRow()];
    hubCatalogSessions = [{
      ...remoteSession(), session_id: "chat-1", session_name: "Chat agent",
      workspace_id: "", provider_id: "claude", box_id: "this-laptop", box_label: "Laptop",
      session_class: "chat_owned", agent_chat: true,
    }];
    const root = await launch();
    pushActivationChannel?.onmessage?.({
      hub: HUB_ID, sessionId: "chat-1", unsent: { text: "Next", clientId: "alert-1", interactionSessionId: "old-chat" },
    });
    await settle();
    pick<HTMLButtonElement>(root, ".chat__send").click();
    await settle();
    expect(invocations.find(({command}) => command === "hub_agent_chat_action")?.args).toMatchObject({
      input: { kind: "send", text: "Next", actionId: "alert-1", expectedInteractionSessionId: "old-chat" },
    });
  });

  /** #625: a tap on a phone alert opens the agent it names, as a tap on its row would. */
  it("opens the agent a tapped phone alert names, after the first read of the list", async () => {
    hubRows = [hubRow()];
    const root = await launch();
    expect(pushActivationChannel).toBeDefined();
    expect(invocations.map((entry) => entry.command)).not.toContain("attach_hub_session");

    pushActivationChannel?.onmessage?.({ hub: HUB_ID, sessionId: "hub-live" });
    await settle();

    const opened = invocations.find((entry) => entry.command === "attach_hub_session");
    expect(opened?.args).toMatchObject({
      hubId: HUB_ID,
      boxId: "this-laptop",
      session: { session_id: "hub-live" },
    });
    expect(root.querySelector(".terminal")).not.toBeNull();

    // A second tap on the agent already on screen does not attach it again.
    pushActivationChannel?.onmessage?.({ hub: HUB_ID, sessionId: "hub-live" });
    await settle();
    expect(invocations.filter((entry) => entry.command === "attach_hub_session")).toHaveLength(1);
  });

  it.each([false, true])("checks a Chat alert after leaving an attached terminal (moved on: %s)", async (movedOn) => {
    const { ipc } = await import("./ipc");
    const { pending, resume } = holdAnswer();
    const checked = vi.spyOn(ipc, "prepareChatAlert").mockImplementation(async () => {
      await pending;
      return {
        boxId: "this-laptop", agentId: "chat-1", kind: "answer", actionId: "press-1",
        expectedInteractionSessionId: "interaction-1", requestId: "req-1", answer: { kind: "permission", allow: false },
      };
    });
    const send = vi.spyOn(ipc, "hubAgentChatAction").mockResolvedValue({ state: "unknown" });
    const authenticate = vi.fn().mockResolvedValue(undefined);
    biometricAuth = authenticate;
    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, approvalBiometric: true });
    hubRows = [hubRow()];
    const chat = {
      ...remoteSession(), session_class: "chat_owned", provider_id: "claude",
      workspace_id: "", box_id: "this-laptop", box_label: "Laptop", agent_chat: true,
    };
    hubCatalogSessions = [...hubProbe().sessions,
      { ...chat, session_id: "chat-1", session_name: "First agent" },
      { ...chat, session_id: "chat-2", session_name: "Other agent" },
    ];
    try {
      const root = await launch();
      pushActivationChannel?.onmessage?.({ hub: HUB_ID, sessionId: "hub-live" });
      await settle();
      expect(root.querySelector(".terminal")).not.toBeNull();
      pushActivationChannel?.onmessage?.({
        hub: HUB_ID, sessionId: "chat-1", chatAnswer: {
          approval: { interactionSessionId: "interaction-1", requestId: "req-1" },
          choice: "deny", category: "dure.chat.request", shown: "generic",
        },
      });
      await settle();
      expect(checked).toHaveBeenCalledOnce();
      expect(pick(root, ".agent-chat-screen .session__title").textContent).toContain("First agent");
      expect(authenticate).not.toHaveBeenCalled();
      if (movedOn) {
        [...root.querySelectorAll<HTMLButtonElement>(".work-row__open")]
          .find((row) => row.textContent?.includes("Other agent"))!.click();
        await settle();
        expect(pick(root, ".agent-chat-screen .session__title").textContent).toContain("Other agent");
      }
      resume();
      await settle();
      expect(authenticate).toHaveBeenCalledTimes(movedOn ? 0 : 1);
      expect(send).toHaveBeenCalledTimes(movedOn ? 0 : 1);
      if (!movedOn) expect(root.textContent).toContain(t("agentChat.uncertain"));
    } finally {
      resume();
      checked.mockRestore();
      send.mockRestore();
    }
  });

  it("shows the pending pairing preview after a paste field edit", async () => {
    const { ipc } = await import("./ipc");
    const root = await openPairing();
    const preview = ipc.hubPreview;
    const { pending, resume } = holdAnswer();
    const held = vi.spyOn(ipc, "hubPreview").mockImplementation(async (code) => { await pending; return preview(code); });
    try {
      root.querySelector<HTMLTextAreaElement>(".paste__payload")!.value = "dure-hub:preview";
      pick(root, ".paste__submit").click();
      await vi.waitFor(() => expect(held).toHaveBeenCalledOnce());
      const name = root.querySelector<HTMLInputElement>(".paste__label")!;
      name.value = "Edited phone";
      name.dispatchEvent(new Event("input", { bubbles: true }));
      resume();
      await settle();
      expect(root.querySelector(".confirm__connect")).not.toBeNull();
    } finally {
      held.mockRestore();
    }
  });

  it("keeps Work open when a pairing succeeds after a group tap", async () => {
    const { ipc } = await import("./ipc");
    hubRows = [hubRow()];
    const root = await openPairing();
    const pair = ipc.pairFromScan;
    const { pending, resume } = holdAnswer();
    const held = vi.spyOn(ipc, "pairFromScan").mockImplementation(async (...args) => { await pending; return pair(...args); });
    try {
      root.querySelector<HTMLTextAreaElement>(".paste__payload")!.value = "hmux-pair:1?online";
      pick(root, ".paste__submit").click();
      await vi.waitFor(() => expect(held).toHaveBeenCalledOnce());
      tapGroup();
      resume();
      await settle();
      expect(invocations.map((entry) => entry.command)).toContain("pair_from_scan");
      expect(root.querySelector(".work-search")).not.toBeNull();
      expect(root.querySelector(".pair__result")).toBeNull();
    } finally {
      held.mockRestore();
    }
  });

  it("dismisses the computer sheet on a group tap", async () => {
    hubRows = [hubRow()];
    const root = await launch();
    pick(root, ".work-foot__computers").click();
    await settle();
    expect(root.querySelector(".sheet--computers")).not.toBeNull();
    tapGroup();
    await settle();
    expect(root.querySelector(".sheet--computers")).toBeNull();
    expect(root.querySelector(".work-search")).not.toBeNull();
  });

  it("stops pairing on a group tap and ignores a late camera result", async () => {
    let finish!: (result: { content: string }) => void;
    camera.checkPermissions.mockResolvedValueOnce("granted");
    camera.scan.mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
    hubRows = [hubRow()];
    const root = await launch();
    pick(root, ".work-foot__computers").click();
    await settle();
    pick(root, ".computers-sheet__row").click();
    await vi.waitFor(() => expect(finish).toBeDefined());
    const cancels = camera.cancel.mock.calls.length;
    tapGroup();
    await settle();
    finish({ content: "dure-hub:late" });
    await settle();
    expect(camera.cancel).toHaveBeenCalledTimes(cancels + 1);
    expect(invocations.map((entry) => entry.command)).not.toContain("pairing_flow_for");
    expect(root.querySelector(".work-search")).not.toBeNull();
  });

  it("opens Work when a group tap launched the app", async () => {
    hubRows = [hubRow()];
    launchTap = { hub: HUB_ID, sessionId: "hub-live", openWork: true };
    const root = await launch();
    expect(root.querySelector(".work-search")).not.toBeNull();
    expect(invocations.map((entry) => entry.command)).not.toContain("attach_hub_session");
    expect(root.textContent).not.toContain(t("notifications.push.open.unavailable"));
  });

  it("returns to Work on a group tap, even from a terminal or after the agent leaves", async () => {
    hubRows = [hubRow()];
    const root = await launch();
    const tap = (sessionId: string, openWork?: boolean) =>
      pushActivationChannel?.onmessage?.({ hub: HUB_ID, sessionId, openWork });
    tap("hub-live");
    await settle();
    expect(root.querySelector(".terminal")).not.toBeNull();
    tap("hub-live", true);
    await settle();
    expect(root.querySelector(".terminal")).toBeNull();
    pick(root, ".work-search").click();
    await settle();
    expect(root.querySelector(".work-search__input")).not.toBeNull();
    tap("gone", true);
    await settle();
    expect(root.querySelector(".work-search__input")).toBeNull();
    expect(root.querySelector(".work-search")).not.toBeNull();
    expect(root.textContent).not.toContain(t("notifications.push.open.unavailable"));
    expect(invocations.filter((entry) => entry.command === "attach_hub_session")).toHaveLength(1);
  });

  it("stays home with the reason when no paired computer lists the tapped alert's agent", async () => {
    hubRows = [hubRow()];
    const root = await launch();
    const reads = invocations.filter((entry) => entry.command === "hub_open").length;

    // An exited session is listed but cannot be opened; an unknown one is not
    // listed; and the live one is listed by this computer, not the alert's.
    for (const [hub, sessionId] of [[HUB_ID, "hub-done"], [HUB_ID, "gone"], ["SHA256:another-computer", "hub-live"]] as const) {
      pushActivationChannel?.onmessage?.({ hub, sessionId });
      await settle();
    }

    // Each tap read the list once more before giving up.
    expect(invocations.filter((entry) => entry.command === "hub_open").length).toBe(reads + 3);
    expect(invocations.map((entry) => entry.command)).not.toContain("attach_hub_session");
    expect(root.querySelector(".terminal")).toBeNull();
    expect(root.textContent).toContain(t("notifications.push.open.unavailable"));
  });

  /** #562: a chat-owned agent has no terminal; its row opens its chat only. */
  it("opens a chat-owned agent on its chat without attaching a terminal", async () => {
    hubRows = [hubRow()];
    hubCatalogSessions = [{
      ...remoteSession(),
      session_id: "agent-chat-1",
      session_name: "Chat agent",
      workspace_id: "",
      session_class: "chat_owned",
      provider_id: "claude",
      launch_program: null,
      box_id: "this-laptop",
      box_label: "맥북",
      agent_chat: true,
    }];
    const root = await launch();
    [...root.querySelectorAll<HTMLButtonElement>(".work-row__open")]
      .find((row) => row.textContent?.includes("Chat agent"))?.click();
    await settle();

    await vi.waitFor(() => expect(root.textContent).toContain("The build passes."));
    expect(root.querySelector(".agent-chat-screen")).not.toBeNull();
    expect(root.querySelector(".session__views")).toBeNull();
    expect(root.querySelector(".terminal")).toBeNull();
    const asked = invocations.find((entry) => entry.command === "hub_agent_chat_timeline");
    expect(asked?.args).toMatchObject({
      id: HUB_ID,
      input: { boxId: "this-laptop", agentId: "agent-chat-1", personViews: true },
    });
    expect(invocations.map((entry) => entry.command)).not.toContain("attach_hub_session");
  });

  it("sends personViews false for Home's waiting Chat read and true once opened (#5012)", async () => {
    hubRows = [hubRow()];
    hubCatalogSessions = [{
      ...remoteSession(),
      session_id: "agent-chat-wait",
      session_name: "Waiting chat",
      workspace_id: "",
      session_class: "chat_owned",
      provider_id: "claude",
      launch_program: null,
      box_id: "this-laptop",
      box_label: "Laptop",
      agent_chat: true,
      presentation: { displayState: "blocked", kind: "agent", provider: "claude" },
    }];
    const root = await launch();
    await vi.waitFor(() =>
      expect(invocations.some((entry) => entry.command === "hub_agent_chat_timeline")).toBe(true),
    );
    const homeReads = invocations.filter((entry) => entry.command === "hub_agent_chat_timeline");
    expect(homeReads.every((entry) => (entry.args.input as { personViews?: boolean }).personViews === false)).toBe(true);

    const beforeOpen = invocations.length;
    [...root.querySelectorAll<HTMLButtonElement>("button")]
      .find((button) => button.textContent?.trim() === t("home.needsYou.open"))?.click();
    await settle();
    await vi.waitFor(() =>
      expect(invocations.slice(beforeOpen).some((entry) => entry.command === "hub_agent_chat_timeline")).toBe(true),
    );
    const openRead = invocations.slice(beforeOpen).find((entry) => entry.command === "hub_agent_chat_timeline");
    expect(openRead?.args).toMatchObject({
      id: HUB_ID,
      input: { boxId: "this-laptop", agentId: "agent-chat-wait", personViews: true },
    });
  });

  it("sends personViews false on terminal Chat transcript reads when hidden or switched to Terminal (#5012)", async () => {
    const root = await openConversation();
    // Hidden page: returning to Chat while backgrounded must not count as seen.
    pick(root, '.session__view[data-view="terminal"]').click();
    await settle();
    const visibility = vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
    try {
      const beforeHidden = invocations.length;
      pick(root, '.session__view[data-view="chat"]').click();
      await settle();
      await vi.waitFor(() =>
        expect(invocations.slice(beforeHidden).some((entry) => entry.command === "hub_conversation_transcript")).toBe(true),
      );
      const hiddenRead = invocations.slice(beforeHidden).find((entry) => entry.command === "hub_conversation_transcript");
      expect(hiddenRead?.args).toMatchObject({
        id: HUB_ID,
        input: { sessionId: "hub-live", personViews: false },
      });
    } finally {
      visibility.mockRestore();
    }
    // Visible again: returning to Chat counts as seen.
    pick(root, '.session__view[data-view="terminal"]').click();
    await settle();
    const beforeVisible = invocations.length;
    pick(root, '.session__view[data-view="chat"]').click();
    await settle();
    await vi.waitFor(() =>
      expect(invocations.slice(beforeVisible).some((entry) => entry.command === "hub_conversation_transcript")).toBe(true),
    );
    const visibleRead = invocations.slice(beforeVisible).find((entry) => entry.command === "hub_conversation_transcript");
    expect(visibleRead?.args).toMatchObject({
      id: HUB_ID,
      input: { sessionId: "hub-live", personViews: true },
    });
  });

  it("shares a result seen in the agent's chat when the next Work refresh first lists its turn", async () => {
    hubRows = [hubRow()];
    const chat = {
      ...remoteSession(), session_id: "build", session_class: "chat_owned", provider_id: "claude",
      workspace_id: "", box_id: "this-laptop", box_label: "Laptop", agent_chat: true, mark_read: true,
    };
    const read = { terminalEpoch: "chat-build", turns: 0, readThrough: 0 };
    hubCatalogSessions = [{ ...chat, presentation: { displayState: "working", read } }];
    const root = await launch();
    pick(root, ".work-row__open").click();
    await vi.waitFor(() => expect(root.textContent).toContain("The build passes."));
    const activityAt = Date.now();
    pick(root, ".list-back").click();
    await settle();
    const marks = () => invocations.filter(({ command }) => command === "hub_mark_agent_read");
    expect(marks()).toHaveLength(0);

    hubCatalogSessions = [{ ...chat, presentation: { displayState: "waiting", activityAt, read: { ...read, turns: 1 } } }];
    await pullDown(root);
    expect(marks().map(({ args }) => args)).toEqual([
      { id: HUB_ID, input: { agentId: "build", terminalEpoch: "chat-build", readThrough: 1 } },
    ]);
  });

  /** #3089: home stands over the agent last open, as a drawer, and keeps it
   * across launches. */
  it("stands home over the agent last open, and its edge opens that agent again", async () => {
    const root = await openConversation();
    expect(JSON.parse(localStorage.getItem("dure.work.lastConversation") ?? "null")).toEqual({
      hubId: HUB_ID,
      sessionId: "hub-live",
    });
    pick(root, ".session__header .icon-tap").click();
    await settle();

    const behind = root.querySelector<HTMLElement>(".workspace--drawer .workspace__behind");
    expect(behind?.inert).toBe(true);
    expect(behind?.textContent).toContain("배선");
    expect(root.querySelector(".work-row--current .work-row__name")?.textContent).toBe("배선");
    const attaches = () => invocations.filter((entry) => entry.command === "attach_hub_session").length;
    const before = attaches();
    pick(root, ".workspace__peek").click();
    await settle();
    expect(root.querySelector(".workspace__behind")).toBeNull();
    expect(attaches()).toBe(before + 1);

    // A new launch stands over it again.
    const again = await launch();
    expect(again.querySelector(".workspace--drawer .workspace__behind")?.textContent).toContain("배선");
  });

  it("starts in the background with an unread agent last open without marking it read, seen, or looked at (#5689)", async () => {
    hubRows = [hubRow()];
    const unreadChat: HubProbeSession = {
      ...remoteSession(),
      session_id: "agent-chat-unread",
      session_name: "Unread chat",
      workspace_id: "",
      session_class: "chat_owned",
      provider_id: "claude",
      launch_program: null,
      box_id: "this-laptop",
      box_label: "Laptop",
      agent_chat: true,
      mark_read: true,
      presentation: {
        displayState: "waiting",
        kind: "agent",
        provider: "claude",
        agentId: "agent-chat-unread",
        activityAt: Date.now() - 5_000,
        read: { terminalEpoch: "chat-unread", turns: 2, readThrough: 0 },
      },
    };
    hubCatalogSessions = [unreadChat];
    localStorage.setItem(
      "dure.work.lastConversation",
      JSON.stringify({ hubId: HUB_ID, sessionId: "agent-chat-unread" }),
    );
    let visibility: DocumentVisibilityState = "hidden";
    const visibilitySpy = vi
      .spyOn(document, "visibilityState", "get")
      .mockImplementation(() => visibility);
    try {
      const root = await launch();
      // Background start must not dial computers, mount the last conversation,
      // mark anything read/seen, or claim personViews on the computer.
      expect(invocations).toHaveLength(0);
      expect(localStorage.getItem("dure.homeSeenResults.v1")).toBeNull();
      expect(root.querySelector(".workspace__behind")).toBeNull();

      // Returning to the foreground loads Home over the unread agent without
      // reading or looking at it until the person opens it.
      visibility = "visible";
      document.dispatchEvent(new Event("visibilitychange"));
      await settle();
      await vi.waitFor(() =>
        expect(root.querySelector(".workspace--drawer .workspace__behind")).not.toBeNull(),
      );
      expect(invocations.filter((entry) => entry.command === "hub_mark_agent_read")).toHaveLength(0);
      expect(invocations.filter((entry) => entry.command === "attach_hub_session")).toHaveLength(0);
      expect(
        invocations
          .filter((entry) => entry.command === "hub_agent_chat_timeline" || entry.command === "hub_conversation_transcript")
          .every((entry) => (entry.args.input as { personViews?: boolean }).personViews === false),
      ).toBe(true);
      expect(localStorage.getItem("dure.homeSeenResults.v1")).toBeNull();

      // Explicitly opening the agent via the peek edge marks it read and viewed.
      pick(root, ".workspace__peek").click();
      await settle();
      await vi.waitFor(() =>
        expect(invocations.some((entry) => entry.command === "hub_mark_agent_read")).toBe(true),
      );
      expect(invocations.find((entry) => entry.command === "hub_mark_agent_read")?.args).toEqual({
        id: HUB_ID,
        input: { agentId: "agent-chat-unread", terminalEpoch: "chat-unread", readThrough: 2 },
      });
      const openRead = invocations
        .filter((entry) => entry.command === "hub_agent_chat_timeline")
        .pop();
      expect(openRead?.args).toMatchObject({
        id: HUB_ID,
        input: { boxId: "this-laptop", agentId: "agent-chat-unread", personViews: true },
      });
    } finally {
      visibilitySpy.mockRestore();
    }
  });

  it("keeps an unread terminal agent unread across a background start and delivers a buffered alert tap once visible (#5689)", async () => {
    hubRows = [hubRow()];
    const unreadTerminal: HubProbeSession = {
      ...remoteSession(),
      session_id: "hub-live",
      session_name: "Unread terminal",
      box_id: "this-laptop",
      box_label: "Laptop",
      conversation: true,
      mark_read: true,
      presentation: {
        displayState: "waiting",
        kind: "agent",
        provider: "claude",
        agentId: "agent-term-unread",
        activityAt: Date.now() - 5_000,
        read: { terminalEpoch: "epoch-term", turns: 3, readThrough: 0 },
      },
    };
    hubCatalogSessions = [unreadTerminal];
    localStorage.setItem(
      "dure.work.lastConversation",
      JSON.stringify({ hubId: HUB_ID, sessionId: "hub-live" }),
    );
    let visibility: DocumentVisibilityState = "hidden";
    const visibilitySpy = vi
      .spyOn(document, "visibilityState", "get")
      .mockImplementation(() => visibility);
    try {
      const root = await launch();
      expect(invocations).toHaveLength(0);
      expect(localStorage.getItem("dure.homeSeenResults.v1")).toBeNull();
      expect(root.querySelector(".workspace__behind")).toBeNull();

      // Bringing the app to the foreground without a tap leaves the terminal unread and unattached.
      visibility = "visible";
      document.dispatchEvent(new Event("visibilitychange"));
      await settle();
      await vi.waitFor(() =>
        expect(root.querySelector(".workspace--drawer .workspace__behind")).not.toBeNull(),
      );
      expect(invocations.filter((entry) => entry.command === "attach_hub_session")).toHaveLength(0);
      expect(invocations.filter((entry) => entry.command === "hub_conversation_transcript")).toHaveLength(0);
      expect(invocations.filter((entry) => entry.command === "hub_mark_agent_read")).toHaveLength(0);
      expect(localStorage.getItem("dure.homeSeenResults.v1")).toBeNull();

      // Re-launching hidden with a buffered launch alert tap waits until visible, then opens it.
      invocations.length = 0;
      launchTap = { hub: HUB_ID, sessionId: "hub-live" };
      visibility = "hidden";
      const tapRoot = await launch();
      expect(invocations).toHaveLength(0);

      visibility = "visible";
      document.dispatchEvent(new Event("visibilitychange"));
      await settle();
      await vi.waitFor(() =>
        expect(invocations.some((entry) => entry.command === "attach_hub_session")).toBe(true),
      );
      expect(tapRoot.querySelector(".workspace--detail")).not.toBeNull();
    } finally {
      launchTap = undefined;
      visibilitySpy.mockRestore();
    }
  });

  it.each(["Back", "New"])("retains the failed terminal's context for %s", async (action) => {
    hubRows = [hubRow()];
    const session = { ...remoteSession(), box_id: "this-laptop", box_label: "Computer" };
    hubCatalogSessions = [
      { ...session, session_id: "hub-live", presentation: { kind: "agent", projectId: "demo-project", projectName: "Website" } },
      { ...session, session_id: "hub-asks", presentation: { kind: "agent", displayState: "error", activityAt: Date.now() } },
    ];
    hubFailures = [{ code: "hub_attach_failed", message: "verify" }];
    const root = await launch();
    pick(root, '.work-row__open[data-session-id="hub-live"]').click();
    await settle();
    expect(pick(root, ".session .banner").textContent).toContain(t("terminal.attach.verify"));
    if (action === "Back") {
      expect(pick(root, ".session__back").getAttribute("aria-label")).toBe(t("work.back.waiting", { n: 1 }));
    } else {
      pick(root, ".work-foot__add").click();
      await settle();
      expect(pick(root, ".new-agent__to").textContent).toBe(t("new.to", { place: "Website" }));
    }
  });

  function sessionSwipe(root: HTMLElement) {
    return (selector: string, from: number, to: number, claimed: boolean) => {
      const target = pick(root, selector);
      for (const [type, x, at] of [["touchstart", from, 0], ["touchmove", to, 200], ["touchend", to, 220]] as const) {
        const event = new Event(type, { bubbles: true, cancelable: true });
        Object.defineProperties(event, {
          touches: { value: type === "touchend" ? [] : [{ clientX: x, clientY: 300 }] }, timeStamp: { value: at },
        });
        target.dispatchEvent(event);
        if (type === "touchmove") expect(event.defaultPrevented).toBe(claimed);
      }
    };
  }

  it.each(["chat", "terminal"])("holds Work open through a pending detach and redraw on the %s tab", async (tab) => {
    const root = await openConversation();
    if (tab === "terminal") pick(root, '.session__view[data-view="terminal"]').click();
    const view = pick(root, ".view");
    view.dispatchEvent(new Event("animationend"));
    holdNextDetach = true;
    const surface = tab === "chat" ? ".chat__row" : ".session__stage";
    const swipe = sessionSwipe(root);
    swipe(surface, 20, 190, true);
    await settle();
    expect(releaseHeldDetach).toBeDefined();
    const held = () => {
      const workspace = pick(root, ".workspace--detail.workspace--sliding");
      expect(workspace.style.getPropertyValue("--work-progress")).toBe("1");
      return workspace;
    };
    const first = held();
    const drawn = first.querySelector(".session");
    pick(root, ".list-back").click();
    swipe(surface, 20, 190, false);
    expect(invocations.filter(({ command }) => command === "detach_session")).toHaveLength(1);
    // A terminal read can fail while the phone is still letting go of it.
    pendingTerminalReads.get(activeAttachmentId!)!.reject(new Error("Connection lost"));
    await vi.waitFor(() => expect(held().querySelector(".session")).not.toBe(drawn));
    expect(held()).toBe(first);
    releaseHeldDetach?.();
    await settle();
    expect(root.querySelector(".workspace--drawer .workspace__peek")).not.toBeNull();
    expect(root.querySelector(".workspace--sliding")).toBeNull();
    expect(view.classList.contains("motion-screen")).toBe(false);
  });

  it.each(["success", "superseded"] as const)("shows Connecting during a swiped reattach and prevents a second attach until %s", async (outcome) => {
    const root = await openConversation();
    pick(root, ".list-back").click();
    await settle();
    const view = pick(root, ".view");
    view.dispatchEvent(new Event("animationend"));
    holdNextWritableAttach = true;
    const swipe = sessionSwipe(root);
    swipe(".workspace__peek", 370, 110, true);
    await settle();
    expect(releaseHeldWritableAttach).toBeDefined();
    const attaches = () => invocations.filter(({ command }) => command === "attach_hub_session").length;
    const before = attaches();
    expect(before).toBe(2);
    expect(root.querySelector(".workspace--settling")).toBeNull();
    expect(pick(root, ".session--connecting .agent-chat-screen__machine").textContent).toBe(t("연결 중…"));
    expect(pick(root, ".session--connecting .chat__composer").inert).toBe(true);
    // A second swipe left starts no second attach.
    swipe(".session--connecting", 300, 80, false);
    expect(attaches()).toBe(before);
    releaseHeldWritableAttach?.(outcome);
    await settle();
    expect(root.querySelector(".workspace--sliding")).toBeNull();
    expect(root.querySelector(".session--connecting")).toBeNull();
    expect(pick(root, ".workspace").style.getPropertyValue("--work-progress")).toBe("");
    expect(view.classList.contains("motion-screen")).toBe(false);
    if (outcome === "superseded") {
      pick(root, ".workspace__peek").click();
      await settle();
      expect(attaches()).toBe(before + 1);
    }
    expect(root.querySelector(".workspace--detail .chat__input")).not.toBeNull();
    expect(pick(root, ".workspace--detail .chat__composer").inert).toBe(false);
  });

  it("keeps a second swiped attach connecting after cancelling an earlier one before it settles", async () => {
    const root = await openConversation();
    pick(root, ".list-back").click();
    await settle();
    const swipe = sessionSwipe(root);
    holdNextWritableAttach = true;
    swipe(".workspace__peek", 370, 110, true);
    await settle();
    const releaseFirst = releaseHeldWritableAttach!;
    pick(root, ".session--connecting .list-back").click();
    await settle();
    holdNextWritableAttach = true;
    swipe(".workspace__peek", 370, 110, true);
    await settle();
    const releaseSecond = releaseHeldWritableAttach!;
    releaseFirst("superseded");
    await settle();
    expect(pick(root, ".session--connecting .agent-chat-screen__machine").textContent).toBe(t("연결 중…"));
    releaseSecond("success");
    await settle();
    expect(root.querySelector(".workspace--detail .chat__input")).not.toBeNull();
    expect(pick(root, ".workspace--detail .chat__composer").inert).toBe(false);
  });

  it.each(["back", "swipe"] as const)("returns to Work via %s during a held swiped attach and ignores the late attach", async (way) => {
    const root = await openConversation();
    pick(root, ".list-back").click();
    await settle();
    const view = pick(root, ".view");
    view.dispatchEvent(new Event("animationend"));
    holdNextWritableAttach = true;
    const swipe = sessionSwipe(root);
    swipe(".workspace__peek", 370, 110, true);
    await settle();
    expect(releaseHeldWritableAttach).toBeDefined();
    expect(pick(root, ".session--connecting .agent-chat-screen__machine").textContent).toBe(t("연결 중…"));
    expect(root.querySelector(".workspace--settling")).toBeNull();
    if (way === "back") {
      pick(root, ".session--connecting .list-back").click();
    } else {
      swipe(".session--connecting", 20, 190, true);
    }
    await settle();
    expect(root.querySelector(".workspace--drawer .workspace__peek")).not.toBeNull();
    expect(root.querySelector(".session--connecting")).toBeNull();
    const detachesBefore = invocations.filter(({ command }) => command === "detach_session").length;
    releaseHeldWritableAttach?.("success");
    await settle();
    expect(root.querySelector(".workspace--drawer .workspace__peek")).not.toBeNull();
    expect(root.querySelector(".workspace--detail")).toBeNull();
    expect(invocations.filter(({ command }) => command === "detach_session").length).toBeGreaterThan(detachesBefore);
  });

  it("puts the reason in sight, and no terminal's picture, when a swiped reattach fails", async () => {
    const { ipc } = await import("./ipc");
    const root = await openConversation();
    pick(root, '.session__view[data-view="terminal"]').click();
    const swipe = sessionSwipe(root);
    swipe(".session__stage", 20, 190, true);
    await settle();
    expect(root.querySelector(".workspace__behind .session__terminal")).not.toBeNull();
    vi.spyOn(ipc, "attachHubSession").mockRejectedValue(new Error("this session is gone"));
    swipe(".workspace__peek", 370, 110, true);
    await settle();
    expect(root.querySelector(".session__terminal--picture")).toBeNull();
    expect(root.querySelector(".session--connecting")).toBeNull();
    expect(root.querySelector(".workspace--sliding")).toBeNull();
    expect(pick(root, ".view").textContent).toContain("this session is gone");
  });

  it("lifts the picture when the terminal swiped back to fails before it draws a row", async () => {
    const { ipc } = await import("./ipc");
    hubRows = [hubRow()];
    const root = await launch();
    pick(root, '.work-row__open[data-session-id="hub-live"]').click();
    await settle();
    const swipe = sessionSwipe(root);
    swipe(".session__stage", 20, 190, true);
    await settle();
    let fail!: (reason: Error) => void;
    vi.spyOn(ipc, "nextTerminalRecord").mockImplementation(() => new Promise((_, reject) => { fail = reject; }));
    swipe(".workspace__peek", 370, 110, true);
    await settle();
    // Its stage was drawn twice by now: as it attached, and as opening ended.
    expect(root.querySelector(".workspace--detail .session__terminal--picture")).not.toBeNull();
    fail(new Error("Connection lost"));
    await vi.waitFor(() => expect(root.querySelector(".session__terminal--picture")).toBeNull());
    expect(root.querySelector(".workspace--detail .session__stage")).not.toBeNull();
  });

  it("slides the same session chat back from Work and yields to terminal controls and an open tray", async () => {
    const root = await openConversation();
    const field = root.querySelector<HTMLTextAreaElement>(".chat__input")!;
    field.value = "still writing";
    field.dispatchEvent(new Event("input"));
    const swipe = sessionSwipe(root);
    const view = pick(root, ".view");
    view.dispatchEvent(new Event("animationend"));
    swipe(".chat__row", 20, 190, true);
    await settle();
    expect(view.classList.contains("motion-screen")).toBe(false);
    expect(root.querySelector(".workspace__behind .chat__input")).toBe(field);
    swipe(".workspace__peek", 370, 110, true);
    await settle();
    expect(view.classList.contains("motion-screen")).toBe(false);
    expect(root.querySelector(".workspace--detail .chat__input")).toBe(field);
    expect(field.value).toBe("still writing");
    pick(root, '.session__view[data-view="terminal"]').click();
    swipe(".tray__keys", 20, 190, false);
    pick(root, ".tray__toggle--history").click();
    swipe(".session__stage", 20, 190, false);
    await settle();
    expect(root.querySelector(".tray__panel")).not.toBeNull();
  });

  /** #3089: a conversation's back counts what waits on the list, and a swipe right opens the list. */
  it("counts on its back what waits on the list, and a swipe right opens the list", async () => {
    hubRows = [hubRow()];
    const asking = { ...remoteSession(), session_id: "hub-asks", session_name: "질문", box_id: "this-laptop", box_label: "맥북" };
    hubCatalogSessions = [
      { ...remoteSession(), session_id: "hub-live", session_name: "배선", workspace_id: "agent-ide", provider_id: "claude-code",
        launch_program: null, box_id: "this-laptop", box_label: "맥북", conversation: true },
      { ...asking, presentation: { displayState: "error", kind: "agent", activityAt: Date.now() } },
    ];
    const root = await launch();
    expect(root.querySelectorAll(".work-row--waits")).toHaveLength(1);
    [...root.querySelectorAll<HTMLButtonElement>(".work-row__open")].find((row) => row.textContent?.includes("배선"))?.click();
    await settle();
    await vi.waitFor(() => expect(root.querySelectorAll(".chat__row")).toHaveLength(2));

    const back = pick(root, ".session__header .session__back");
    expect(back.querySelector(".list-back__count")?.textContent).toBe("1");
    expect(back.getAttribute("aria-label")).toBe(t("work.back.waiting", { n: 1 }));

    const swipe = (type: string, x: number, at: number) => {
      const event = new Event(type, { bubbles: true });
      const point = [{ clientX: x, clientY: 300 }];
      Object.defineProperties(event, { touches: { value: type === "touchend" ? [] : point }, changedTouches: { value: point }, timeStamp: { value: at } });
      root.querySelector(".chat__row")?.dispatchEvent(event);
    };
    swipe("touchstart", 20, 0);
    const session = root.querySelector(".session");
    swipe("touchmove", 70, 150);
    // The page starts from rest: the finger's first 10 px only said which way it goes.
    expect(Number(pick(root, ".workspace--detail").style.getPropertyValue("--work-progress")) * window.innerWidth).toBeCloseTo(40);
    expect(root.querySelector(".session")).toBe(session);
    swipe("touchmove", 140, 300);
    swipe("touchend", 140, 300);
    await settle();
    expect(root.querySelector(".workspace--drawer .workspace__behind")?.textContent).toContain("배선");
    pick(root, '.work-row__open[data-session-id="hub-asks"]').click();
    await settle();
    expect(root.querySelector(".session__title")?.textContent).toBe("질문");
  });

  it("shows a new Work approval over a terminal, skips the open agent's other session and opens the waiting row on tap", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    onTestFinished(() => { vi.useRealTimers(); });
    hubRows = [hubRow()];
    const agent = (session_id: string, agentId: string, displayState: "working" | "blocked"): HubProbeSession => ({
      ...remoteSession(), session_id, session_name: agentId, provider_id: "claude", box_id: "this-laptop", box_label: "Laptop",
      presentation: { kind: "agent", agentId, displayState, activityAt: Date.now() },
    });
    hubCatalogSessions = [agent("reading", "atlas", "working"), agent("waiting", "birch", "working")];
    const root = await launch();
    pick(root, '.work-row__open[data-session-id="reading"]').click();
    await settle();
    expect(root.querySelector(".session__title")?.textContent).toBe("atlas");
    const stage = pick(root, ".session__stage");
    hubCatalogSessions = [agent("waiting", "birch", "blocked"), agent("replacement", "atlas", "blocked")];
    await vi.advanceTimersByTimeAsync(10_000);
    await vi.waitFor(() => expect(root.querySelector(".incoming__name")?.textContent).toBe("birch"), { timeout: 4_000 });
    expect(root.querySelector(".session__stage")).toBe(stage);
    expect(root.querySelector(".list-back__count")?.textContent).toBe("2");
    pick(root, ".incoming__open").click();
    await vi.waitFor(() => expect(root.querySelector(".session__title")?.textContent).toBe("birch"));
    expect(root.querySelector(".incoming")).toBeNull();
  });

  it.each(["Chat", "Work conversation", "terminal chat"])("keeps composition in a %s across two changed catalogs and an incoming request", async (kind) => {
    const [{ ipc }, { personalCommands }, { watchCommands }, { QUEUE_CAPABILITY }] = await Promise.all([
      import("./ipc"), import("./personalCommands"), import("./watchCommands"), import("./workQueue"),
    ]);
    hubRows = [hubRow()];
    const talk = kind === "Work conversation";
    const terminal = kind === "terminal chat";
    const reading = { ...remoteSession(), session_id: "atlas", session_name: "Atlas", box_id: "this-laptop", box_label: "Laptop",
      provider_id: "claude", ...(terminal ? { conversation: true } : { session_class: "chat_owned", agent_chat: true }) };
    const other = (displayState: "working" | "blocked"): HubProbeSession => ({
      ...remoteSession(), session_id: "birch", session_name: "Birch", box_id: "this-laptop", box_label: "Laptop", provider_id: "claude",
      presentation: { kind: "agent", agentId: "birch", displayState, activityAt: Date.now() },
    });
    const probe = vi.spyOn(ipc, "hubOpen").mockImplementation(async () => ({
      ...hubProbe(), personal: talk, boxes: [], agent_spawn: { version: 1, capabilities: ["agent_spawn.start.v1", QUEUE_CAPABILITY] },
    }) as never);
    const query = vi.spyOn(personalCommands, "hubPersonalQuery").mockImplementation(async (_hub, query) => ({ result: { answer: query.read === "recent"
      ? { answer: "recent", with: { organizationId: "org", items: [{ conversation: "cnv-atlas", kind: "dm",
        with: [{ principal: "prn-atlas", kind: "agent", agentId: "atlas", name: "Atlas" }],
        newest: { seq: 1, atMs: Date.now(), author: "prn-atlas", text: "Done.", files: 0 }, unread: 0, lastReadSeq: 1 }] } }
      : { answer: "messages", with: { messages: [], more: false } } } }));
    const watch = vi.spyOn(watchCommands, "hubPersonalWatch").mockImplementation(async (_hub, onNotice) => { onNotice("changed"); return () => {}; });
    vi.useFakeTimers({ shouldAdvanceTime: true });
    onTestFinished(() => {
      vi.useRealTimers();
      for (const mock of [probe, query, watch]) mock.mockRestore();
    });
    const opened = talk ? [] : [reading];
    hubCatalogSessions = [...opened, other("working")];
    const root = await launch();
    const atlas = [...root.querySelectorAll<HTMLButtonElement>(".work-row__open")].find((row) => row.textContent?.includes("Atlas"));
    atlas!.click();
    await settle();
    const field = pick<HTMLTextAreaElement>(root, talk ? ".talk .chat__input" : terminal ? ".chat__input" : ".agent-chat .chat__input");
    field.focus();
    field.value = "작성 중인 메모";
    field.dispatchEvent(new Event("input"));
    field.setSelectionRange(3, 5);
    field.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true }));
    const queueReads = () => invocations.filter(({ command }) => command === "hub_agent_spawn_queue_list").length;
    const before = queueReads();
    expect(before).toBeGreaterThan(0);
    probe.mockClear();
    for (const display of ["working", "blocked"] as const) {
      hubCatalogSessions = [...opened, other(display)];
      await vi.advanceTimersByTimeAsync(terminal ? 10_000 : 2_000);
      expect(root.querySelector(".chat__input")).toBe(field);
      expect(document.activeElement).toBe(field);
      expect(field.value).toBe("작성 중인 메모");
      expect([field.selectionStart, field.selectionEnd]).toEqual([3, 5]);
    }
    expect(root.querySelector(".incoming__name")?.textContent).toBe("Birch");
    expect(root.querySelector(".list-back__count")?.textContent).toBe("1");
    if (terminal) expect(queueReads()).toBe(before);
    expect(probe).toHaveBeenCalledTimes(2);
  });

  it("shows a message from another conversation over the one open, and a tap opens that conversation", async () => {
    // Earlier app cases reload modules; spy on the instances this app will use.
    const [{ personalCommands }, { watchCommands }] = await Promise.all([import("./personalCommands"), import("./watchCommands")]);
    hubRows = [hubRow()];
    hubNewOffered = true; // A computer that offers New serves the person's conversations too.
    const talk = (id: string, name: string, seq: number, unread: number, text: string) => ({ conversation: `conversation-${id}`, kind: "dm",
      with: [{ principal: `principal-${id}`, kind: "agent", agentId: id, name }],
      newest: { seq, atMs: Date.now(), author: `principal-${id}`, text, files: 0 }, unread, lastReadSeq: seq - unread });
    let items = [talk("wiring", "wiring", 1, 0, "Done."), talk("atlas", "atlas lead", 1, 0, "Earlier.")];
    const query = vi.spyOn(personalCommands, "hubPersonalQuery").mockImplementation(async (_hub, query) => ({ result: { answer: query.read === "recent"
      ? { answer: "recent", with: { organizationId: "org-1", items } } : { answer: "messages", with: { messages: [], more: false } } } }));
    const notices: ((notice: "changed" | "ended") => void)[] = [];
    const watch = vi.spyOn(watchCommands, "hubPersonalWatch").mockImplementation(async (_hub, onNotice) => {
      notices.push(onNotice as (notice: "changed" | "ended") => void);
      return () => {};
    });
    try {
      const root = await launch();
      // A computer tells a watch it took to read, and again at each change.
      const changed = () => { for (const notice of notices) notice("changed"); };
      await vi.waitFor(() => expect(notices).not.toHaveLength(0));
      changed();
      await vi.waitFor(() => expect(root.textContent).toContain("atlas lead"));
      [...root.querySelectorAll<HTMLButtonElement>(".work-row__open")].find((row) => row.textContent?.includes("wiring"))?.click();
      await settle();
      expect(root.querySelector(".session__title")?.textContent).toBe("wiring");
      expect(root.querySelector(".incoming")).toBeNull();

      items = [items[0]!, talk("atlas", "atlas lead", 2, 1, "Should the importer skip rows without a date?")];
      changed();
      await vi.waitFor(() => expect(root.querySelector(".session > .session__header + .incoming")?.textContent).toContain("atlas lead"));
      expect(root.querySelector(".incoming__words")?.textContent).toBe("Should the importer skip rows without a date?");
      pick(root, ".incoming__open").click();
      await settle();
      expect(root.querySelector(".session__title")?.textContent).toBe("atlas lead");
      expect(root.querySelector(".incoming")).toBeNull();
    } finally {
      disposeApp?.(); disposeApp = undefined;
      for (const mock of [query, watch]) mock.mockRestore();
    }
  });

  it("says in the open conversation that its agent's turn failed, and keeps the keyboard in the box (#4290)", async () => {
    const [{ ipc }, { personalCommands }, { watchCommands }] = await Promise.all([
      import("./ipc"), import("./personalCommands"), import("./watchCommands"),
    ]);
    hubRows = [hubRow()];
    let displayState = "working";
    const probe = vi.spyOn(ipc, "hubOpen").mockImplementation(async (id) => ({
      ...hubProbe(), id, personal: true, boxes: [], sessions: [{
        ...remoteSession(), session_id: "wiring", session_name: "wiring", box_id: "this-laptop", box_label: "Laptop", provider_id: "codex",
        session_class: "chat_owned", lifecycle: "ready", ready: true, agent_chat: true,
        presentation: { displayState, kind: "agent", agentId: "wiring", activityAt: displayState === "working" ? 1 : 2 },
      }],
    }) as never);
    const read = vi.spyOn(ipc, "hubAgentChatTimeline").mockResolvedValue({ outcome: "timeline", timeline: { provider_id: "codex",
      items: [{ kind: "status", state: "turn_failed", reason: "authentication_failed", sequence: 7 }], older: null, history_complete: true,
      latest: 7, turn: null, live_text: null, pending: [], queued: [], latest_failure: { sequence: 7 } } } as never);
    const query = vi.spyOn(personalCommands, "hubPersonalQuery").mockImplementation(async (_hub, query) => ({ result: { answer: query.read === "recent"
      ? { answer: "recent", with: { organizationId: "org-1", items: [{ conversation: "cnv-wiring", kind: "dm",
        with: [{ principal: "prn-wiring", kind: "agent", agentId: "wiring", name: "wiring" }],
        newest: { seq: 1, atMs: Date.now(), author: "prn-wiring", text: "Done.", files: 0 }, unread: 0, lastReadSeq: 1 }] } }
      : { answer: "messages", with: { messages: [], more: false } } } }));
    const watch = vi.spyOn(watchCommands, "hubPersonalWatch").mockImplementation(async (_hub, onNotice) => { onNotice("changed"); return () => {}; });
    try {
      const root = await launch();
      await vi.waitFor(() => expect(root.querySelector(".work-row__open")?.textContent).toContain("wiring"));
      pick(root, ".work-row__open").click();
      await settle();
      const input = root.querySelector<HTMLTextAreaElement>(".talk .chat__input")!;
      input.focus();
      expect(root.querySelector(".talk__asks .talk-ask")).toBeNull();
      expect(read).not.toHaveBeenCalled();

      displayState = "error";
      await vi.waitFor(() => expect(root.querySelector(".talk__asks")?.textContent).toContain(t("talk.openChat")), { timeout: 6_000 });
      expect(document.activeElement).toBe(input);

      // A new turn runs: the card goes, with the conversation still open.
      displayState = "working";
      await vi.waitFor(() => expect(root.querySelector(".talk__asks")?.textContent).toBe(""), { timeout: 6_000 });
      expect(document.activeElement).toBe(input);
    } finally {
      disposeApp?.(); disposeApp = undefined;
      for (const mock of [probe, read, query, watch]) mock.mockRestore();
    }
  }, 20_000);

  it("says in an agent's open chat when the limit that stopped it resets, and keeps the keyboard in the box (#4588)", async () => {
    const { ipc } = await import("./ipc");
    hubRows = [hubRow()];
    let presentation: object = { displayState: "working" };
    let failed = false;
    const probe = vi.spyOn(ipc, "hubOpen").mockImplementation(async (id) => ({
      ...hubProbe(), id, boxes: [], sessions: [{
        ...remoteSession(), session_id: "wiring", session_name: "wiring", box_id: "this-laptop", box_label: "Laptop", provider_id: "claude",
        session_class: "chat_owned", lifecycle: "ready", ready: true, agent_chat: true, chat_watch: true,
        presentation: { kind: "agent", agentId: "wiring", ...presentation },
      }],
    }) as never);
    const read = vi.spyOn(ipc, "hubAgentChatTimeline").mockImplementation(async () => ({ outcome: "timeline", timeline: { provider_id: "claude",
      items: failed ? [{ kind: "status", state: "turn_failed", reason: "usage_limit", sequence: 7 }] : [], older: null, history_complete: true,
      latest: 7, turn: failed ? null : { turn_id: "turn" }, live_text: null, pending: [], queued: [], latest_failure: failed ? { sequence: 7 } : null } }) as never);
    let changed = () => {};
    const watch = vi.spyOn(ipc, "hubAgentChatWatch").mockImplementation(async (_hub, _target, onNotice) => {
      changed = () => onNotice("changed");
      return () => {};
    });
    try {
      const root = await launch();
      await vi.waitFor(() => expect(root.querySelector(".work-row__open")?.textContent).toContain("wiring"));
      pick(root, ".work-row__open").click();
      await vi.waitFor(() => expect(watch).toHaveBeenCalled());
      const input = root.querySelector<HTMLTextAreaElement>(".agent-chat .chat__input")!;
      input.focus();
      const row = () => root.querySelector(".agent-chat__failure")?.textContent;

      failed = true;
      presentation = { displayState: "error" };
      changed();
      await vi.waitFor(() => expect(row()).toBe(t("agents.chat.turnFailure.usageLimit")));
      const limitResetsAtMs = Date.now() + 3_600_000;
      presentation = { displayState: "error", limitResetsAtMs };
      await vi.waitFor(() => expect(row()).toContain(t("agents.chat.turnFailure.resets", { time: "" }).trim()), { timeout: 6_000 });
      expect(document.activeElement).toBe(input);

      // It moved to another account: the failure stays its last turn.
      presentation = { displayState: "error" };
      await vi.waitFor(() => expect(row()).toBe(t("agents.chat.turnFailure.usageLimit")), { timeout: 6_000 });
      expect(document.activeElement).toBe(input);
    } finally {
      disposeApp?.(); disposeApp = undefined;
      for (const mock of [probe, read, watch]) mock.mockRestore();
    }
  }, 20_000);

  describe("a message the terminal has not taken (#4125)", () => {
    afterEach(() => vi.restoreAllMocks());

    async function waitingTalk(boxId = "this-laptop", kind = "waiting", hub = HUB_ID) {
      const [{ ipc }, { personalCommands }, { watchCommands }, { placeId }] = await Promise.all([
        import("./ipc"), import("./personalCommands"), import("./watchCommands"), import("./personalPlaces"),
      ]);
      hubRows = [hubRow()];
      if (hub !== HUB_ID) hubRows.push({ ...hubRow(), id: hub, box_label: "Studio" });
      const place = placeId(hub, boxId);
      // The same agent ID on the other box must never get the tap.
      vi.spyOn(ipc, "hubOpen").mockImplementation(async (id) => ({
        ...hubProbe(), id, personal: true, agent_spawn: undefined,
        boxes: [{ box_id: "build", user: "dev", host_key_fingerprints: ["build-key"] }],
        sessions: ["this-laptop", "build"].map((box) => ({
          ...remoteSession(), session_id: id === HUB_ID ? `terminal-${box}` : `studio-${box}`, provider_id: "claude", box_id: box, box_label: box,
          conversation: kind !== "header", agent_chat: kind === "Chat",
          presentation: { kind: "agent", displayState: kind === "blocked" || kind === "input" ? kind : "waiting", agentId: "login" },
        })),
      }));
      const item = {
        conversation: "cnv", kind: "dm", with: [{ principal: "agent", kind: "agent", agentId: "login", name: "Login" }],
        newest: { seq: 1, atMs: Date.now(), author: "me", text: "Fix the tests", files: 0 }, unread: 0, lastReadSeq: 1,
      };
      const message = { id: "msg", conversation: "cnv", seq: 1, createdAtMs: item.newest.atMs, author: "me",
        body: item.newest.text, ...(kind === "taken" ? {} : { notDelivered: [{ agent: "agent", limit: "delivery.waiting" }] }) };
      let away = false;
      let changed: () => void;
      vi.spyOn(personalCommands, "hubPersonalQuery").mockImplementation(async (id, query) => {
        if (away && query.read === "recent") return { failed: "unavailable" };
        return { result: { answer: query.read === "recent"
          ? { answer: "recent", with: { organizationId: "org", items: id === place ? [item] : [] } }
          : { answer: "messages", with: { messages: [message], more: false, receipts: [{ seq: 1, status: "sent" }] } } } };
      });
      vi.spyOn(watchCommands, "hubPersonalWatch").mockImplementation(async (id, notify) => {
        if (id === place) changed = () => notify("changed");
        queueMicrotask(() => notify("changed"));
        return () => {};
      });
      if (kind === "blocked") {
        const { recentKey } = await import("@/lib/team/recentConversations");
        localStorage.setItem("dure.work.lastConversation", JSON.stringify({ talk: recentKey(place, item.conversation) }));
      }
      const root = await launch();
      const row = () => kind === "blocked" ? root.querySelector<HTMLButtonElement>(".workspace__peek") ?? undefined
        : [...root.querySelectorAll<HTMLButtonElement>(".work-row__open")].find((each) => each.textContent?.includes(item.newest.text));
      await vi.waitFor(() => expect(row()).toBeDefined());
      row()!.click();
      await vi.waitFor(() => expect(root.querySelector(".talk .chat__meta")?.textContent).toContain(
        kind === "taken" ? t("talk.receipt.saved") : t("talk.delivery.other", { agent: "Login" })));
      return { root, disconnect: () => { away = true; changed(); } };
    }

    it.each(["blocked", "input", "header"])("returns from the terminal opened by the conversation's %s action", async (kind) => {
      const { root } = await waitingTalk("this-laptop", kind);
      const talk = root.querySelector(".talk")!;
      const action = pick(root, kind === "header" ? `[aria-label="${t("talk.work")}"]` : ".talk__asks .needs-you__action--primary");
      if (kind !== "header") expect(action.textContent).toBe(t("chat.openTerminal"));
      action.click();
      await settle();
      expect(root.querySelector(".terminal")).not.toBeNull();
      // Back returns to the conversation, not the Work list, so wide-window CSS keeps it visible.
      const back = pick(root, ".session__header .session__back");
      expect(back.classList.contains("list-back")).toBe(false);
      back.click();
      await settle();
      expect(root.querySelector(".workspace--drawer")).toBeNull();
      expect(root.querySelector(".talk")).toBe(talk);
    });

    it("finds the agent's new session on the next tap after its old one could not be opened", async () => {
      const { ipc } = await import("./ipc");
      const { root } = await waitingTalk("this-laptop", "taken");
      const listed = vi.mocked(ipc.hubOpen).getMockImplementation()!;
      vi.spyOn(ipc, "hubOpen").mockImplementation(async (id) => {
        const probe = await listed(id);
        return { ...probe, sessions: probe.sessions.map((session) => ({ ...session, session_id: `new-${session.session_id}` })) };
      });
      const attach = ipc.attachHubSession;
      const tried: string[] = [];
      vi.spyOn(ipc, "attachHubSession").mockImplementation(async (id, box, session, writable) => {
        tried.push(session.session_id);
        if (!session.session_id.startsWith("new-")) throw new Error("this session is gone");
        return attach(id, box, session, writable);
      });
      const arrow = () => pick(root, `[aria-label="${t("talk.work")}"]`);
      arrow().click();
      await settle();
      expect(root.querySelector(".talk")).not.toBeNull();
      expect(new Set(tried)).toEqual(new Set(["terminal-this-laptop"]));
      arrow().click();
      await settle();
      expect(tried.pop()).toBe("new-terminal-this-laptop");
      expect(root.querySelector('.session__view[data-view="terminal"]')).not.toBeNull();
    });

    it("keeps the header's Chat destination returning to Work", async () => {
      const { root } = await waitingTalk("this-laptop", "Chat");
      pick(root, `[aria-label="${t("talk.work")}"]`).click();
      await settle();
      expect(root.querySelector(".agent-chat")).not.toBeNull();
      pick(root, ".session__header .list-back").click();
      await settle();
      expect(root.querySelector(".workspace--drawer .work-row__open")).not.toBeNull();
      expect(invocations.map(({ command }) => command)).not.toContain("attach_hub_session");
    });

    it("selects the second paired computer even with the same agent ID", async () => {
      const { root } = await waitingTalk("this-laptop", "waiting", "SHA256:studio");
      pick(root, ".talk .chat__meta .talk__terminal").click();
      await settle();
      expect(invocations.filter(({ command }) => command === "attach_hub_session").map(({ args }) => args))
        .toEqual([expect.objectContaining({ hubId: "SHA256:studio", session: expect.objectContaining({ session_id: "studio-this-laptop" }) })]);
    });

    it("keeps the conversation and reading position behind a failed terminal", async () => {
      const { root } = await waitingTalk();
      const talk = pick(root, ".talk");
      const scroll = pick(root, ".talk .chat__scroll");
      Object.defineProperty(scroll, "scrollHeight", { value: 900 });
      scroll.scrollTop = 120;
      scroll.dispatchEvent(new Event("scroll"));
      hubFailures = [{ code: "hub_attach_failed", message: "unreachable" }];
      pick(root, ".talk .chat__meta .needs-you__action--primary").click();
      await settle();
      expect(pick(root, ".session .banner").textContent).toContain(t("terminal.attach.unreachable"));
      const back = pick(root, ".session__back");
      expect(back.classList.contains("list-back")).toBe(false);
      back.click();
      await settle();
      expect(root.querySelector(".talk")).toBe(talk);
      expect(pick(root, ".talk .chat__scroll").scrollTop).toBe(120);
    });

    it.each(["this-laptop", "build"])("opens the terminal on %s and comes back to the draft and reading position", async (boxId) => {
      const { root, disconnect } = await waitingTalk(boxId);
      const field = root.querySelector<HTMLTextAreaElement>(".talk textarea")!;
      field.value = "Still writing";
      field.dispatchEvent(new Event("input"));
      const scroll = root.querySelector<HTMLElement>(".talk .chat__scroll")!;
      Object.defineProperty(scroll, "scrollHeight", { value: 900 });
      scroll.scrollTop = 120;
      scroll.dispatchEvent(new Event("scroll"));
      const button = pick(root, ".talk .chat__meta .needs-you__action--primary");
      expect(button.textContent).toBe(t("chat.openTerminal"));
      button.click();
      await settle();
      expect(invocations.filter(({ command }) => command === "attach_hub_session").map(({ args }) => args)).toEqual([
        expect.objectContaining({ hubId: HUB_ID, boxId, session: expect.objectContaining({ session_id: `terminal-${boxId}` }) }),
      ]);
      expect(pick(root, '.session__view[data-view="terminal"]').getAttribute("aria-selected")).toBe("true");
      pick(root, ".session__header .session__back").click();
      await settle();
      expect(root.querySelector<HTMLTextAreaElement>(".talk textarea")?.value).toBe("Still writing");
      expect(root.querySelector(".talk .chat__scroll")?.scrollTop).toBe(120);
      // The computer may still list a session after the place stopped answering.
      expect(root.querySelector(".talk .chat__meta .talk__terminal")).not.toBeNull();
      disconnect();
      await vi.waitFor(() => expect(root.querySelector(".talk .chat__meta .talk__terminal")).toBeNull());
    });
  });

  describe("writing to a resting agent (#4179)", () => {
    const other = "SHA256:studio";
    const opened = { result: { conversation: "cnv-menu", principal: "prn-menu" } };
    const write = (root: HTMLElement) => pick(root, ".chat__closed button");

    async function listed({ transcript = true, personal = true, agentId = "agent-menu", chat = false, rests = true,
      two = false, host = false, inferred = false, old = "" } = {}) {
      const [{ ipc }, { personalCommands }, { watchCommands }] = await Promise.all([
        import("./ipc"), import("./personalCommands"), import("./watchCommands"),
      ]);
      hubRows = [hubRow()];
      if (two) hubRows.push({ ...hubRow(), id: other, box_label: "Studio" });
      const account = { user: "dev", host_key_fingerprints: ["build-key"] };
      const build = { ...hubRow(), id: other, box_label: "Build", account };
      if (host) hubRows.push(build);
      // Only the second computer knows whose account the first one's session is on.
      const namedBy = inferred ? "SHA256:mac" : HUB_ID;
      if (inferred) hubRows.push({ ...hubRow(), id: namedBy });
      if (old) {
        const live = { ...hubRow(), account };
        const away = { ...live, id: old };
        hubRows = [away, live];
      }
      const probe = vi.spyOn(ipc, "hubOpen").mockImplementation(async (id) => id === old ? Promise.reject(new Error("offline")) : ({
        ...hubProbe(), id, personal, agent_spawn: undefined,
        boxes: host && id === namedBy ? [{ ...account, box_id: "build" }] : [],
        sessions: host && id === other ? [] : [{
          ...remoteSession(), session_id: id === other ? "second" : "first", session_name: "Menu",
          box_id: host ? "build" : "this-laptop", box_label: id === other ? "Studio" : "Laptop", provider_id: "claude",
          lifecycle: chat ? "ready" : "exited", ready: chat, agent_chat: chat, last_conversation: transcript,
          presentation: { displayState: "exited", kind: "agent", agentId: agentId || undefined,
            projectName: id === other ? "Studio project" : "Laptop project",
            restingSinceMs: rests ? Date.now() - 50 * 3_600_000 : undefined },
        }],
      }));
      const watch = vi.spyOn(watchCommands, "hubPersonalWatch").mockResolvedValue(() => {});
      // A new or older conversation may be absent from recent.
      const query = vi.spyOn(personalCommands, "hubPersonalQuery").mockImplementation(async (_id, query) => ({
        result: { answer: query.read === "recent"
          ? { answer: "recent", with: { organizationId: "org", items: [] } }
          : { answer: "messages", with: { messages: [], more: false } } },
      }));
      const command = vi.spyOn(personalCommands, "hubPersonalCommand").mockResolvedValue(opened);
      const root = await launch();
      pick(root, ".work-search").click();
      const row = pick(root, two ? '[data-session-id="second"]' : '[data-session-id="first"]');
      return { root, row, command, query, probe, watch };
    }

    afterEach(() => vi.restoreAllMocks());

    it.each(["SHA256:a-old", "SHA256:z-old"])("writes through the answering pairing after replacing %s", async (old) => {
      const { row, command, root } = await listed({ old, transcript: false });
      expect(row.disabled).toBe(false);
      row.click();
      await settle();
      expect(command.mock.calls).toEqual([[HUB_ID, { do: "open", agentId: "agent-menu" }]]);
      expect(root.querySelector(".talk .chat__input:enabled")).not.toBeNull();
    });

    it.each([
      { transcript: true, inferred: false }, { transcript: false, inferred: false },
      { transcript: true, inferred: true }, { transcript: false, inferred: true },
    ])("writes through the paired Host when only computers list the resting session %o", async ({ transcript, inferred }) => {
      const { root, row, command, query, watch } = await listed({ host: true, transcript, inferred });
      row.click();
      if (transcript) write(root).click();
      await settle();
      if (transcript) expect(invocations.find(({ command }) => command === "hub_conversation_transcript")?.args).toMatchObject({ id: HUB_ID });
      expect(command.mock.calls).toEqual([[other, { do: "open", agentId: "agent-menu" }]]);
      expect(query).toHaveBeenCalledWith(other, expect.objectContaining({ read: "timeline", conversation: "cnv-menu" }));
      expect(root.querySelector(".talk .chat__input:enabled")).not.toBeNull();
      expect(watch).toHaveBeenCalledWith(other, expect.any(Function));
      const input = root.querySelector<HTMLTextAreaElement>(".talk .chat__input")!;
      input.value = "Keep the build note";
      input.dispatchEvent(new Event("input"));
      const { keptDraft } = await import("./personalKept");
      expect(keptDraft(localStorage, other, "cnv-menu")?.text).toBe(input.value);
    });

    it("asks a computer again that had no conversation until this one opened (#4199)", async () => {
      const { personalCommands } = await import("./personalCommands");
      const { row, query } = await listed({ transcript: false });
      const reads = () => query.mock.calls.filter(([, asked]) => asked.read === "recent").length;
      const before = reads();
      row.click();
      await settle();
      expect(personalCommands.hubPersonalCommand).toHaveBeenCalledTimes(1);
      expect(reads()).toBe(before + 1);
    });

    it("does not mark old messages New when recent has no read position for this conversation", async () => {
      const { root, row, query } = await listed({ transcript: false });
      query.mockImplementation(async (_id, query) => ({ result: { answer: query.read === "recent"
        ? { answer: "recent", with: { organizationId: "org", items: [] } }
        : { answer: "messages", with: { more: false, messages: [
          { id: "old", conversation: "cnv-menu", seq: 52, author: "prn-menu", body: "Already read", createdAtMs: Date.now() },
        ] } } } }));
      row.click();
      await settle();
      expect(root.textContent).toContain("Already read");
      expect(root.querySelector(".talk__line--new")).toBeNull();
    });

    it("updates the resting action as the computer goes away and returns without reopening the transcript", async () => {
      const { root, row, probe } = await listed();
      vi.useFakeTimers();
      try {
        row.click();
        expect(write(root)).toBeDefined();
        probe.mockRejectedValueOnce({ code: "hub_unreachable", message: "offline" });
        await vi.advanceTimersByTimeAsync(2_100);
        expect(root.querySelector(".chat__closed button")).toBeNull();
        expect(root.textContent).toContain(t("chat.restingWake"));
        await vi.advanceTimersByTimeAsync(2_100);
        expect(write(root).textContent).toBe(t("chat.writeTo", { name: "Menu" }));
        expect(invocations.filter(({ command }) => command === "hub_conversation_transcript")).toHaveLength(1);
      } finally {
        vi.useRealTimers();
      }
    });

    it("keeps the rest time and opens one writable conversation on the selected computer", async () => {
      const { root, row, command, query } = await listed({ two: true });
      const { pending, resume } = holdAnswer();
      command.mockImplementationOnce(async () => { await pending; return opened; });
      row.click();
      await settle();
      expect(root.textContent).toContain("Run the tests");
      expect(root.querySelector(".chat__input")).toBeNull();
      const button = write(root);
      expect(button.textContent).toBe(t("chat.writeTo", { name: "Menu" }));
      expect(root.querySelector(".chat__closed")?.textContent).toContain(t("home.row.restingFor", { time: "2 days" }));
      expect(root.textContent).not.toContain(t("chat.restingWake"));
      button.click();
      button.click();
      expect(button.disabled).toBe(true);
      expect(button.querySelector(".dure-loader")).not.toBeNull();
      expect(command.mock.calls).toEqual([[other, { do: "open", agentId: "agent-menu" }]]);
      resume();
      await settle();
      expect(query).toHaveBeenCalledWith(other, expect.objectContaining({ read: "timeline", conversation: "cnv-menu" }));
      expect(root.querySelector(".agent-chat-screen__machine")?.textContent).toBe("Studio project · Studio");
      expect(root.querySelector(".talk .chat__input:enabled")).not.toBeNull();
      expect(command).toHaveBeenCalledOnce();
    });

    it("opens directly from an enabled row without a transcript and allows retry after refusal", async () => {
      const { root, row, command } = await listed({ transcript: false });
      expect(row.disabled).toBe(false);
      command.mockResolvedValueOnce({ failed: "unavailable" });
      row.click();
      row.click();
      await settle();
      expect(command.mock.calls).toEqual([[HUB_ID, { do: "open", agentId: "agent-menu" }]]);
      expect(root.textContent).toContain(t("agentChat.refused.unavailable"));
      expect(root.textContent).not.toContain(t("chat.restingWake"));
      pick(root, '[data-session-id="first"]').click();
      await settle();
      expect(root.querySelector(".talk .chat__input:enabled")).not.toBeNull();
      expect(invocations.map(({ command }) => command)).not.toContain("hub_conversation_transcript");
      expect(invocations.map(({ command }) => command)).not.toContain("attach_hub_session");
    });

    it.each([{ agentId: "" }, { personal: false }])("keeps the computer hint when opening is unavailable %o", async (options) => {
      const { root, row, command } = await listed(options);
      row.click();
      await settle();
      expect(root.querySelector(".chat__closed")?.textContent).toContain(t("chat.restingWake"));
      expect(root.querySelector(".chat__closed button")).toBeNull();
      expect(command).not.toHaveBeenCalled();
    });

    it.each([{ agentId: "" }, { personal: false }, { rests: false }])("keeps a row with no way to open disabled %o", async (options) => {
      const { row, command } = await listed({ ...options, transcript: false });
      expect(row.disabled).toBe(true);
      row.click();
      expect(command).not.toHaveBeenCalled();
    });

    it("keeps the transcript and offers another try on refusal", async () => {
      const { root, row, command } = await listed();
      command.mockResolvedValueOnce({ failed: "unavailable" });
      row.click();
      write(root).click();
      await settle();
      expect(root.textContent).toContain("Run the tests");
      expect(root.textContent).not.toContain(t("chat.restingWake"));
      expect(root.textContent).toContain(t("agentChat.refused.unavailable"));
      write(root).click();
      await settle();
      expect(command).toHaveBeenCalledTimes(2);
      expect(root.querySelector(".talk .chat__input")).not.toBeNull();
    });

    it("says only that the agent is gone, with nothing left to press, and keeps it so as the list changes", async () => {
      const { root, row, command } = await listed();
      vi.useFakeTimers();
      try {
        command.mockResolvedValueOnce({ failed: "agent_unknown" });
        row.click();
        write(root).click();
        await vi.advanceTimersByTimeAsync(2_100);
        expect(root.textContent).toContain("Run the tests");
        const closed = root.querySelector(".chat__closed");
        expect(closed?.textContent).toBe(t("agentChat.refused.agentNotFound"));
        expect(closed?.querySelector("button")).toBeNull();
        expect(command).toHaveBeenCalledOnce();
      } finally {
        vi.useRealTimers();
      }
    });

    it("stays on Work when the transcript is left behind the drawer before open answers", async () => {
      const { root, row, command } = await listed();
      const { pending, resume } = holdAnswer();
      command.mockImplementationOnce(async () => { await pending; return opened; });
      row.click();
      write(root).click();
      pick(root, ".list-back").click();
      resume();
      await settle();
      expect(root.querySelector(".workspace--drawer")).not.toBeNull();
      expect(root.querySelector(".talk")).toBeNull();
    });

    it("keeps Settings open when a row without a transcript gets a late answer", async () => {
      const { root, row, command } = await listed({ transcript: false });
      const { pending, resume } = holdAnswer();
      command.mockImplementationOnce(async () => { await pending; return opened; });
      row.click();
      expect(command).toHaveBeenCalledOnce();
      pick(root, ".work-search__cancel").click();
      pick(root, ".work-foot__settings").click();
      resume();
      await settle();
      expect(root.querySelector(".settings__row")).not.toBeNull();
      expect(root.querySelector(".talk")).toBeNull();
    });

    it.each([true, false])("preserves the resting Chat box and the ordinary exit line (chat %s)", async (chat) => {
      const { root, row, command } = await listed({ chat, rests: chat });
      row.click();
      await settle();
      if (chat) expect(root.querySelector(".agent-chat .chat__input")).not.toBeNull();
      else expect(root.querySelector(".chat__closed")?.textContent).toBe(t("chat.ended"));
      expect(root.querySelector(".chat__closed button")).toBeNull();
      expect(command).not.toHaveBeenCalled();
    });
  });

  function interrupted(name: string): HubProbeSession & { session_name: string } {
    const session = serverAgentSession();
    return { ...session, box_id: "this-laptop", box_label: "Laptop", session_name: name, session_id: name,
      lifecycle: "exited", ready: false, last_conversation: true, resume_session: true,
      presentation: { agentId: name, displayState: "exited" },
      failure: { code: "provider_exited", terminal_epoch: session.terminal_epoch, occurred_unix_ms: "1700000000000" } };
  }

  async function openEndedRow(root: HTMLElement, name: string) {
    const row = () => [...root.querySelectorAll<HTMLButtonElement>(".work-row__open")]
      .find((item) => item.textContent?.includes(name));
    if (!row()) {
      pick(root, ".work-search").click();
      await settle();
    }
    row()?.click();
    await vi.waitFor(() => expect(root.querySelector(".agent-chat-screen")?.textContent).toContain(name));
  }

  it.each([
    ["resumed", "other agent"], ["removed", "other agent"], ["resumed", "home"], ["removed", "home"],
  ])("a late phone resume (%s) leaves the current screen open: %s", async (outcome, destination) => {
    hubRows = [hubRow()];
    const first = interrupted("Interrupted");
    const other = interrupted("Another agent");
    hubCatalogSessions = [first, other];
    const root = await launch();
    await openEndedRow(root, first.session_name);
    let finish!: (value: unknown) => void;
    resumeAnswer = () => new Promise((resolve) => { finish = resolve; });
    pick(root, ".chat__closed button").click();
    await settle();
    expect(root.querySelector(".chat__closed button")?.getAttribute("aria-busy")).toBe("true");
    if (destination === "home") {
      pick(root, ".agent-chat-screen .session__header button").click();
      await settle();
    } else {
      await openEndedRow(root, other.session_name);
    }
    hubCatalogSessions = [other, { ...serverAgentSession(), box_id: first.box_id, box_label: first.box_label, session_id: "replacement" }];
    finish({ outcome, session_id: "replacement" });
    await settle();
    if (destination === "home") expect(root.querySelector(".workspace--detail")).toBeNull();
    else expect(root.querySelector(".workspace--detail .agent-chat-screen")?.textContent).toContain(other.session_name);
    expect(invocations.some((item) => item.command === "attach_hub_session")).toBe(false);
  });

  it.each([true, false])("a phone resume reads a lagging catalog just once more: arrives %s", async (arrives) => {
    hubRows = [hubRow()];
    const first = interrupted("Interrupted");
    hubCatalogSessions = [first];
    const root = await launch();
    await openEndedRow(root, first.session_name);
    const reads = () => invocations.filter((item) => item.command === "hub_open").length;
    const before = reads();
    resumeAnswer = async () => {
      if (arrives) lateCatalog = () => {
        hubCatalogSessions = [{ ...serverAgentSession(), box_id: first.box_id, box_label: first.box_label, session_id: "replacement" }];
      };
      return { outcome: "resumed", session_id: "replacement" };
    };
    pick(root, ".chat__closed button").click();
    await vi.waitFor(() => expect(reads()).toBe(before + 2));
    await settle();
    if (arrives) {
      expect(invocations.find((item) => item.command === "attach_hub_session")?.args.session).toMatchObject({ session_id: "replacement" });
    } else {
      expect(root.querySelector(".chat__closed")?.textContent).toBe(t("terminal.recovery.resumeFailed") + t("terminal.recovery.resume"));
    }
    expect(reads()).toBe(before + 2);
  });

  it.each([
    ["en", "account_unavailable", "The agent's current account can't be used where it runs. Check it on the computer."],
    ["ko", "account_unavailable", "에이전트가 지금 쓰는 계정을 실행되는 곳에서 쓸 수 없습니다. 컴퓨터에서 확인하세요."],
    ["en", "folder_gone", "The agent's folder is no longer there."],
    ["ko", "folder_gone", "에이전트의 폴더가 더 이상 없습니다."],
    ["en", "future", "That did not work — it is safe to try again."],
    ["ko", "future", "이번엔 안 됐어요 — 다시 시도해도 안전해요."],
  ])("a phone resume explains a failed start in %s for %s and allows a new press", async (language, reason, sentence) => {
    const locale = vi.spyOn(navigator, "language", "get").mockReturnValue(language);
    try {
      hubRows = [hubRow()];
      hubCatalogSessions = [interrupted("Interrupted")];
      const root = await launch();
      await openEndedRow(root, "Interrupted");
      resumeAnswer = async () => ({ outcome: "failed", reason });
      const button = pick(root, ".chat__closed button");
      button.click();
      await settle();
      expect(root.querySelector(".chat__closed")?.textContent).toBe(sentence + t("terminal.recovery.resume"));
      expect(button.disabled).toBe(false);
      const next = reason === "folder_gone" ? "account_unavailable" : "folder_gone";
      resumeAnswer = async () => ({ outcome: "failed", reason: next });
      button.click();
      await settle();
      const message = next === "folder_gone"
        ? t("agents.startFailure.folderGone")
        : t("agents.runtime.keptLogin.check", { check: t("terminal.recovery.checkOnComputer") });
      expect(root.querySelector(".chat__closed")?.textContent).toBe(message + t("terminal.recovery.resume"));
      expect(button.disabled).toBe(false);
      const presses = invocations.filter((item) => item.command === "hub_resume_session");
      expect(presses).toHaveLength(2);
      expect(presses[1].args.input).not.toEqual(presses[0].args.input);
    } finally {
      locale.mockRestore();
    }
  });

  it.each(["resumed", "already_resumed", "removed", "refused", "failed"])("follows a phone resume after a lost answer: %s", async (outcome) => {
    hubRows = [hubRow()];
    const session = { ...serverAgentSession(), box_id: "this-laptop", box_label: "Laptop",
      session_name: "Interrupted", presentation: { agentId: "agent-1", displayState: "exited" as const } };
    hubCatalogSessions = [{ ...session, lifecycle: "exited", ready: false, last_conversation: true, resume_session: true,
      failure: { code: "provider_exited", terminal_epoch: session.terminal_epoch, occurred_unix_ms: "1700000000000" } }];
    const root = await launch();
    pick(root, ".work-search").click();
    await settle();
    [...root.querySelectorAll<HTMLButtonElement>(".work-row__open")].find((row) => row.textContent?.includes("Interrupted"))?.click();
    await settle();
    const button = () => pick(root, ".chat__closed button");
    resumeAnswer = async () => { throw new Error("lost answer"); };
    button().click();
    await settle();
    expect(root.textContent).toContain(t("terminal.recovery.resumeFailed"));
    resumeAnswer = async () => {
      if (outcome === "failed" || outcome === "refused") return { outcome };
      hubCatalogSessions = outcome === "removed" ? [] : [{ ...session, session_id: "replacement", terminal_epoch: "new" }];
      return { outcome, session_id: "replacement" };
    };
    const reads = () => invocations.filter((item) => item.command === "hub_open").length;
    const before = reads();
    button().click();
    if (outcome === "refused") {
      await settle();
      expect(root.querySelector(".chat__closed")?.textContent).toBe(t("terminal.recovery.resumeRefused"));
      expect(root.querySelector(".chat__closed button")).toBeNull();
      expect(reads()).toBe(before + 1);
      return;
    }
    if (outcome === "failed") {
      await settle();
      expect(root.querySelector(".chat__closed")?.textContent).toBe(t("terminal.recovery.resumeFailed") + t("terminal.recovery.resume"));
      expect(button().disabled).toBe(false);
      return;
    }
    await vi.waitFor(() => expect(root.querySelector(".chat__closed")).toBeNull());
    const presses = invocations.filter((item) => item.command === "hub_resume_session").map((item) => item.args);
    expect(presses).toHaveLength(2);
    expect(presses[0]).toEqual(presses[1]);
    expect(presses[0]).toMatchObject({ id: HUB_ID, input: {
      box_id: session.box_id, workspace_id: session.workspace_id, session_id: session.session_id,
      terminal_epoch: session.terminal_epoch, agent_id: "agent-1", action_id: expect.stringMatching(/^press-/),
    } });
    const attached = invocations.filter((item) => item.command === "attach_hub_session");
    if (outcome === "removed") expect(attached).toHaveLength(0);
    else expect(attached.map((item) => item.args.session)).toMatchObject([{ session_id: "replacement" }]);
  });

  /** #844: an ended agent's row opens its last conversation, read only, with nothing to attach. */
  it("opens an ended agent on its last conversation without attaching a terminal", async () => {
    hubRows = [hubRow()];
    hubCatalogSessions = [{
      ...remoteSession(),
      session_name: "Ended agent",
      lifecycle: "exited",
      ready: false,
      box_id: "this-laptop",
      box_label: "맥북",
      presentation: { displayState: "exited" },
      last_conversation: true,
    }];
    hubLayouts = {
      [HUB_ID]: {
        placements: { [remoteSession().session_id]: { desktop: "Workspace", project: "dure", order: 0 } },
        desktop_order: ["Workspace"],
      },
    };
    const root = await launch();
    // An ended agent is found by Search.
    pick(root, ".work-search").click();
    await settle();
    [...root.querySelectorAll<HTMLButtonElement>(".work-row__open")]
      .find((row) => row.textContent?.includes("Ended agent"))?.click();
    await settle();

    await vi.waitFor(() => expect(root.textContent).toContain("Run the tests"));
    expect(root.querySelector(".agent-chat-screen")).not.toBeNull();
    expect(root.querySelector(".chat__closed")?.textContent).toContain(t("chat.ended"));
    expect(root.querySelector(".chat__input")).toBeNull();
    expect(root.querySelector(".terminal")).toBeNull();
    // Search closed as the result opened: the list beside it lists again.
    expect(root.querySelector(".work-search__input")).toBeNull();
    const asked = invocations.find((entry) => entry.command === "hub_conversation_transcript");
    expect(asked?.args).toMatchObject({
      id: HUB_ID,
      input: { boxId: "this-laptop", sessionId: remoteSession().session_id, after: null, personViews: true },
    });
    expect(invocations.map((entry) => entry.command)).not.toContain("attach_hub_session");
  });

  /**
   * 스캔의 결과는 목록이지 문장이 아니다. 배너만 띄우고 페어링 화면에 남으면,
   * 방금 받아 온 목록을 보려고 사용자가 뒤로 나가서 다시 눌러야 한다.
   */
  it("허브 QR 한 번으로 허브와 직접 SSH 세션을 같은 목록에 연다", async () => {
    pushSupported = true;
    notificationPermission = "granted";
    const root = await openPairing();
    const area = root.querySelector("textarea");
    if (!area) throw new Error("no textarea");
    // 스캔 직후의 저장을 흉내낸다: Rust 는 붙은 뒤에 저장하므로, 이 시점의
    // `hub_list` 에는 그 컴퓨터가 들어 있다.
    hubRows = [hubRow()];
    hubLayouts = {};
    censusReports = [
      {
        server_id: "lab",
        server_label: "Loopback lab",
        outcome: { state: "listed", sessions: [remoteSession()] },
      },
    ];
    area.value = "dure-hub:3.eyJib3hfbGFiZWwiOiLrp6Xrtoף";
    pick(root, ".paste__submit").click();
    await settle();

    // The fingerprint is shown first; connecting is what the button does.
    const pushCallsBefore = invocations.filter((call) => call.command === "sync_push_notifications").length;
    pick(root, ".confirm__connect").click();
    await settle();

    expect(invocations.map((entry) => entry.command)).toContain("hub_probe");
    expect(root.textContent ?? "").toContain("배선");
    expect(root.textContent ?? "").toContain("lab");
    const probe = invocations.find((entry) => entry.command === "hub_probe");
    expect(probe?.args.deviceLabel).toBe(t("내 폰"));
    expect(invocations.filter((call) => call.command === "sync_push_notifications")).toHaveLength(pushCallsBefore + 1);
  });

  /**
   * There is no certificate authority on this path, so the whole of trust is
   * one comparison at the desk. If the connection happens before the person
   * has seen the fingerprint, that comparison protects nothing — it is being
   * asked to approve something already done.
   */
  it("붙기 전에 지문을 보여주고, 취소해도 붙지 않는다", async () => {
    const root = await openPairing();
    const area = root.querySelector("textarea");
    if (!area) throw new Error("no textarea");
    area.value = "dure-hub:3.eyJib3hfbGFiZWwiOiLrp6Xrtoף";
    pick(root, ".paste__submit").click();
    await settle();

    expect(root.textContent ?? "").toContain(HUB_ID);
    expect(invocations.map((entry) => entry.command)).not.toContain("hub_probe");

    pick(root, ".confirm__cancel").click();
    await settle();

    // Still not connected, and the pasted code is still there — a fingerprint
    // that did not match is a reason to look again, not to retype.
    expect(invocations.map((entry) => entry.command)).not.toContain("hub_probe");
    expect(root.querySelector<HTMLTextAreaElement>(".paste__payload")?.value).toBe(
      "dure-hub:3.eyJib3hfbGFiZWwiOiLrp6Xrtoף",
    );
  });

  describe.each(["en", "ko"] as const)("offer errors in %s", (language) => {
    const catalog = language === "en" ? en : ko;
    const titles: Record<string, string> = {
      not_an_offer: catalog["pairing.error.offerNotCode"],
      ssh_pairing: catalog["pairing.error.offerUnreadable"],
      newer_version: catalog["pairing.error.offerNewerVersion"],
      malformed: catalog["pairing.error.offerUnreadable"],
      missing_payload: catalog["pairing.error.offerUnreadable"],
      unknown: catalog["pairing.error.offerUnreadable"],
    };

    async function pasteOffer(pasted: string) {
      saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
      const root = await openPairing();
      // Exercise the hub command even for inputs normally routed to SSH.
      if (!pasted.startsWith("dure-hub:")) {
        const { ipc } = await import("./ipc");
        const flow = vi.spyOn(ipc, "pairingFlowFor").mockResolvedValueOnce("hub");
        onTestFinished(() => flow.mockRestore());
      }
      pick<HTMLTextAreaElement>(root, ".paste__payload").value = pasted;
      pick(root, ".paste__submit").click();
      await settle();
      expect(invocations.find((call) => call.command === "hub_preview")?.args.scanned).toBe(pasted);
      return root;
    }

    it("shows only the not-a-code advice when pasting non-code text through the real pairing flow", async () => {
      saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
      pairFromScanError = { code: "pairing_not_a_code", message: "Invalid pairing code" };
      const root = await openPairing();
      pick<HTMLTextAreaElement>(root, ".paste__payload").value = "hello";
      pick(root, ".paste__submit").click();
      await settle();
      expect(invocations.find((call) => call.command === "pairing_flow_for")?.args.scanned).toBe("hello");
      expect(invocations.find((call) => call.command === "pair_from_scan")?.args.scanned).toBe("hello");
      expect(pick(root, ".toast__title").textContent).toBe(catalog["pairing.error.offerNotCode"]);
      expect(root.querySelector(".toast__detail")).toBeNull();
    });

    it.each([
      ...offerErrors,
      { case: "unknown", pasted: "dure-hub:5?o=abc", code: "some_unknown_code" },
    ])("shows only the advice for $case when preview fails", async (entry) => {
      hubPreviewError = { code: entry.code, message: "from Rust" };
      const root = await pasteOffer(entry.pasted);
      expect(pick(root, ".toast__title").textContent).toBe(titles[entry.case]);
      expect(root.querySelector(".toast__detail")).toBeNull();
    });

    it.each(offerErrors)("shows only the advice for $case when connecting fails", async (entry) => {
      hubProbeError = { code: entry.code, message: "from Rust" };
      const root = await pasteOffer(entry.pasted);
      pick(root, ".confirm__connect").click();
      await settle();
      expect(invocations.find((call) => call.command === "hub_probe")?.args.scanned).toBe(entry.pasted);
      expect(pick(root, ".pair-notice").textContent).toBe(titles[entry.case]);
      expect(root.querySelector(".pair-notice__detail")).toBeNull();
    });
  });

  /** Pastes a one-time code, then presses Connect on its confirm screen. */
  async function connectWithOneTimeCode(root: HTMLElement): Promise<void> {
    const area = root.querySelector("textarea");
    if (!area) throw new Error("no textarea");
    area.value = "dure-hub:4?o=abc";
    pick(root, ".paste__submit").click();
    await settle();
    pick(root, ".confirm__connect").click();
    await settle();
  }

  it("says what to do about a one-time code the computer no longer takes", async () => {
    hubProbeError = { code: "hub_offer_spent", message: "spent" };
    const root = await openPairing();

    await connectWithOneTimeCode(root);

    // Under the card: a toast would stand on Connect and Cancel.
    expect(root.querySelector(".toast")).toBeNull();
    const notice = pick(root, ".pair-notice");
    expect([...notice.children].map((line) => line.textContent)).toEqual([
      "This pairing code has expired or was already used. Show a new code on the computer and try again",
      "hub_offer_spent",
    ]);
    expect(pick(root, ".confirm__connect").hasAttribute("disabled")).toBe(false);

    // The next try starts without the last one's reason.
    hubProbeError = undefined;
    pick(root, ".confirm__connect").click();
    expect(root.querySelector(".pair-notice")).toBeNull();
    await settle();
  });

  /**
   * The computer took the phone and only its first session list failed. The
   * code is used up, so this is a pairing that worked: the person goes on to
   * the home screen, and the list is asked for again at once.
   */
  it("goes on with a computer that took the phone even when its first list failed", async () => {
    hubProbeListError = { code: "hub_unreachable", message: "lost" };
    const root = await openPairing();
    hubRows = [hubRow()];
    const opened = () => invocations.filter((entry) => entry.command === "hub_open").length;
    const before = opened();

    await connectWithOneTimeCode(root);

    expect(root.querySelector(".confirm__connect")).toBeNull();
    // A report, not a failure: nothing is left for the person to do.
    expect(root.querySelector(".toast--destructive")).toBeNull();
    expect(root.querySelector(".toast--neutral .toast__title")?.textContent).toBe(
      "맥북 is paired. Dure keeps trying to load its sessions",
    );
    expect(root.querySelector(".toast__detail")?.textContent).toBe("hub_unreachable");
    expect(opened()).toBeGreaterThan(before);
    expect(root.textContent ?? "").toContain("배선");
  });

  it("does not call the list of a computer it just paired empty", async () => {
    hubProbeListError = { code: "hub_unreachable", message: "lost" };
    const root = await openPairing();
    hubRows = [hubRow()];
    hubUnreachable = true;

    await connectWithOneTimeCode(root);

    expect(root.querySelector(".home__empty-title")?.textContent).toBe("Waiting for 맥북");
  });

  it.each([true, false])("updates one visible failure only when the pairing sent a key (%s)", async (sent) => {
    const { ipc } = await import("./ipc");
    const root = await openPairing();
    hubRows = [hubRow()];
    const catalog = { ...hubProbe(), agent_spawn: undefined, sessions: [] };
    const pairing = vi.spyOn(ipc, "hubProbe").mockResolvedValue({ ...catalog, sent_server_key: sent });
    const failed = [{ id: "build", label: "Builder" }];
    const list = vi.spyOn(ipc, "hubOpen").mockImplementation(async () => ({ ...catalog, failed_servers: [...failed] }));
    vi.useFakeTimers({ shouldAdvanceTime: true });
    onTestFinished(() => {
      vi.useRealTimers();
      pairing.mockRestore();
      list.mockRestore();
    });
    await connectWithOneTimeCode(root);
    const toast = root.querySelector(".toast--destructive");
    if (!sent) {
      expect(toast).toBeNull();
      return;
    }
    expect(toast?.textContent).toContain("Builder");
    failed.push({ id: "next", label: "Runner" });
    await vi.advanceTimersByTimeAsync(2_000);
    expect(root.querySelectorAll(".toast--destructive")).toHaveLength(1);
    expect(root.querySelector(".toast--destructive")).toBe(toast);
    expect(toast?.textContent).toContain("2 servers");
    pick(root, ".toast__close").click();
    await vi.advanceTimersByTimeAsync(2_000);
    expect(root.querySelector(".toast--destructive")).toBeNull();
    failed.push({ id: "docs", label: "Docs" });
    const restarted = await launch();
    expect(restarted.querySelector(".toast--destructive")).toBeNull();
  });

  it("waits for Home with a server that failed while an agent was open", async () => {
    const { ipc } = await import("./ipc");
    const root = await openPairing();
    hubRows = [hubRow()];
    hubCatalogSessions = [{
      ...remoteSession(), session_id: "hub-live", session_name: "배선", workspace_id: "agent-ide", provider_id: "claude-code",
      launch_program: null, box_id: "this-laptop", box_label: "맥북", conversation: true,
    }];
    const catalog = { ...hubProbe(), agent_spawn: undefined };
    let failed: { id: string; label: string }[] = [];
    const pairing = vi.spyOn(ipc, "hubProbe").mockResolvedValue({ ...catalog, sent_server_key: true });
    const list = vi.spyOn(ipc, "hubOpen").mockImplementation(async () => ({ ...catalog, failed_servers: [...failed] }));
    vi.useFakeTimers({ shouldAdvanceTime: true });
    onTestFinished(() => {
      vi.useRealTimers();
      pairing.mockRestore();
      list.mockRestore();
    });
    await connectWithOneTimeCode(root);
    const openAgent = async () => {
      pick(root, ".work-row__open").click();
      await settle();
      await vi.waitFor(() => expect(root.querySelector(".chat__row")).not.toBeNull());
    };
    await openAgent();
    failed = [{ id: "build", label: "Builder" }, { id: "next", label: "Runner" }];
    const before = list.mock.calls.length;
    await vi.advanceTimersByTimeAsync(20_000);
    expect(list.mock.calls.length).toBeGreaterThan(before);
    expect(root.querySelector(".toast--destructive")).toBeNull();
    failed = [{ id: "next", label: "Runner" }];
    pick(root, ".list-back").click();
    await settle();
    await vi.advanceTimersByTimeAsync(2_000);
    expect(root.querySelector(".toast--destructive")?.textContent).toContain("Runner");
    await openAgent();
    pick(root, ".list-back").click();
    await settle();
    await vi.advanceTimersByTimeAsync(4_000);
    expect(root.querySelector(".toast--destructive")).toBeNull();
  });

  /** A failed invitation keeps its own error on screen. */
  it("keeps saying that the code's servers were not added", async () => {
    hubProbeServersError = { code: "pairing_unreachable", message: "No servers were added" };
    const root = await openPairing();
    hubRows = [hubRow()];

    await connectWithOneTimeCode(root);

    expect(root.querySelector(".toast--destructive .toast__title")?.textContent).toBe(
      "No servers were added",
    );
  });

  /**
   * Back stays live while a code connects. The answer belongs to the code it
   * was for: not to another computer's confirm screen, and not to a screen the
   * person has since opened.
   */
  it("keeps a late answer off the screens the person moved on to", async () => {
    for (const error of [{ code: "hub_offer_spent", message: "spent" }, undefined]) {
      hubRows = [];
      holdHubProbe = true;
      hubProbeError = error;
      const root = await openPairing();
      hubRows = [hubRow()];
      await connectWithOneTimeCode(root);
      pick(root, ".pair-bar button").click();
      await settle();
      pick(root, ".paste__submit").click();
      await settle();
      const shown = pick(root, ".confirm");

      releaseHubProbe?.();
      await settle();

      expect(root.querySelector(".confirm"), String(error?.code)).not.toBeNull();
      expect(root.querySelector(".pair-notice")).toBeNull();
      expect(shown.querySelector<HTMLButtonElement>(".confirm__connect")?.disabled).toBe(false);
    }
  });

  /** It has to be paired again, so "keeps trying" would never come true. */
  it("does not wait for a computer that can no longer be this one", async () => {
    hubRows = [hubRow()];
    hubUnreachable = true;
    hubOpenError = { code: "hub_not_this_machine", message: "another certificate" };
    const root = await launch();

    expect(root.textContent ?? "").not.toContain("Waiting for");
    expect(root.querySelector(".home__empty-body")?.textContent).toContain(t("연결하지 못했습니다"));
  });

  /**
   * Its list is in a newer format than this phone reads. Only an update of the
   * phone reads it, so Home says that, even before the store lists the update,
   * and neither waits for the computer nor sends the person to pair again. A
   * read that then never reaches the computer changes none of that.
   */
  it("says to update the phone for a computer whose list it can't read", async () => {
    hubRows = [hubRow()];
    hubUnreachable = true;
    hubOpenError = { code: "hub_phone_outdated", message: "newer" };
    appStoreVersion = packageMetadata.version;
    const root = await launch();

    const said = () => {
      expect(root.textContent ?? "").not.toContain("Waiting for");
      expect(root.querySelector(".phone-update__close")).toBeNull();
      expect(root.querySelector(".home__empty-body")?.textContent).not.toContain(t("연결하지 못했습니다"));
      // Its sessions may be running: the empty screen does not say there are none.
      expect(root.querySelector(".home__empty-body")?.textContent).toContain(
        "Sessions appear here once Dure on this phone is updated.",
      );
      expect(root.querySelector(".home__empty")?.textContent).not.toContain("No sessions are running");
      // Its only computer can't show an agent started there either.
      expect(root.querySelector(".home__empty")?.textContent).not.toContain(t("+를 눌러 에이전트를 시작하세요."));
    };
    // Nothing to update to yet: the words, without Update.
    expect(root.querySelector(".phone-update__words")?.textContent).toBe(
      "This version of Dure can't show the sessions on 맥북.",
    );
    said();

    hubOpenError = { code: "hub_unreachable", message: "lost" };
    pick(root, ".home__refresh").click();
    await settle();
    expect(root.querySelector(".phone-update__words")?.textContent).toBe(
      "This version of Dure can't show the sessions on 맥북.",
    );
    said();

    // A day later the store lists the update; the app reads it back in front.
    appStoreVersion = "99.0";
    vi.useFakeTimers({ toFake: ["Date"] });
    try {
      vi.setSystemTime(Date.now() + 25 * 60 * 60 * 1000);
      document.dispatchEvent(new Event("visibilitychange"));
      await settle();
      expect(root.querySelector(".phone-update__words")?.textContent).toBe(
        "This version of Dure can't show the sessions on 맥북. Update",
      );
      said();
    } finally {
      vi.useRealTimers();
    }
  });

  it("says once that a computer has features this version can't show, until it serves newer ones", async () => {
    hubRows = [hubRow()];
    hubNewerPhoneFeature = 2;
    appStoreVersion = "99.0";
    let root = await launch();

    expect(root.querySelector(".phone-update__words")?.textContent).toBe(
      "맥북 has features this version of Dure can't show. Update",
    );
    pick(root, ".phone-update__update").click();
    await settle();
    expect(openedUrls).toEqual(["https://apps.apple.com/app/id6813029287"]);

    pick(root, ".phone-update__close").click();
    await settle();
    expect(root.querySelector(".phone-update")).toBeNull();
    root = await launch();
    expect(root.querySelector(".phone-update")).toBeNull();

    hubNewerPhoneFeature = 3;
    root = await launch();
    expect(root.querySelector(".phone-update")).not.toBeNull();
  });

  it("holds the line while the store lists nothing newer, and shows it once the store does", async () => {
    hubRows = [hubRow()];
    hubNewerPhoneFeature = 2;
    appStoreVersion = packageMetadata.version;
    const root = await launch();
    expect(root.querySelector(".phone-update")).toBeNull();

    // A day later the store lists a newer phone; the app reads it when it comes back to the front.
    appStoreVersion = "99.0";
    vi.useFakeTimers({ toFake: ["Date"] });
    try {
      vi.setSystemTime(Date.now() + 25 * 60 * 60 * 1000);
      document.dispatchEvent(new Event("visibilitychange"));
      await settle();
      expect(root.querySelector(".phone-update")).not.toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it("keeps the terminal's field and keyboard when the store's listing moves", async () => {
    censusReports = [
      { server_id: "lab", server_label: "Loopback lab", outcome: { state: "listed", sessions: [remoteSession()] } },
    ];
    appStoreVersion = packageMetadata.version;
    const root = await openTerminal();
    const field = terminalInput(root);
    field.focus();

    appStoreVersion = "99.0";
    vi.useFakeTimers({ toFake: ["Date"] });
    try {
      vi.setSystemTime(Date.now() + 25 * 60 * 60 * 1000);
      document.dispatchEvent(new Event("visibilitychange"));
      await settle();
    } finally {
      vi.useRealTimers();
    }

    expect(phoneUpdateSource().store?.newer).toBe("99.0");
    expect(terminalInput(root)).toBe(field);
    expect(document.activeElement).toBe(field);
  });

  it("sends a TestFlight build to TestFlight, without waiting for the App Store", async () => {
    hubRows = [hubRow()];
    hubNewerPhoneFeature = 2;
    installSource = "testflight";
    appStoreVersion = "99.0";
    const root = await launch();

    pick(root, ".phone-update__update").click();
    await settle();
    expect(openedUrls).toEqual(["https://beta.itunes.apple.com/v1/app/6813029287"]);
    pick(root, ".work-foot__settings").click();
    await settle();
    expect(root.querySelector('.settings__row[data-row="update"]')).toBeNull();
  });

  it("offers the update in Settings only while the store lists a newer phone", async () => {
    appStoreVersion = packageMetadata.version;
    let root = await launch();
    pick(root, ".work-foot__settings").click();
    await settle();
    expect(root.querySelector('.settings__row[data-row="update"]')).toBeNull();

    appStoreVersion = "99.0";
    vi.useFakeTimers({ toFake: ["Date"] });
    try {
      vi.setSystemTime(Date.now() + 25 * 60 * 60 * 1000);
      root = await launch();
    } finally {
      vi.useRealTimers();
    }
    pick(root, ".work-foot__settings").click();
    await settle();
    const update = settingsRow(root, "update");
    expect(update.textContent).toContain(t("settings.update.available"));
    expect(update.textContent).toContain("99.0");
    update.click();
    await settle();
    expect(openedUrls).toEqual(["https://apps.apple.com/app/id6813029287"]);
  });

  /**
   * A computer that has not answered since the app started may have agents
   * running. Home says it is waiting, and "no sessions" only once it knows.
   */
  it("waits for a paired computer instead of calling its unread list empty", async () => {
    hubRows = [hubRow()];
    hubUnreachable = true;
    const root = await launch();

    expect(root.querySelector(".home__empty-title")?.textContent).toBe("Waiting for 맥북");
    expect(root.querySelector(".home__empty .dure-loader")).not.toBeNull();
    expect(root.textContent ?? "").not.toContain("No sessions");
  });

  it("기기 초기화는 확인 뒤 모든 로컬 연결을 지운다", async () => {
    hubRows = [hubRow()];
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    await settle();

    settingsRow(root, "reset").click();
    await settle();
    expect(root.querySelector('[role="alertdialog"]')?.textContent).toContain("2");

    pick(root, ".confirm-dialog__button--confirm").click();
    await settle();

    expect(invocations.map((entry) => entry.command)).toContain("reset_device");
    expect(root.querySelector(".first-run")).not.toBeNull();
  });

  /**
   * The localStorage stores this app owns, seeded as the app itself writes them,
   * and one an older build wrote: the old home's recent visits. A phone updated
   * from that build still holds it, and a reset forgets it too.
   */
  function seedLocalStores(): void {
    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, fontSize: 15, language: "ko" });
    localStorage.setItem(
      "hebbian.commands.v1",
      JSON.stringify([{ text: "export TOKEN=abc", sentAtUnixMs: 1 }]),
    );
    localStorage.setItem(
      "hebbian.recents.v1",
      JSON.stringify([
        {
          serverId: "srv",
          serverLabel: "Loopback lab",
          sessionId: "s1",
          title: "t",
          visitedAtUnixMs: 1,
        },
      ]),
    );
    // The full group shape: a `{ keyIds }`-only value fails `isGroup` and would
    // never exercise the in-memory tray reset.
    localStorage.setItem(
      "hebbian.keytray.v1",
      JSON.stringify({ id: "default", name: "기본", keyIds: ["esc"] }),
    );
  }
  const LOCAL_STORE_KEYS = [
    "hebbian.settings.v1",
    "hebbian.commands.v1",
    "hebbian.recents.v1",
    "hebbian.keytray.v1",
  ];

  /**
   * "Reset" that keeps the font size, the language and a command line holding a
   * token is a reset that kept the things a person handing the phone on would
   * least want kept. The Rust side forgets hosts and keys; this phone forgets
   * everything else in the same step.
   */
  it("기기 초기화는 명령 기록·키 스트립·설정과 예전 빌드가 남긴 기록도 지운다", async () => {
    seedLocalStores();
    hubRows = [hubRow()];
    const root = await launch();
    expect(document.documentElement.lang).toBe("ko");
    pick(root, ".work-foot__settings").click();
    await settle();

    settingsRow(root, "reset").click();
    await settle();
    expect(root.querySelector('[role="alertdialog"]')?.textContent).toContain(
      t("호스트 {count}개, 기기 키, 명령 기록과 설정이 삭제됩니다. 되돌릴 수 없습니다.", { count: 2 }),
    );

    pick(root, ".confirm-dialog__button--confirm").click();
    await settle();

    expect(root.querySelector(".first-run")).not.toBeNull();
    for (const key of LOCAL_STORE_KEYS) expect(localStorage.getItem(key)).toBeNull();
    expect(loadSettingsPreferences()).toEqual(DEFAULT_SETTINGS_PREFERENCES);
    expect(document.documentElement.lang).toBe("en");
  });

  it("keeps Work after a group tap during a failed reset", async () => {
    hubRows = [hubRow()];
    failReset = true;
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    settingsRow(root, "reset").click();
    pick(root, ".confirm-dialog__button--confirm").click();
    tapGroup();
    await settle();
    expect(failReset).toBe(false);
    expect(root.querySelector(".work-search")).not.toBeNull();
    expect(root.querySelector(".toast--destructive")).not.toBeNull();
  });

  /** A failed reset leaves the phone exactly as it was — nothing half-forgotten. */
  it("초기화가 실패하면 로컬 기록은 남는다", async () => {
    seedLocalStores();
    failReset = true;
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    settingsRow(root, "reset").click();
    await settle();
    pick(root, ".confirm-dialog__button--confirm").click();
    await settle();

    for (const key of LOCAL_STORE_KEYS) expect(localStorage.getItem(key)).not.toBeNull();
    expect(root.querySelector(".toast--destructive")).not.toBeNull();
    expect(document.activeElement).toBe(settingsRow(root, "reset"));
  });

  it("설정에서 최근 명령을 지우면 서랍과 저장소에서 사라진다", async () => {
    censusReports = [
      {
        server_id: "lab",
        server_label: "Loopback lab",
        outcome: { state: "listed", sessions: [remoteSession()] },
      },
    ];
    let root = await openTerminal();
    const box = root.querySelector<HTMLTextAreaElement>(".tray__box");
    if (!box) throw new Error("no input");
    box.value = "git status";
    box.dispatchEvent(new Event("input", { bubbles: true }));
    pressReturn(box);
    await settle();
    pick(root, ".session__header .icon-tap").click();
    await settle();

    pick(root, ".work-foot__settings").click();
    await settle();
    const row = settingsRow(root, "clear-commands");
    expect(row.querySelector(".settings__row-detail")?.textContent).toBe(
      t("명령 {count}개", { count: 1 }),
    );
    row.click();
    await settle();
    expect(root.querySelector('[role="alertdialog"]')?.textContent).toContain("1");
    pick(root, ".confirm-dialog__button--confirm").click();
    await settle();

    expect(localStorage.getItem("hebbian.commands.v1")).toBeNull();
    expect(root.querySelector(".confirm-dialog")).toBeNull();
    expect(document.activeElement).toBe(settingsRow(root, "clear-commands"));
    expect(settingsRow(root, "clear-commands").querySelector(".settings__row-detail")?.textContent).toBe(
      t("명령 {count}개", { count: 0 }),
    );

    root = await openTerminal();
    pick(root, ".tray__toggle--history").click();
    await settle();
    expect(root.querySelector(".history-item__text")).toBeNull();
    expect(root.textContent).toContain(t("이 폰에서 보낸 명령이 아직 없습니다"));
  });

  it("초기화 대화상자 안에서 포커스를 지키고 취소 뒤 호출 버튼으로 돌린다", async () => {
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    settingsRow(root, "reset").click();
    await settle();

    const dialog = pick(root, ".confirm-dialog");
    const cancel = pick(root, ".confirm-dialog__button:not(.confirm-dialog__button--confirm)");
    const confirm = pick(root, ".confirm-dialog__button--confirm");
    expect(document.activeElement).toBe(cancel);

    confirm.focus();
    confirm.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "Tab",
        bubbles: true,
        cancelable: true,
      }),
    );
    expect(document.activeElement).toBe(cancel);
    cancel.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "Tab",
        shiftKey: true,
        bubbles: true,
        cancelable: true,
      }),
    );
    expect(document.activeElement).toBe(confirm);

    dialog.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "Escape",
        bubbles: true,
        cancelable: true,
      }),
    );
    await settle();
    expect(root.querySelector(".confirm-dialog")).toBeNull();
    expect(document.activeElement).toBe(settingsRow(root, "reset"));
  });

  it("초기화 실패 뒤에도 호출 버튼으로 포커스를 돌린다", async () => {
    failReset = true;
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    settingsRow(root, "reset").click();
    await settle();
    pick(root, ".confirm-dialog__button--confirm").click();
    await settle();

    expect(root.querySelector(".confirm-dialog")).toBeNull();
    expect(document.activeElement).toBe(settingsRow(root, "reset"));
  });

  it("초기화 전에 시작한 목록 읽기가 지운 호스트를 되살리지 않는다", async () => {
    hubRows = [hubRow()];
    holdServerList = true;
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    settingsRow(root, "reset").click();
    pick(root, ".confirm-dialog__button--confirm").click();
    await settle();

    releaseServerList?.();
    await settle();

    expect(root.querySelector(".first-run")).not.toBeNull();
    expect(root.textContent).not.toContain("Loopback lab");
  });

  async function holdHostChange(operation: "save" | "delete"): Promise<HTMLElement> {
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    pick(root, ".settings__host").click();
    pick(root, ".host-settings__list-row").click();
    await settle();

    holdServerMutation = operation;
    if (operation === "save") {
      const port = root.querySelector<HTMLInputElement>('[name="port"]');
      if (!port) throw new Error("host port input missing");
      port.value = "2222";
      port.dispatchEvent(new Event("input", { bubbles: true }));
      pick(root, ".host-settings__save").click();
    } else {
      // The fixture is paired, so the remove asks first; the race is only
      // exercised once the confirm has actually started the delete.
      pick(root, ".host-settings__remove").click();
      pick(root, ".confirm-dialog__button--confirm").click();
    }
    return root;
  }

  it.each(["save", "delete"] as const)("keeps Work after a group tap during host %s", async (operation) => {
    hubRows = [hubRow()];
    const root = await holdHostChange(operation);
    expect(releaseServerMutation).toBeDefined();
    tapGroup();
    releaseServerMutation?.();
    await settle();
    expect(root.querySelector(".work-search")).not.toBeNull();
  });

  it.each(["save", "delete"] as const)(
    "초기화 전에 시작한 호스트 %s 응답이 초기화 화면을 덮지 않는다",
    async (operation) => {
      const root = await holdHostChange(operation);
      pick(root, ".host-settings .icon-tap").click();
      pick(root, ".host-settings .icon-tap").click();
      settingsRow(root, "reset").click();
      pick(root, ".confirm-dialog__button--confirm").click();
      await settle();

      releaseServerMutation?.();
      await settle();

      expect(root.querySelector(".first-run")).not.toBeNull();
      expect(root.textContent).not.toContain("Loopback lab");
    },
  );
});

/**
 * The Work list's foot (#3089): + opens New itself, and the computers entry
 * opens the sheet where a computer is paired or an SSH host added. Each button
 * does what its name says, and nothing else leads to the same place.
 */
describe("the foot's + and computers entry", () => {
  beforeEach(() => {
    invocations.length = 0;
    censusReports = [];
  });

  it("+ has no words, only its name, and opens New itself", async () => {
    hubRows = [hubRow()];
    const root = await launch();

    const plus = pick(root, ".work-foot__add");
    expect(plus.textContent).toBe("");
    expect(plus.getAttribute("aria-label")).toBe(t("새로 만들기"));

    plus.click();
    // Within the tap itself: iOS raises the keyboard only for a focus the tap caused.
    expect(document.activeElement).toBe(root.querySelector(".new-agent .chat__input"));
    await settle();

    expect(root.querySelector(".sheet")).toBeNull();
    expect(root.querySelector(".new-agent .chat__input")).not.toBeNull();
    expect(document.activeElement).toBe(root.querySelector(".new-agent .chat__input"));
  });

  /** The list stays in sight under the sheet: it is what the computers serve. */
  it("the computers entry names each computer over the list, and closes from outside", async () => {
    hubRows = [hubRow()];
    const root = await launch();
    pick(root, ".work-foot__computers").click();
    await settle();

    // The paired computer that answered, and an SSH host the census has not
    // found down: as Settings says it, also when a computer lists it instead.
    const computers = () => [...root.querySelectorAll(".computers-sheet__computer")].map((item) => [
      item.querySelector(".computers-sheet__label")?.textContent,
      item.querySelector(".computers-sheet__state")?.textContent,
    ]);
    expect(computers()).toEqual([["맥북", t("연결됨")], ["Loopback lab", t("연결됨")]]);
    const names = [...root.querySelectorAll(".computers-sheet__name")].map((node) => node.textContent);
    expect(names).toEqual([t("컴퓨터 연결"), t("SSH 호스트 추가")]);
    expect(root.querySelectorAll(".work-row__open").length).toBeGreaterThan(0);

    root.querySelector<HTMLElement>(".sheet--computers")?.click();
    await settle();

    expect(root.querySelector(".sheet--computers")).toBeNull();
  });

  it("names a host the census found down, as the foot counts it", async () => {
    hubRows = [hubRow()];
    censusReports = [{ server_id: "lab", server_label: "Loopback lab", outcome: { state: "unreachable", code: "x", detail: "y" } }];
    const root = await launch();
    await vi.waitFor(() =>
      expect(pick(root, ".work-foot__count").textContent).toBe(t("work.foot.cantReach", { name: "Loopback lab" })));
    pick(root, ".work-foot__computers").click();
    await settle();

    const lab = root.querySelector('.computers-sheet__computer[data-id="lab"] .computers-sheet__state');
    expect(lab?.textContent).toBe(t("연결 안 됨"));
  });

  it("Connect a computer opens the scanner", async () => {
    hubRows = [hubRow()];
    const root = await launch();
    pick(root, ".work-foot__computers").click();
    await settle();
    root.querySelectorAll<HTMLButtonElement>(".computers-sheet__row")[0]?.click();
    await settle();

    expect(root.querySelector(".sheet--computers")).toBeNull();
    expect(root.querySelector(".scan")).not.toBeNull();
  });

  it("moves a note from New into a lead's first conversation as an unsent draft", async () => {
    const [{ ipc }, { personalCommands }, { watchCommands }, { keepNew }] = await Promise.all([
      import("./ipc"), import("./personalCommands"), import("./watchCommands"), import("./newAgent"),
    ]);
    hubRows = [hubRow()];
    hubNewOffered = true;
    const note = "Check the footer";
    keepNew(localStorage, { version: 1, draft: { hubId: HUB_ID, note, place: { kind: "project", projectId: "demo-project" } } });
    const offer = vi.spyOn(ipc, "hubAgentSpawnOffer").mockResolvedValue(answered(newOffer));
    const watch = vi.spyOn(watchCommands, "hubPersonalWatch").mockResolvedValue(() => {});
    const query = vi.spyOn(personalCommands, "hubPersonalQuery").mockImplementation(async (_id, query) => ({
      result: { answer: query.read === "recent"
        ? { answer: "recent", with: { organizationId: "org", items: [] } }
        : { answer: "messages", with: { messages: [], more: false } } },
    }));
    const command = vi.spyOn(personalCommands, "hubPersonalCommand").mockResolvedValue({
      result: { conversation: "cnv-lead", principal: "prn-lead" },
    });
    try {
      const root = await launch();
      pick(root, ".work-foot__add").click();
      await settle();
      pick(root, ".new-agent__lead").click();
      await settle();
      expect(command.mock.calls).toEqual([[HUB_ID, { do: "open", agentId: "agent-lead" }]]);
      expect(root.querySelector(".session__title")?.textContent).toBe("website-lead");
      expect(root.querySelector<HTMLTextAreaElement>(".talk .chat__input")?.value).toBe(note);
    } finally {
      for (const mock of [offer, watch, query, command]) mock.mockRestore();
    }
  });

  it.each([false, true])("starts New once and opens its named conversation unless a group tap intervenes (%s)", async (tap) => {
    // Earlier app cases reload modules; spy on the instance this app will use.
    const [{ ipc }, { personalCommands }, { watchCommands }] = await Promise.all([
      import("./ipc"), import("./personalCommands"), import("./watchCommands"),
    ]);
    hubRows = [hubRow()];
    hubNewOffered = true;
    let committed = false;
    const note = "Keep this exact first note";
    const row = { conversation: "conversation-demo", kind: "dm", with: [{ principal: "principal-demo-agent", kind: "agent", agentId: "agent-demo", name: "stale-name" }],
      newest: { seq: 1, atMs: Date.now(), author: "principal-demo-person", text: note, files: 0 }, unread: 0, lastReadSeq: 1 };
    const offer = vi.spyOn(ipc, "hubAgentSpawnOffer").mockResolvedValue(answered(newOffer));
    const { pending, resume } = holdAnswer();
    const start = vi.spyOn(ipc, "hubAgentSpawnStart").mockImplementation(async () => { await pending; committed = true; return answered(newResult); });
    const query = vi.spyOn(personalCommands, "hubPersonalQuery").mockImplementation(async (_hub, query) => ({ result: { answer: query.read === "recent"
      ? { answer: "recent", with: { organizationId: "org-1", items: committed ? [row] : [] } }
      : { answer: "messages", with: { messages: [{ id: "message-demo", conversation: row.conversation, seq: 1, author: "principal-demo-person", body: note, createdAtMs: Date.now() }], more: false } } } }));
    const command = vi.spyOn(personalCommands, "hubPersonalCommand").mockResolvedValue({ result: { reply: { reply: "done" } } });
    const watch = vi.spyOn(watchCommands, "hubPersonalWatch").mockResolvedValue(() => {});
    try {
      const root = await launch();
      pick(root, ".work-foot__add").click(); await settle();
      const input = root.querySelector<HTMLTextAreaElement>(".new-agent .chat__input")!;
      input.value = note; input.dispatchEvent(new Event("input"));
      await vi.waitFor(() => expect(pick(root, ".chat__send").disabled, root.textContent ?? "").toBe(false));
      pick(root, ".chat__send").click();
      await vi.waitFor(() => expect(start).toHaveBeenCalledOnce());
      if (tap) tapGroup();
      resume();
      if (tap) {
        const { NEW_DRAFT_KEY } = await import("./newAgent");
        await vi.waitFor(() => expect(localStorage.getItem(NEW_DRAFT_KEY)).toBeNull());
        expect(committed).toBe(true);
        expect(root.querySelector(".session__title")).toBeNull();
        expect(root.querySelector(".work-search")).not.toBeNull();
      } else {
        await vi.waitFor(() => expect(root.querySelector(".session__title")?.textContent).toBe("improve-the-sign-in"));
      }
      expect(start).toHaveBeenCalledOnce();
      expect(start).toHaveBeenCalledWith(HUB_ID, expect.objectContaining({ note }));
      expect(command.mock.calls.some(([, command]) => command.do === "post")).toBe(false);
    } finally {
      disposeApp?.(); disposeApp = undefined;
      for (const mock of [offer, start, query, command, watch]) mock.mockRestore();
    }
  });

  it("New opens the existing message box and refuses an older backend without launch fallback", async () => {
    hubRows = [hubRow()];
    const root = await launch();
    pick(root, ".work-foot__add").click();
    await settle();
    await settle();
    const input = root.querySelector<HTMLTextAreaElement>(".new-agent .chat__input");
    expect(input).not.toBeNull();
    if (!input) throw new Error("New composer missing");
    input.value = "Keep this note";
    input.dispatchEvent(new Event("input"));
    expect(root.querySelector(".new-agent .chat__input")).toBe(input);
    expect(pick(root, ".chat__send").disabled).toBe(true);
    expect(invocations.map(({ command }) => command)).not.toContain("hub_start_agent");
    expect(invocations.map(({ command }) => command)).not.toContain("hub_launch_offer");
  });

  /**
   * 폼이지 설정 목록이 아니다. 그 줄이 약속하는 것은 "새 연결을 만듭니다" 이고,
   * 설정으로 보내면 약속한 것보다 한 번 더 누르게 한다.
   */
  it("SSH 호스트 추가는 새 연결 폼을 연다", async () => {
    hubRows = [hubRow()];
    const root = await launch();
    pick(root, ".work-foot__computers").click();
    await settle();
    root.querySelectorAll<HTMLButtonElement>(".computers-sheet__row")[1]?.click();
    await settle();

    expect(root.querySelector(".sheet--computers")).toBeNull();
    expect(root.querySelector(".ssh-add")).not.toBeNull();
    expect(root.querySelector<HTMLInputElement>(".ssh-add__input")?.value).toBe("");
  });

  /**
   * 폼에는 문이 둘이다 — 설정의 "직접 추가" 와 이 시트. 둘 다 설정으로 돌려보내면
   * 목록에서 온 사람이 열어 본 적 없는 화면에 떨어진다.
   */
  it("시트에서 연 폼은 취소하면 목록으로 돌아간다", async () => {
    hubRows = [hubRow()];
    const root = await launch();
    pick(root, ".work-foot__computers").click();
    await settle();
    root.querySelectorAll<HTMLButtonElement>(".computers-sheet__row")[1]?.click();
    await settle();

    pick(root, ".ssh-add .icon-tap").click();
    await settle();

    expect(root.querySelector(".home")).not.toBeNull();
    expect(root.querySelector(".ssh-add")).toBeNull();
  });
});

/**
 * SSH 호스트를 손으로 추가하는 화면. Figma 3177:82034, 닿지 못한 상태는
 * 3177:82150.
 */
describe("SSH 호스트 추가", () => {
  beforeEach(() => {
    invocations.length = 0;
    censusReports = [];
    sshHostDrafts.length = 0;
    sshHostUnreachable = false;
  });

  async function openAdd(): Promise<HTMLElement> {
    hubRows = [hubRow()];
    const root = await launch();
    pick(root, ".work-foot__computers").click();
    await settle();
    root.querySelectorAll<HTMLButtonElement>(".computers-sheet__row")[1]?.click();
    await settle();
    return root;
  }

  function fill(root: HTMLElement, values: readonly string[]): void {
    const inputs = [...root.querySelectorAll<HTMLInputElement>(".ssh-add__input")];
    values.forEach((value, index) => {
      const input = inputs[index];
      if (!input || value.length === 0) return;
      input.value = value;
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
  }

  it.each([false, true])("keeps Work after a group tap during Add Host (unreachable %s)", async (unreachable) => {
    sshHostUnreachable = unreachable;
    const root = await openAdd();
    fill(root, ["100.64.0.1", "", "demo"]);
    pick(root, ".ssh-add__save").click();
    tapGroup();
    await settle();
    expect(sshHostDrafts).toHaveLength(1);
    expect(root.querySelector(".work-search")).not.toBeNull();
    expect(invocations.some((entry) => entry.command === "server_public_key")).toBe(false);
  });

  /**
   * 지문 칸이 없는 것이 이 화면의 요점이다. 사람은 호스트 키 해시를 알 수 없고,
   * 그것을 묻던 예전 폼은 폰에서 채울 수 없었다 — 저장이 호스트에게 물어본다.
   */
  it("묻는 것은 넷뿐이고, 호스트 키는 묻지 않는다", async () => {
    const root = await openAdd();

    const labels = [...root.querySelectorAll(".ssh-add__label")].map((node) => node.textContent);
    expect(labels).toEqual([t("호스트"), t("포트"), t("사용자"), t("라벨 (선택)"), t("인증")]);
    expect(root.querySelectorAll(".ssh-add__input")).toHaveLength(4);
  });

  it("주소와 사용자가 차기 전에는 저장할 수 없다", async () => {
    const root = await openAdd();
    const save = () => pick(root, ".ssh-add__save") as HTMLButtonElement;

    expect(save().disabled).toBe(true);
    fill(root, ["100.64.0.1"]);
    await settle();
    expect(save().disabled).toBe(true);

    fill(root, ["", "", "kattpish"]);
    await settle();
    expect(save().disabled).toBe(false);
  });

  /**
   * 라벨은 선택이고, 비어 있으면 목록이 주소로 부른다. 포트도 마찬가지로 22.
   *
   * 이 기기 키로 저장하면 그 자리에서 공개 키 화면이 선다 — 호스트가 이 키를
   * 아직 모르고, 그 줄을 옮겨 적기 전에는 첫 연결이 될 수 없다. 토스트가 아닌
   * 화면인 이유: 줄은 복사하거나 읽어야 하고, 사라지는 것에서는 둘 다 못 한다.
   */
  it("이 기기 키로 저장하면 공개 키가 그 자리에 선다", async () => {
    const root = await openAdd();
    fill(root, ["100.64.0.1", "", "kattpish"]);
    await settle();
    pick(root, ".ssh-add__save").click();
    await settle();

    expect(sshHostDrafts).toEqual([
      {
        id: expect.any(String),
        label: "100.64.0.1",
        host: "100.64.0.1",
        port: 22,
        username: "kattpish",
        auth: { kind: "device" },
      },
    ]);
    expect(root.querySelector(".ssh-add__form")).toBeNull();
    expect(pick(root, ".host-keys__public-key").textContent).toBe(PUBLIC_KEY_LINE);
    const reads = invocations.filter((entry) => entry.command === "server_public_key");
    expect(reads).toEqual([{ command: "server_public_key", args: { id: sshHostDrafts[0]?.id } }]);
    expect(invocations.some((entry) => entry.command === "add_ssh_host")).toBe(true);
  });

  /** 비밀번호로 넣은 호스트는 그 자리에서 키를 심었다 — 보여 줄 줄이 없다. */
  it("비밀번호로 저장하면 그 상자가 폰의 목록에 서고 화면은 돌아간다", async () => {
    const root = await openAdd();
    fill(root, ["100.64.0.1", "", "kattpish"]);
    pick(root, ".ssh-add__choice--password").click();
    await settle();
    const password = pick<HTMLInputElement>(root, ".ssh-add__auth .ssh-add__input");
    password.value = "hunter2";
    password.dispatchEvent(new Event("input", { bubbles: true }));
    await settle();
    pick(root, ".ssh-add__save").click();
    await settle();

    // 화면은 돌아가고, 그 상자는 이미 목록에 있다 — 저장이 끝났는데 목록이
    // 예전 것이면 방금 한 일이 되지 않은 것으로 보인다.
    expect(root.querySelector(".ssh-add")).toBeNull();
    expect(root.querySelector(".host-keys")).toBeNull();
    pick(root, ".census__settings, .work-foot__settings, .work-foot__add") as HTMLElement;
    expect(invocations.some((entry) => entry.command === "server_public_key")).toBe(false);
  });

  it("복사를 누르면 그 줄이 클립보드에 들어간다", async () => {
    const root = await openAdd();
    fill(root, ["100.64.0.1", "", "kattpish"]);
    await settle();
    pick(root, ".ssh-add__save").click();
    await settle();

    pick(root, ".host-keys__copy").click();
    await settle();
    expect(copiedTexts).toEqual([PUBLIC_KEY_LINE]);
    expect(pick(root, ".host-keys__copy").textContent).toBe(t("복사됨"));
  });

  // The selectable `<pre>` is the fallback that always works; the banner says
  // to use it rather than pretending the copy happened.
  it("복사가 거부되면 길게 눌러 고르라고 말한다", async () => {
    failCopy = true;
    const root = await openAdd();
    fill(root, ["100.64.0.1", "", "kattpish"]);
    await settle();
    pick(root, ".ssh-add__save").click();
    await settle();

    pick(root, ".host-keys__copy").click();
    await settle();
    expect(pick(root, ".toast--destructive").textContent).toBe(
      t("복사하지 못했습니다 — 길게 눌러 선택하세요"),
    );
    expect(pick(root, ".host-keys__copy").textContent).toBe(t("복사"));
  });

  it("키 화면의 뒤로는 호스트 상세로 돌아가 접속을 확인한다", async () => {
    const root = await openAdd();
    fill(root, ["100.64.0.1", "", "kattpish"]);
    await settle();
    pick(root, ".ssh-add__save").click();
    await settle();

    pick(root, ".host-keys .icon-tap").click();
    await settle();
    expect(root.querySelector(".host-settings__status")).not.toBeNull();
    expect(invocations.filter((entry) => entry.command === "discover_sessions")).toHaveLength(1);
  });

  /**
   * The home sheet's door exists so the person never lands in 설정. That has
   * to hold through the public-key screen too: key → detail → home, the way
   * the add started.
   */
  it("홈에서 추가한 호스트는 공개 키와 상세를 지나 홈으로 돌아간다", async () => {
    const root = await openAdd();
    fill(root, ["100.64.0.1", "", "kattpish"]);
    await settle();
    pick(root, ".ssh-add__save").click();
    await settle();
    expect(root.querySelector(".host-keys")).not.toBeNull();

    pick(root, ".host-keys .icon-tap").click();
    await settle();
    expect(root.querySelector(".host-settings__status")).not.toBeNull();

    pick(root, ".host-settings .icon-tap").click();
    await settle();
    expect(root.querySelector(".home")).not.toBeNull();
    expect(root.querySelector(".host-settings")).toBeNull();
  });

  /**
   * 세 가지 방법은 한 줄의 선택이고, 그 아래에 오는 것은 **고른 그것**에 대한
   * 것뿐이다. 비밀번호는 이 기기의 키를 호스트에 등록하는 데 한 번 쓰이고
   * 저장되지 않는다 — 그래서 화면이 그렇게 적는다.
   */
  it("인증은 세 가지 중 하나를 고르는 것이다", async () => {
    const root = await openAdd();
    const choices = () => [...root.querySelectorAll<HTMLButtonElement>(".ssh-add__choice")];

    expect(choices().map((button) => button.textContent)).toEqual([
      t("이 기기 키"),
      t("비밀번호"),
      t("키 가져오기"),
    ]);
    expect(choices()[0]?.getAttribute("aria-checked")).toBe("true");
    // 이 기기 키일 때만 그 키와 그 안내문이 선다.
    expect(root.querySelector(".ssh-add__key")).not.toBeNull();

    pick(root, ".ssh-add__choice--password").click();
    await settle();

    expect(pick(root, ".ssh-add__choice--password").getAttribute("aria-checked")).toBe("true");
    expect(root.querySelector(".ssh-add__key")).toBeNull();
    expect(root.querySelector<HTMLInputElement>(".ssh-add__auth .ssh-add__input")?.type).toBe(
      "password",
    );
  });

  /** 빈 비밀번호는 비밀번호로 나간다. 고른 방법도 차 있어야 저장할 수 있다. */
  it("비밀번호를 고르면 그것까지 차야 저장할 수 있다", async () => {
    const root = await openAdd();
    fill(root, ["100.64.0.1", "", "kattpish"]);
    await settle();
    expect((pick(root, ".ssh-add__save") as HTMLButtonElement).disabled).toBe(false);

    pick(root, ".ssh-add__choice--password").click();
    await settle();
    expect((pick(root, ".ssh-add__save") as HTMLButtonElement).disabled).toBe(true);

    const password = pick<HTMLInputElement>(root, ".ssh-add__auth .ssh-add__input");
    password.value = "hunter2";
    password.dispatchEvent(new Event("input", { bubbles: true }));
    await settle();
    expect((pick(root, ".ssh-add__save") as HTMLButtonElement).disabled).toBe(false);

    pick(root, ".ssh-add__save").click();
    await settle();
    expect(sshHostDrafts[0]?.auth).toEqual({ kind: "password", password: "hunter2" });
  });

  /**
   * 닿지 못한 것은 이 시도에 대한 사실이므로, 화면 위 배너가 아니라 폼 아래
   * 카드로 남는다 — 고칠 곳이 그 위의 칸이거나 호스트 자신이다(3177:82150).
   */
  it("닿지 못하면 폼 위에 남아 그 자리에 이유를 그린다", async () => {
    sshHostUnreachable = true;
    const root = await openAdd();
    fill(root, ["mac-mini", "22", "kattpish", "mac-mini"]);
    await settle();
    pick(root, ".ssh-add__save").click();
    await settle();

    expect(root.querySelector(".ssh-add")).not.toBeNull();
    expect(pick(root, ".ssh-add__failure-title").textContent).toBe(
      t("{label}에 연결할 수 없음 — 포트 {port} 응답 없음", { label: "mac-mini", port: "22" }),
    );
    // 다시 누를 수 있어야 한다 — 호스트를 켜고 오는 것이 흔한 고침이다.
    expect((pick(root, ".ssh-add__save") as HTMLButtonElement).disabled).toBe(false);

    // 칸을 고치면 그 카드는 방금 고친 주소에 대한 말이 아니게 된다.
    fill(root, ["mac-studio"]);
    await settle();
    expect(root.querySelector(".ssh-add__failure")).toBeNull();
  });
});

/**
 * 늦게 도착한 답이 화면을 빼앗지 않는다.
 *
 * `hub_open` 은 최악의 경우 12초가 걸린다 — 직결 마감 2초에 릴레이 페어링 대기
 * 10초. 그 사이 사용자가 뒤로 나갔는데 앞선 답이 화면을 갈아끼우면, 폰이
 * 제멋대로 움직이는 것으로 보인다.
 */
describe("느린 컴퓨터 연결", () => {
  beforeEach(() => {
    invocations.length = 0;
    censusReports = [];
    vi.resetModules();
  });

  it("늦은 컴퓨터 답도 허브 선택 화면을 만들지 않는다", async () => {
    hubRows = [hubRow()];
    holdHubOpen = true;
    const root = await launch();
    expect(root.textContent ?? "").not.toContain(hubRow().endpoint);
    expect(root.textContent ?? "").not.toContain("배선");

    releaseHubOpen?.();
    await settle();

    expect(root.textContent ?? "").toContain("배선");
    expect(root.textContent ?? "").not.toContain(hubRow().endpoint);
  });
});

/**
 * 세션 화면이 사용자가 노트북에서 만든 데스크탑으로 선다.
 *
 * 이 배선이 끊기는 방식은 조용하다 — 표는 멀쩡히 만들어지고 화면은 예전처럼
 * 한 줄씩 그린다. 그래서 순수 함수 시험만으로는 잡히지 않는다.
 */
describe("세션 화면의 데스크탑 묶음", () => {
  const WORKSPACE = "Workspace";
  const ONCHAIN = "Onchain";

  function pairedLaptop(): void {
    hubRows = [hubRow()];
    hubLayouts = {
      [HUB_ID]: {
        placements: {
          "hub-live": { desktop: WORKSPACE, project: "agent-ide", order: 0 },
          [SESSION_ID]: { desktop: ONCHAIN, project: "Gate1", order: 0 },
        },
        desktop_order: [WORKSPACE, ONCHAIN],
      },
    };
    censusReports = [
      {
        server_id: "lab",
        server_label: "Loopback lab",
        outcome: { state: "listed", sessions: [remoteSession()] },
      },
    ];
  }

  it("lists both paths' sessions in one Work list, whatever Spaces the sidebar seats them in", async () => {
    pairedLaptop();

    const root = await openAllSessions();

    // No Space tabs: the laptop's session and the server's stand together.
    expect(root.querySelectorAll(".tab")).toHaveLength(0);
    const names = [...root.querySelectorAll(".work-row__name")].map((node) => node.textContent);
    expect(names).toEqual(expect.arrayContaining(["배선", "lab"]));
    expect(root.textContent).not.toContain(WORKSPACE);
    expect(root.textContent).not.toContain(ONCHAIN);
  });

  it("노트북 세션 줄도 같은 화면에서 열린다", async () => {
    pairedLaptop();

    const root = await openAllSessions();

    const rows = [...root.querySelectorAll<HTMLButtonElement>(".work-row__open")];
    const laptop = rows.find((row) => row.textContent?.includes("배선"));
    expect(laptop?.disabled).toBe(false);

    laptop?.click();
    await settle();
    expect(invocations.map((entry) => entry.command)).toContain("attach_hub_session");
    expect(root.querySelector(".terminal")).not.toBeNull();
  });

  /**
   * 길게 누르면 뜨는 메뉴는 인구조사가 도는 동안에도 서 있어야 한다.
   *
   * `render()` 는 트리를 통째로 갈아치우고 인구조사 한 번이 그것을 여러 번 한다.
   * 메뉴가 눌린 **노드**를 들고 있었다면 그 사이에 사라진다 — 그래서 상태가 들고
   * 있는 것은 세션 id 와 눌린 순간의 사각형뿐이고, 이 시험이 그것을 고정한다.
   */
  it("길게 누른 메뉴는 인구조사가 지나가도 서 있는다", async () => {
    pairedLaptop();
    const root = await openAllSessions();

    const row = [...root.querySelectorAll<HTMLButtonElement>(".work-row__open")].find((node) =>
      node.textContent?.includes("배선"),
    );
    await holdRow(row);
    await settle();
    expect(root.querySelector(".row-menu")).not.toBeNull();

    await pullDown(root);
    expect(root.querySelector(".row-menu")).not.toBeNull();

    // 바깥을 누르면 닫힌다.
    root.querySelector<HTMLElement>(".row-menu")?.click();
    await settle();
    expect(root.querySelector(".row-menu")).toBeNull();
  });

  it("offers a menu only while the row's machine is reachable", async () => {
    pairedLaptop();
    const root = await openAllSessions();
    const labels = () =>
      [...root.querySelectorAll(".row-menu__label")].map((node) => node.textContent);

    await holdRow(
      [...root.querySelectorAll<HTMLButtonElement>(".work-row__open")].find((node) =>
        node.textContent?.includes("배선"),
      ),
    );
    await settle();
    expect(labels()).toEqual([t("세션 열기"), t("sessionInfo.action")]);

    root.querySelector<HTMLElement>(".row-menu")?.click();
    await settle();
    hubUnreachable = true;
    await pullDown(root);

    await holdRow(
      [...root.querySelectorAll<HTMLButtonElement>(".work-row__open")].find((node) =>
        node.textContent?.includes("배선"),
      ),
    );
    await settle();
    expect(labels()).toEqual([]);
  });

  it("reads context for the selected Chat only, even before opening it and on a shared account", async () => {
    pairedLaptop();
    hubCatalogSessions = ["First", "Second", "Older", "Unrelated"].map((name) => ({
      ...remoteSession(), session_id: name, session_name: name, workspace_id: "", session_class: "chat_owned",
      provider_id: name === "Unrelated" ? "other" : "codex", launch_program: null,
      box_id: "this-laptop", box_label: "Mac", agent_chat: true,
      presentation: { kind: "agent" as const, account: { label: "Work" } },
    }));
    const { chatContextCommands } = await import("./chatContextCommands");
    let release!: () => void;
    const pause = new Promise<void>((resolve) => { release = resolve; });
    const read = vi.spyOn(chatContextCommands, "read").mockImplementation(async (_, { agentId }) => {
      if (agentId === "First") await pause;
      return {
        provider_id: "codex",
        ...(agentId === "Older" ? {} : { context_usage: { used_tokens: agentId === "First" ? 124000 : 24000, capacity_tokens: 200000 } }),
      };
    });
    onTestFinished(() => { read.mockRestore(); });
    const root = await openAllSessions();
    for (const [agentId, title, detail] of [
      ["First", "Context", "62% used · 124k of 200k tokens"],
      ["Second", "Context", "12% used · 24k of 200k tokens"],
      ["Older", undefined, undefined],
      ["Unrelated", undefined, undefined],
    ] as const) {
      await holdRow([...root.querySelectorAll<HTMLButtonElement>(".work-row__open")].find((node) => node.textContent?.includes(agentId)));
      await settle();
      [...root.querySelectorAll<HTMLButtonElement>(".row-menu__item")].find((node) => node.textContent === t("sessionInfo.action"))?.click();
      await settle();
      if (agentId === "Unrelated") expect(read).toHaveBeenCalledTimes(3);
      else expect(read).toHaveBeenLastCalledWith(HUB_ID, { boxId: "this-laptop", agentId });
      if (agentId === "First") {
        pick(root, ".session-info__copy").click();
        await settle();
        release();
        await settle();
      }
      const context = root.querySelector('.session-info [data-fact="context"]');
      expect(context?.querySelector("dt")?.textContent).toBe(title);
      expect(context?.querySelector("dd")?.textContent).toBe(detail);
      root.querySelector<HTMLElement>(".session-info")!.click();
      await settle();
    }
  });

  describe("context in Session info", () => {
    const chat = (name: string, activityAt = 100): HubProbeSession => ({
      ...remoteSession(), session_id: "same", session_name: name, workspace_id: "", session_class: "chat_owned",
      provider_id: "codex", launch_program: null, box_id: "this-laptop", box_label: name, agent_chat: true,
      presentation: { kind: "agent", activityAt, displayState: "working" },
    });
    const reading = (used?: number) => ({
      provider_id: "codex",
      ...(used === undefined ? {} : { context_usage: { used_tokens: used, capacity_tokens: 100 } }),
    });
    const line = (root: HTMLElement) => root.querySelector('[data-fact="context"] dd')?.textContent;
    const hold = async (root: HTMLElement, name: string) => {
      await holdRow([...root.querySelectorAll<HTMLButtonElement>(".work-row__open")].find((node) => node.textContent?.includes(name)));
      await settle();
    };
    const info = async (root: HTMLElement) => {
      [...root.querySelectorAll<HTMLButtonElement>(".row-menu__item")].find((node) => node.textContent === t("sessionInfo.action"))!.click();
      await settle();
    };
    const open = async () => {
      pairedLaptop();
      hubCatalogSessions = [chat("Ada")];
      const root = await openAllSessions();
      await hold(root, "Ada");
      await info(root);
      return root;
    };

    it("asks an older hub only for context at the idle pace, even as activity changes", async () => {
      const now = Date.now();
      const requests = () => invocations.filter(({ command }) =>
        command === "hub_agent_chat_context" || command === "hub_agent_chat_timeline");
      const root = await open();
      const clock = vi.spyOn(Date, "now").mockReturnValue(now);
      onTestFinished(() => { clock.mockRestore(); });
      const request = { command: "hub_agent_chat_context", args: {
        id: HUB_ID, input: { boxId: "this-laptop", agentId: "same" },
      } };
      expect(requests()).toEqual([request]);
      hubCatalogSessions = [chat("Ada", 200)];
      await pullDown(root);
      expect(requests()).toEqual([request]);
      expect(line(root)).toBeUndefined();
      expect(root.querySelector(".toast")).toBeNull();
      clock.mockReturnValue(now + 15_000);
      await pullDown(root);
      expect(requests()).toEqual([request, request]);
    });

    it("keeps the line while its computer is briefly unavailable and asks at the next listing", async () => {
      const { chatContextCommands } = await import("./chatContextCommands");
      const read = vi.spyOn(chatContextCommands, "read").mockResolvedValueOnce(reading(62))
        .mockResolvedValueOnce({ code: "unavailable" }).mockResolvedValue(reading(85));
      onTestFinished(() => { read.mockRestore(); });
      const root = await open();
      hubCatalogSessions = [chat("Ada", 200)];
      await pullDown(root);
      expect(line(root)).toBe("62% used · 62 of 100 tokens");
      await pullDown(root);
      expect(line(root)).toBe("85% used · 85 of 100 tokens");
      expect(read).toHaveBeenCalledTimes(3);
    });

    it("accepts a slow answer while activity keeps changing on the same route", async () => {
      const { chatContextCommands } = await import("./chatContextCommands");
      let finish!: () => void;
      const paused = new Promise<void>((resolve) => { finish = resolve; });
      const read = vi.spyOn(chatContextCommands, "read")
        .mockImplementationOnce(async () => { await paused; return reading(62); })
        .mockResolvedValue(reading(85));
      onTestFinished(() => { read.mockRestore(); });
      const root = await open();
      for (const activity of [200, 300]) {
        hubCatalogSessions = [chat("Ada", activity)];
        await pullDown(root);
      }
      expect(read).toHaveBeenCalledTimes(1);
      finish();
      await settle();
      expect(line(root)).toBe("62% used · 62 of 100 tokens");
      await pullDown(root);
      expect(read).toHaveBeenCalledTimes(2);
      expect(line(root)).toBe("85% used · 85 of 100 tokens");
    });

    it("marks the same sheet copied without rolling back a newer answer", async () => {
      const { chatContextCommands } = await import("./chatContextCommands");
      const clipboard = await import("@tauri-apps/plugin-clipboard-manager");
      let finish!: () => void;
      const copy = vi.spyOn(clipboard, "writeText").mockImplementation(() => new Promise<void>((resolve) => { finish = resolve; }));
      const read = vi.spyOn(chatContextCommands, "read").mockResolvedValueOnce(reading(62)).mockResolvedValue(reading(85));
      onTestFinished(() => { read.mockRestore(); copy.mockRestore(); });
      const root = await open();
      pick(root, ".session-info__copy").click();
      await settle();
      hubCatalogSessions = [chat("Ada", 200)];
      await pullDown(root);
      finish();
      await settle();
      expect(pick(root, ".session-info__copy").textContent).toBe(t("복사됨"));
      expect(line(root)).toBe("85% used · 85 of 100 tokens");
    });

    it("checks context on a later listing even when a model pick left activity unchanged", async () => {
      const { chatContextCommands } = await import("./chatContextCommands");
      const read = vi.spyOn(chatContextCommands, "read").mockResolvedValueOnce(reading(62)).mockResolvedValue(reading());
      onTestFinished(() => { read.mockRestore(); });
      const root = await open();
      expect(line(root)).toBe("62% used · 62 of 100 tokens");
      const clock = vi.spyOn(Date, "now").mockReturnValue(Date.now() + 15_000);
      onTestFinished(() => { clock.mockRestore(); });
      await pullDown(root);
      expect(line(root)).toBeUndefined();
    });

    it("holds the context and Copied through activity until an answer without counts", async () => {
      const { chatContextCommands } = await import("./chatContextCommands");
      let release!: () => void;
      const paused = new Promise<void>((resolve) => { release = resolve; });
      const read = vi.spyOn(chatContextCommands, "read").mockResolvedValueOnce(reading(62))
        .mockImplementation(async () => { await paused; return reading(); });
      onTestFinished(() => { read.mockRestore(); });
      const root = await open();
      expect(line(root)).toBe("62% used · 62 of 100 tokens");
      pick(root, ".session-info__copy").click();
      await settle();
      hubCatalogSessions = [chat("Ada", 200)];
      await pullDown(root);
      expect(read).toHaveBeenCalledTimes(2);
      expect(line(root)).toBe("62% used · 62 of 100 tokens");
      expect(pick(root, ".session-info__copy").textContent).toBe(t("복사됨"));
      release();
      await settle();
      expect(line(root)).toBeUndefined();
      expect(pick(root, ".session-info__copy").textContent).toBe(t("복사됨"));
    });

    it("retries a failed first context read on the next listing and ignores a reply after closing", async () => {
      const { chatContextCommands } = await import("./chatContextCommands");
      let release!: () => void;
      const paused = new Promise<void>((resolve) => { release = resolve; });
      const read = vi.spyOn(chatContextCommands, "read").mockRejectedValueOnce(new Error("offline"))
        .mockImplementationOnce(async () => { await paused; return reading(85); })
        .mockResolvedValue(reading(12));
      onTestFinished(() => { read.mockRestore(); });
      const root = await open();
      expect(read).toHaveBeenCalledTimes(1);
      await pullDown(root);
      expect(read).toHaveBeenCalledTimes(2);
      pick(root, ".session-info").click();
      await settle();
      await hold(root, "Ada");
      await info(root);
      expect(line(root)).toBe("12% used · 12 of 100 tokens");
      release();
      await settle();
      expect(line(root)).toBe("12% used · 12 of 100 tokens");
    });

    it.each(["menu", "sheet"])("follows a Host key change in the %s and separates the same session ID", async (where) => {
      const { ipc } = await import("./ipc");
      const { chatContextCommands } = await import("./chatContextCommands");
      const account = { user: "dev", host_key_fingerprints: ["build-key"] };
      const host = { ...hubRow(), id: "SHA256:host", box_label: "Build", account };
      const other = { ...host, id: "SHA256:other", box_label: "Other", account: { ...account, user: "other" } };
      hubRows = [hubRow(), host, other];
      let listed = false;
      const probe = vi.spyOn(ipc, "hubOpen").mockImplementation(async (id) => ({
        ...hubProbe(), id, agent_spawn: undefined,
        boxes: id === HUB_ID ? [{ ...account, box_id: "build" }] : [],
        sessions: id === HUB_ID ? [{ ...chat("Ada"), runs_on: "build" }]
          : id === other.id ? [chat("Grace")] : listed ? [chat("Ada")] : [],
      }));
      const read = vi.spyOn(chatContextCommands, "read").mockImplementation(async (id) => reading(id === other.id ? 12 : 62));
      onTestFinished(() => { probe.mockRestore(); read.mockRestore(); });
      const root = await openAllSessions();
      await hold(root, "Ada");
      if (where === "sheet") await info(root);
      listed = true;
      await pullDown(root);
      if (where === "menu") await info(root);
      expect(line(root)).toBe("62% used · 62 of 100 tokens");
      expect(read).toHaveBeenLastCalledWith(host.id, { boxId: "this-laptop", agentId: "same" });
      pick(root, ".session-info").click();
      await settle();
      await hold(root, "Grace");
      await info(root);
      expect(line(root)).toBe("12% used · 12 of 100 tokens");
      expect(read).toHaveBeenLastCalledWith(other.id, { boxId: "this-laptop", agentId: "same" });
    });
  });

  /** #227: two rows can share a title; the sheet names the session the way the computer does. */
  it("opens a session info sheet from the row menu and copies it", async () => {
    pairedLaptop();
    hubLayouts[HUB_ID].placements["hub-live"] = {
      desktop: WORKSPACE, project: "agent-ide", order: 0, branch: "feat/mobile",
    };
    hubCatalogSessions = [{
      ...remoteSession(),
      session_id: "hub-live",
      session_name: "배선",
      hmux_session_name: "claude-2",
      workspace_id: "agent-ide",
      provider_id: "claude-code",
      launch_program: null,
      box_id: "this-laptop",
      box_label: "맥북",
      presentation: { kind: "agent", projectName: "agent-ide", cwd: "/Users/me/agent-ide" },
    }];
    const root = await openAllSessions();

    await holdRow(
      [...root.querySelectorAll<HTMLButtonElement>(".work-row__open")].find((node) =>
        node.textContent?.includes("배선"),
      ),
    );
    await settle();
    const info = [...root.querySelectorAll<HTMLButtonElement>(".row-menu__item")]
      .find((item) => item.textContent === t("sessionInfo.action"));
    info?.click();
    await settle();

    expect(root.querySelector(".row-menu")).toBeNull();
    const sheet = root.querySelector<HTMLElement>(".session-info");
    expect(sheet?.querySelector(".sheet__title")?.textContent).toBe("배선");
    const fact = (id: string) => sheet?.querySelector(`[data-fact="${id}"] dd`)?.textContent;
    expect(fact("name")).toBe("claude-2");
    expect(fact("space")).toBe(WORKSPACE);
    expect(fact("project")).toBe("agent-ide");
    expect(fact("branch")).toBe("feat/mobile");
    expect(fact("folder")).toBe("/Users/me/agent-ide");
    expect(fact("computer")).toBe("맥북");
    expect(fact("session")).toBe("hub-live");

    // A census passing under the sheet does not take it away.
    await pullDown(root);
    expect(root.querySelector(".session-info")).not.toBeNull();

    pick(root, ".session-info__copy").click();
    await settle();
    const copied = copiedTexts[copiedTexts.length - 1];
    expect(copied).toContain("claude-2");
    expect(copied).toContain("hub-live");
    expect(pick(root, ".session-info__copy").textContent).toBe(t("복사됨"));

    root.querySelector<HTMLElement>(".session-info")?.click();
    await settle();
    expect(root.querySelector(".session-info")).toBeNull();
  });

  /** #2857: another provider, asked for with the accounts and drawn with them. */
  describe("an agent goes on with another provider", () => {
    const moveOffer = { agent_id: "agent-1", from_provider: "claude", to_provider: "codex", after: "goes_on", logins: [{ account_id: "codex-work", label: "Work", selectable: true }] };

    async function openSheet(presentation: object) {
      pairedLaptop();
      hubCatalogSessions = [{
        ...remoteSession(),
        session_id: "hub-live",
        session_name: "배선",
        workspace_id: "agent-ide",
        provider_id: "claude",
        launch_program: null,
        box_id: "this-laptop",
        box_label: "맥북",
        presentation: { kind: "agent", account: { label: "Work" }, ...presentation },
      }];
      const root = await openAllSessions();
      await holdRow([...root.querySelectorAll<HTMLButtonElement>(".work-row__open")].find((node) => node.textContent?.includes("배선")));
      await settle();
      [...root.querySelectorAll<HTMLButtonElement>(".row-menu__item")].find((item) => item.textContent === t("account.action"))?.click();
      await settle();
      return root;
    }
    const asked = () => invocations.filter((entry) => entry.command === "hub_provider_move").map((entry) => entry.args.input as ProviderMoveInput);
    const goOn = async (root: HTMLElement) => {
      root.querySelector<HTMLButtonElement>('[data-move-account="codex-work"]')?.click();
      await settle();
      [...root.querySelectorAll<HTMLButtonElement>(".confirm-dialog button")].find((button) => button.textContent === t("move.confirm.action"))?.click();
      await settle();
    };

    it("asks a computer that offers no move for nothing", async () => {
      const root = await openSheet({});
      expect(root.querySelector(".account-sheet__list")).not.toBeNull();
      expect(root.querySelector(".account-sheet__move")).toBeNull();
      expect(asked()).toEqual([]);
    });

    it("moves after the question, keeps a lost press's name, and reads the new session", async () => {
      let lost = true;
      providerMoveAnswer = async (input) => {
        if (input.kind === "read") return { outcome: "listed", offer: moveOffer };
        if (lost) {
          lost = false;
          throw new Error("response lost");
        }
        return { outcome: "moved", provider: "codex", session_id: "hub-next" };
      };
      const root = await openSheet({ providerMove: true });
      root.querySelector<HTMLButtonElement>('[data-move-account="codex-work"]')?.click();
      await settle();
      expect(asked().map((input) => input.kind)).toEqual(["read"]);
      await goOn(root);
      expect(root.querySelector(".account-sheet__notice--error")?.textContent).toContain("response lost");
      await goOn(root);
      const presses = asked().filter((input) => input.kind === "move");
      expect(presses[0]).toMatchObject({ sessionId: "hub-live", agentId: "agent-1", fromProvider: "claude", toProvider: "codex", accountId: "codex-work" });
      expect(presses[1].actionId).toBe(presses[0].actionId);
      expect(root.querySelector(".account-sheet__notice--done")?.textContent).toBe(t("move.moved", { provider: "Codex" }));
      expect(invocations.filter((entry) => entry.command === "hub_session_accounts").slice(-1)[0]?.args).toMatchObject({ sessionId: "hub-next" });
      expect(asked().slice(-1)[0]).toEqual({ kind: "read", sessionId: "hub-next" });
    });

    it("offers no account of the old provider while the new session isn't known", async () => {
      providerMoveAnswer = async (input) => (input.kind === "read" ? { outcome: "listed", offer: moveOffer } : { outcome: "already_elsewhere", provider: "codex" });
      const root = await openSheet({ providerMove: true });
      await goOn(root);
      expect(root.querySelector(".account-sheet__notice--done")?.textContent).toBe(t("move.alreadyThere", { provider: "Codex" }));
      expect(root.querySelector(".account-sheet__list")).toBeNull();
    });

    it("cancels exactly the move that waits", async () => {
      const waits = { ...moveOffer, waiting: { change_id: "change-7", account_id: "codex-work" } };
      providerMoveAnswer = async (input) => (input.kind === "cancel" ? { outcome: "cancelled", offer: moveOffer } : { outcome: "listed", offer: waits });
      const root = await openSheet({ providerMove: true });
      root.querySelector<HTMLButtonElement>(".account-sheet__move button")?.click();
      await settle();
      expect(asked().slice(-1)[0]).toMatchObject({ kind: "cancel", agentId: "agent-1", changeId: "change-7" });
      expect(root.querySelector('[data-move-account="codex-work"]')).toBeInstanceOf(HTMLButtonElement);
    });

    it("keeps its place through the question, and goes to the top for a line there", async () => {
      providerMoveAnswer = async (input) => (input.kind === "read" ? { outcome: "listed", offer: moveOffer } : { outcome: "refused", code: "at_limit" });
      const root = await openSheet({ providerMove: true });
      const panel = () => root.querySelector<HTMLElement>(".account-sheet .sheet__panel")!;
      panel().scrollTop = 240;
      panel().dispatchEvent(new Event("scroll"));
      root.querySelector<HTMLButtonElement>('[data-move-account="codex-work"]')?.click();
      await settle();
      expect(panel().scrollTop).toBe(240);
      [...root.querySelectorAll<HTMLButtonElement>(".confirm-dialog button")].find((button) => button.textContent === t("취소"))?.click();
      await settle();
      expect(root.querySelector(".confirm-dialog")).toBeNull();
      expect(panel().scrollTop).toBe(240);
      await goOn(root);
      expect(root.querySelector(".account-sheet__notice--error")).not.toBeNull();
      expect(panel().scrollTop).toBe(0);
    });

    it("keeps its rows, locked, while it is read again after an account switch", async () => {
      let answer!: (answer: ProviderMoveAnswer) => void;
      let reads = 0;
      providerMoveAnswer = (input) => {
        reads += input.kind === "read" ? 1 : 0;
        return reads === 1 ? Promise.resolve({ outcome: "listed", offer: moveOffer }) : new Promise((resolve) => (answer = resolve));
      };
      const root = await openSheet({ providerMove: true });
      root.querySelector<HTMLButtonElement>('[data-account="acct-spare"]')?.click();
      await settle();
      [...root.querySelectorAll<HTMLButtonElement>(".confirm-dialog button")].find((button) => button.textContent === t("account.confirm.action"))?.click();
      await settle();
      expect(reads).toBe(2);
      expect(root.querySelector<HTMLButtonElement>('[data-move-account="codex-work"]')?.disabled).toBe(true);
      answer({ outcome: "listed", offer: { ...moveOffer, held: "other_change", logins: [] } });
      await settle();
      expect(root.querySelector(".account-sheet__held")?.textContent).toBe(t("move.held.otherChange", { provider: "Codex" }));
    });

    it("closes for the folder question that the move waits for", async () => {
      providerMoveAnswer = async (input) =>
        input.kind === "read" ? { outcome: "listed", offer: moveOffer } : { outcome: "asks_folder", folder_operation_id: "move-agent-1" };
      const root = await openSheet({ providerMove: true });
      await goOn(root);
      expect(root.querySelector(".account-sheet")).toBeNull();
    });
  });

  /**
   * #287: a session at its limit is moved to another account from the phone.
   * The computer offered it (an account line in its catalog), the restart is
   * confirmed before anything is sent, and a retry after a lost answer is the
   * same press.
   */
  it("switches a session's account from the row menu after confirming the restart", async () => {
    pairedLaptop();
    hubCatalogSessions = [{
      ...remoteSession(),
      session_id: "hub-live",
      session_name: "배선",
      workspace_id: "agent-ide",
      provider_id: "claude-code",
      launch_program: null,
      box_id: "this-laptop",
      box_label: "맥북",
      presentation: { kind: "agent", account: { label: "Work" } },
    }];
    rejectNextAccountSwitch = true;
    const root = await openAllSessions();
    const liveRow = () =>
      [...root.querySelectorAll<HTMLButtonElement>(".work-row__open")].find((node) =>
        node.textContent?.includes("배선"),
      );

    await holdRow(liveRow());
    await settle();
    expect([...root.querySelectorAll(".row-menu__label")].map((node) => node.textContent))
      .toEqual([t("세션 열기"), t("account.action"), t("sessionInfo.action")]);
    [...root.querySelectorAll<HTMLButtonElement>(".row-menu__item")]
      .find((item) => item.textContent === t("account.action"))?.click();
    await settle();

    expect(root.querySelector(".row-menu")).toBeNull();
    const sheet = () => root.querySelector<HTMLElement>(".account-sheet");
    expect(invocations.find((entry) => entry.command === "hub_session_accounts")?.args)
      .toMatchObject({ sessionId: "hub-live" });
    expect(sheet()?.querySelector('[data-account="acct-work"] .account-sheet__detail')?.textContent)
      .toBe("100% of the 5-hour limit used · resets in 1\u00a0hr\u00a020\u00a0min");

    const choose = async () => {
      sheet()?.querySelector<HTMLButtonElement>('[data-account="acct-spare"]')?.click();
      await settle();
      [...(sheet()?.querySelectorAll<HTMLButtonElement>(".confirm-dialog button") ?? [])]
        .find((button) => button.textContent === t("account.confirm.action"))?.click();
      await settle();
    };
    const switches = () =>
      invocations.filter((entry) => entry.command === "hub_switch_session_account").map((entry) => entry.args);

    // Choosing alone sends nothing; the restart has to be confirmed.
    sheet()?.querySelector<HTMLButtonElement>('[data-account="acct-spare"]')?.click();
    await settle();
    expect(sheet()?.querySelector(".confirm-dialog")).not.toBeNull();
    expect(switches()).toEqual([]);
    [...(sheet()?.querySelectorAll<HTMLButtonElement>(".confirm-dialog button") ?? [])]
      .find((button) => button.textContent === t("취소"))?.click();
    await settle();
    expect(sheet()?.querySelector(".confirm-dialog")).toBeNull();

    await choose();
    expect(sheet()?.querySelector(".account-sheet__notice--error")?.textContent).toContain("response lost");
    await choose();

    const [first, second] = switches() as { input: { actionId: string } }[];
    expect(first).toMatchObject({
      input: { sessionId: "hub-live", accountId: "acct-spare", confirmRestart: true },
    });
    expect(second.input.actionId).toBe(first.input.actionId);
    expect(sheet()?.querySelector(".account-sheet__notice--waiting")?.textContent)
      .toBe(t("account.notice.scheduled", { account: "Spare" }));
    expect(sheet()?.querySelector('[data-account="acct-spare"] .account-sheet__detail')?.textContent)
      .toContain(t("account.pendingDetail", { usage: t("account.usage.unknown") }));

    // The account that waits says "Cancel switch" (#3902): one press, with no question,
    // asks for the account the session runs on, as a press of its own.
    const waitingRow = sheet()?.querySelector<HTMLButtonElement>('[data-account="acct-spare"]');
    expect(waitingRow?.querySelector(".account-sheet__cancel")?.textContent).toBe(t("account.cancelSwitch"));
    waitingRow?.click();
    await settle();
    expect(sheet()?.querySelector(".confirm-dialog")).toBeNull();
    const stay = switches()[2] as { input: { actionId: string } };
    expect(stay).toMatchObject({ input: { sessionId: "hub-live", accountId: "acct-work", confirmRestart: true } });
    expect(stay.input.actionId).not.toBe(first.input.actionId);
    expect(sheet()?.querySelector(".account-sheet__notice--done")?.textContent)
      .toBe(t("account.notice.stayed", { current: "Work", account: "Spare" }));
    expect(sheet()?.querySelector('[data-account="acct-spare"] .account-sheet__detail')?.textContent)
      .toBe(t("account.usage.unknown"));
  });

  /** A paired computer's agent row that offers the mute, opened on the phone. */
  async function mutableAgentHome(presentation?: HubProbeSession["presentation"]) {
    pairedLaptop();
    hubCatalogSessions = [{
      ...remoteSession(),
      session_id: "hub-live",
      session_name: "배선",
      workspace_id: "agent-ide",
      provider_id: "claude-code",
      launch_program: null,
      box_id: "this-laptop",
      box_label: "맥북",
      presentation: { kind: "agent", agentId: "agent-7", agentSettings: ["notifications_muted"], ...presentation },
    }];
    const root = await openAllSessions();
    const liveRow = () =>
      [...root.querySelectorAll<HTMLButtonElement>(".work-row__open")].find((node) =>
        node.textContent?.includes("배선"),
      );
    const menuLabels = async (): Promise<(string | null)[]> => {
      await holdRow(liveRow());
      await settle();
      const labels = [...root.querySelectorAll(".row-menu__label")].map((node) => node.textContent);
      root.querySelector<HTMLElement>(".row-menu")?.click();
      await settle();
      return labels;
    };
    const pressInMenu = async (label: string): Promise<void> => {
      await holdRow(liveRow());
      await settle();
      [...root.querySelectorAll<HTMLButtonElement>(".row-menu__item")]
        .find((item) => item.textContent === label)?.click();
      await settle();
    };
    const settings = () =>
      invocations.filter((entry) => entry.command === "hub_set_agent_setting").map((entry) => entry.args);
    const catalogReads = () => invocations.filter((entry) => entry.command === "hub_open").length;
    return { root, menuLabels, pressInMenu, settings, catalogReads };
  }

  /**
   * #729: an agent is muted and unmuted from the phone, where the computer
   * offers it for that row's agent. The row's state comes back in the
   * catalog, so the next menu offers the opposite.
   */
  it("mutes and unmutes an agent's notifications from the row menu", async () => {
    const { root, menuLabels, pressInMenu, settings, catalogReads } = await mutableAgentHome();

    expect(await menuLabels())
      .toEqual([t("세션 열기"), t("agentSetting.notifications.mute"), t("sessionInfo.action")]);

    await pressInMenu(t("agentSetting.notifications.mute"));
    expect(root.querySelector(".row-menu")).toBeNull();
    expect(settings()).toEqual([{
      id: HUB_ID,
      input: { agentId: "agent-7", setting: { kind: "notifications_muted", muted: true } },
    }]);
    expect(root.querySelector(".toast--neutral")?.textContent).toBe(t("agentSetting.notifications.muted"));

    // A refusal still reads the row again: a silent screen may have applied it.
    refuseNextAgentSetting = "screen_unreachable";
    const beforeRefusal = catalogReads();
    await pressInMenu(t("agentSetting.notifications.unmute"));
    expect(root.querySelector(".toast--destructive")?.textContent)
      .toContain(t("hub.refused.screenUnreachable"));
    expect(catalogReads()).toBe(beforeRefusal + 1);

    await pressInMenu(t("agentSetting.notifications.unmute"));
    expect(settings()[settings().length - 1]).toMatchObject({
      input: { setting: { kind: "notifications_muted", muted: false } },
    });
    expect(await menuLabels()).toContain(t("agentSetting.notifications.mute"));
  });

  /**
   * The computer answers before it republishes its catalog. When the read
   * after the answer still shows the old value, the phone reads once more,
   * so the menu and the row's sign are not one census behind.
   */
  it("reads the catalog once more when the first read still shows the old value", async () => {
    const { root, menuLabels, pressInMenu, catalogReads } = await mutableAgentHome();
    catalogLagsAgentSetting = true;
    const before = catalogReads();

    await pressInMenu(t("agentSetting.notifications.mute"));

    expect(catalogReads()).toBe(before + 2);
    expect(root.querySelector(".session-row__muted")).not.toBeNull();
    expect(await menuLabels()).toContain(t("agentSetting.notifications.unmute"));
  });

  it("opens the pull request from the menu without changing a setting or refreshing", async () => {
    invocations.length = 0;
    const url = "https://example.org/pull/42";
    const { root, menuLabels, pressInMenu, catalogReads, settings } = await mutableAgentHome({
      agentSettings: ["follow_pull_request"],
      pullRequest: { number: 42, url, state: "open", checksFailed: true },
    });
    const before = catalogReads();
    expect(root.textContent).not.toContain("PR #42");
    const label = t("agentSetting.pr.failed", { number: 42 });
    expect(await menuLabels()).toEqual([t("세션 열기"), label, t("agentSetting.followPr.label"), t("sessionInfo.action")]);
    await pressInMenu(label);
    expect(openedUrls).toEqual([url]);
    expect(root.querySelector(".row-menu")).toBeNull();
    expect(settings()).toEqual([]);
    expect(catalogReads()).toBe(before);
  });

  it("switches pull request following from the row menu and shows no_branch refusals (#3272)", async () => {
    const { root, pressInMenu, settings } = await mutableAgentHome();
    hubCatalogSessions = hubCatalogSessions?.map((session) => ({
      ...session,
      presentation: {
        ...session.presentation,
        agentSettings: ["follow_pull_request", "notifications_muted"],
      },
    }));
    const liveRow = () =>
      [...root.querySelectorAll<HTMLButtonElement>(".work-row__open")].find((node) =>
        node.textContent?.includes("배선"),
      );
    const followItem = async () => {
      await holdRow(liveRow());
      await settle();
      const item = [...root.querySelectorAll<HTMLButtonElement>(".row-menu__item")]
        .find((node) => node.textContent === t("agentSetting.followPr.label"));
      const checked = item?.getAttribute("aria-checked");
      root.querySelector<HTMLElement>(".row-menu")?.click();
      await settle();
      return checked;
    };

    // Refresh so the menu sees follow_pull_request.
    await pressInMenu(t("agentSetting.notifications.mute"));
    expect(await followItem()).toBe("false");

    await pressInMenu(t("agentSetting.followPr.label"));
    expect(settings()[settings().length - 1]).toEqual({
      id: HUB_ID,
      input: { agentId: "agent-7", setting: { kind: "follow_pull_request", following: true } },
    });
    expect(root.querySelector(".toast--neutral")?.textContent).toBe(t("agentSetting.followPr.on"));
    expect(await followItem()).toBe("true");

    await pressInMenu(t("agentSetting.followPr.label"));
    expect(settings()[settings().length - 1]).toEqual({
      id: HUB_ID,
      input: { agentId: "agent-7", setting: { kind: "follow_pull_request", following: false } },
    });
    expect(root.querySelector(".toast--neutral")?.textContent).toBe(t("agentSetting.followPr.off"));
    expect(await followItem()).toBe("false");

    refuseNextAgentSetting = "no_branch";
    await pressInMenu(t("agentSetting.followPr.label"));
    expect(root.querySelector(".toast--destructive")?.textContent).toContain(
      t("agentSetting.refused.noBranch"),
    );
  });

  const removableRow = () => {
    pairedLaptop();
    hubCatalogSessions = [{
      ...remoteSession(),
      session_id: "hub-removable",
      session_name: "broken-worker",
      workspace_id: "agent-ide",
      provider_id: "claude-code",
      launch_program: null,
      box_id: "this-laptop",
      box_label: "맥북",
      presentation: { kind: "agent", agentId: "agent-dead-1", removable: true },
    }];
  };
  /** The list with that row, and its Remove up to the confirmation. */
  const openRemovable = async () => {
    const root = await openAllSessions();
    const row = () =>
      [...root.querySelectorAll<HTMLButtonElement>(".work-row__open")].find((node) =>
        node.textContent?.includes("broken-worker"),
      );
    const pressRemove = async () => {
      await holdRow(row());
      await settle();
      const item = [...root.querySelectorAll<HTMLButtonElement>(".row-menu__item")]
        .find((entry) => entry.textContent === t("agentRemove.action"));
      expect(item).toBeDefined();
      item?.click();
      await settle();
      expect(root.querySelector('[role="alertdialog"]')).not.toBeNull();
    };
    const press = async (button: string) => {
      pick(root, button).click();
      await settle();
      expect(root.querySelector('[role="alertdialog"]')).toBeNull();
    };
    const removals = () => invocations.filter((entry) => entry.command === "hub_remove_agent");
    return { root, row, pressRemove, press, removals };
  };
  const CONFIRM = ".confirm-dialog__button--confirm";

  async function failedConversation(first = false, declined = false) {
    pairedLaptop();
    hubNewOffered = true;
    hubCatalogSessions = [];
    const [{ personalCommands }, { watchCommands }] = await Promise.all([import("./personalCommands"), import("./watchCommands")]);
    const item = { conversation: "cnv-failed", kind: "dm", with: [{ principal: "prn-worker", kind: "agent",
      agentId: "agent-dead-1", name: "broken-worker", project: "Atlas", provider: "codex" }],
      newest: { seq: 1, atMs: 123, author: "prn-person", text: "Note", files: 0 }, unread: 0, lastReadSeq: 1 };
    let failure: unknown = declined ? { stage: "folder_not_trusted", startFailedAtMs: 123 } : { stage: "runtime_launch", reason: "agent_runtime_workspace_unavailable", startFailedAtMs: 123 };
    let changed = () => {};
    let timeout = false;
    const query = vi.spyOn(personalCommands, "hubPersonalQuery").mockImplementation(async () => {
      if (first) return { failed: "remote_unsupported" as const };
      if (timeout) throw new Error("timed out");
      return { result: { answer: { answer: "recent", with: { organizationId: "org-1",
        items: removedFailed && !declined ? [] : [{ ...item, failedStart: failure }] } } } };
    });
    const watch = vi.spyOn(watchCommands, "hubPersonalWatch").mockImplementation(async (_id, notify) => {
      changed = () => notify("changed");
      changed();
      return () => {};
    });
    return {
      started: () => { first = false; },
      changed: () => changed(),
      later: () => { failure = { stage: "folder_not_trusted", startFailedAtMs: 124 }; changed(); },
      reply: () => { item.newest.seq++; item.newest.author = "prn-worker"; failure = undefined; changed(); },
      refresh: (lost: boolean) => { timeout = lost; if (!lost) failure = undefined; changed(); },
      restore: () => { query.mockRestore(); watch.mockRestore(); },
    };
  }

  it("reads the first failed conversation once New answers even without a personal watch", async () => {
    const source = await failedConversation(true);
    const { ipc } = await import("./ipc");
    const offer = vi.spyOn(ipc, "hubAgentSpawnOffer").mockResolvedValue(answered(newOffer));
    const start = vi.spyOn(ipc, "hubAgentSpawnStart").mockImplementation(async () => {
      source.started();
      return answered(newFailed("runtime_launch", "agent_runtime_workspace_unavailable"));
    });
    try {
      const root = await launch();
      pick(root, ".work-foot__add").click(); await settle();
      const input = root.querySelector<HTMLTextAreaElement>(".new-agent .chat__input")!;
      input.value = "Note"; input.dispatchEvent(new Event("input"));
      await vi.waitFor(() => expect(pick(root, ".chat__send").disabled).toBe(false));
      pick(root, ".chat__send").click();
      await vi.waitFor(() => expect(start).toHaveBeenCalledOnce());
      await settle();
      tapGroup();
      await vi.waitFor(() => {
        const rows = [...root.querySelectorAll(".work-row__open")].filter((row) => row.textContent?.includes("broken-worker"));
        expect(rows).toHaveLength(1);
        expect(rows[0].textContent).toContain(t("agents.startFailure.general"));
      });
    } finally { source.restore(); offer.mockRestore(); start.mockRestore(); }
  });

  it("keeps an open failed start through a read timeout and closes it when desktop retry succeeds", async () => {
    const source = await failedConversation();
    try {
      const { root, row } = await openRemovable();
      row()?.click();
      await settle();
      expect(root.querySelector(".failed-start")).toBeTruthy();
      source.refresh(true);
      await settle();
      expect(root.querySelector(".failed-start")?.textContent).toContain(t("agents.startFailure.folderGone"));
      source.refresh(false);
      await settle();
      expect(root.querySelector(".failed-start")).toBeNull();
      expect(row()?.textContent).not.toContain(t("agents.startFailure.general"));
    } finally { source.restore(); }
  });

  it("closes an open failed start when another screen opens", async () => {
    const source = await failedConversation();
    try {
      const { root, row } = await openRemovable();
      row()?.click();
      await settle();
      expect(root.querySelector(".failed-start")).toBeTruthy();
      pick(root, ".work-foot__add").click();
      await settle();
      expect(root.querySelector(".new-agent")).toBeTruthy();
      expect(root.querySelector(".failed-start")).toBeNull();
    } finally { source.restore(); }
  });

  it("keeps a declined folder muted and only hides a confirmed removal through refresh and restart", async () => {
    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, approvalBiometric: false });
    const source = await failedConversation(false, true);
    try {
      const { root, row, press, removals } = await openRemovable();
      expect(row()?.querySelector(".work-row__words")?.textContent).toBe(t("agents.startFailure.folderNotTrusted"));
      expect(row()?.querySelector(".session-row__badge")).toBeNull();
      expect(row()?.closest(".work-row--folder-declined")).toBeTruthy();
      for (const refusal of ["remove_failed", "screen_silent", undefined]) {
        row()?.click();
        await settle();
        expect(root.querySelector(".failed-start__reason")?.textContent).toBe(t("agents.startFailure.folderNotTrusted"));
        pick(root, ".failed-start button[data-remove]").click();
        await settle();
        expect(root.querySelector('[role="alertdialog"]')?.textContent).toContain(t("agentRemove.confirm.failedStart"));
        refuseNextAgentRemove = refusal;
        await press(CONFIRM);
        const sent = removals();
        expect(sent[sent.length - 1].args.input).toMatchObject({ agentId: "agent-dead-1", actionId: expect.stringMatching(/^start:123:/) });
        source.changed();
        await settle();
        expect(!!row()).toBe(!!refusal);
      }
      const restarted = await openRemovable();
      expect(restarted.row()).toBeUndefined();
      source.later();
      await settle();
      expect(restarted.row()?.textContent).toContain(t("agents.startFailure.folderNotTrusted"));
      restarted.row()?.click();
      await settle();
      pick(restarted.root, ".failed-start button[data-remove]").click();
      await settle();
      await restarted.press(CONFIRM);
      expect(restarted.row()).toBeUndefined();
      source.reply();
      await settle();
      expect(restarted.row()).toBeTruthy();
    } finally { source.restore(); }
  });

  it("opens a failed start without a composer and keeps its reason until Remove succeeds", async () => {
    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, approvalBiometric: false });
    const source = await failedConversation();
    try {
      const { root, row, press, removals } = await openRemovable();
      const before = removals().length;
      for (const text of ["Atlas", "맥북", t("agents.startFailure.general"), t("agents.startFailure.folderGone")])
        expect(row()?.textContent).toContain(text);
      expect(row()?.querySelector(".session-row__badge")).toBeTruthy();
      for (const refusal of ["remove_failed", undefined]) {
        row()?.click();
        await settle();
        const sheet = root.querySelector(".failed-start");
        expect(sheet?.textContent).toContain(t("agents.startFailure.general"));
        expect(sheet?.textContent).toContain(t("agents.startFailure.folderGone"));
        expect(sheet?.querySelector("input,textarea,[contenteditable]")).toBeNull();
        refuseNextAgentRemove = refusal;
        pick(root, ".failed-start button[data-remove]").click();
        await settle();
        expect(root.querySelector('[role="alertdialog"]')?.textContent).toContain(t("agentRemove.confirm.title", { name: "broken-worker" }));
        expect(root.querySelector('[role="alertdialog"]')?.textContent).toContain(t("agentRemove.confirm.failedStart"));
        await press(CONFIRM);
        if (refusal) {
          expect(row()?.textContent).toContain(t("agents.startFailure.folderGone"));
          expect(root.textContent).toContain(t("agentRemove.refused.failed"));
        }
      }
      expect(removals().slice(before)).toHaveLength(2);
      expect(row()).toBeUndefined();
    } finally { source.restore(); }
  });

  it("closes a failed terminal when its agent is removed", async () => {
    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, approvalBiometric: false });
    removableRow();
    hubFailures = [{ code: "hub_attach_failed", message: "verify" }];
    const { root, row, pressRemove, press } = await openRemovable();
    row()?.click();
    await settle();
    expect(pick(root, ".session .banner").textContent).toContain(t("terminal.attach.verify"));
    await pressRemove();
    await press(CONFIRM);
    expect(row()).toBeUndefined();
    expect(root.querySelector(".session .banner")).toBeNull();
    expect(pick(root, ".workspace__empty h1").textContent).toBe(t("workspace.selectSession"));
  });

  const removableChat = async (queued: { preview: string }[], beside: HubProbeSession[] = []) => {
    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language: "en", approvalBiometric: false });
    removableRow();
    hubCatalogSessions = [{ ...hubCatalogSessions![0], session_class: "chat_owned", agent_chat: true }, ...beside];
    const { ipc } = await import("./ipc");
    const read = vi.spyOn(ipc, "hubAgentChatTimeline").mockResolvedValue({ outcome: "timeline", timeline: {
      provider_id: "claude", items: [], older: null, history_complete: true, latest: 1, turn: null, live_text: null,
      pending: [], queued,
    } });
    onTestFinished(() => { read.mockRestore(); });
    return openRemovable();
  };

  it("keeps a terminal Chat draft when cancelling another agent's removal beside it", async () => {
    const terminal = { ...remoteSession(), session_id: "hub-live", session_name: "Review", workspace_id: "agent-ide",
      provider_id: "claude-code", launch_program: null, box_id: "this-laptop", box_label: "Laptop", conversation: true };
    const { root, pressRemove, press } = await removableChat([{ preview: "One" }], [terminal]);
    pick(root, '[data-session-id="hub-live"]').click();
    await settle();
    const input = pick<HTMLTextAreaElement>(root, ".chat__input");
    input.value = "Keep this draft";
    input.dispatchEvent(new Event("input"));
    await pressRemove();
    expect(root.querySelector(".confirm-dialog__lead")?.textContent).toContain("lose 1 unsent message.");
    await press(`.confirm-dialog__button:not(${CONFIRM})`);
    expect(root.querySelector(".chat__input")).toBe(input);
    expect(input.value).toBe("Keep this draft");
  });

  it("requires another confirmation if a message was queued while Remove was open", async () => {
    const queued: { preview: string }[] = [];
    const { root, pressRemove, press, removals } = await removableChat(queued);
    await pressRemove();
    expect(root.querySelector(".confirm-dialog__lead")).toBeNull();
    queued.push({ preview: "From another device" });
    pick(root, CONFIRM).click();
    await settle();
    expect(removals()).toHaveLength(0);
    expect(root.querySelector(".confirm-dialog__lead")?.textContent).toContain("lose 1 unsent message.");
    pick(root, CONFIRM).click();
    await settle();
    expect(removals()).toHaveLength(0);
    await new Promise((resolve) => setTimeout(resolve, NEW_CARD_HOLD_MS + 20));
    queued.pop();
    await press(CONFIRM);
    expect(removals()).toHaveLength(1);
  });

  it("warns about queued messages and the open Chat draft before removal and keeps both on cancel", async () => {
    const { root, pressRemove, press, removals } = await removableChat([{ preview: "One" }, { preview: "Two" }]);
    await pressRemove();
    expect(root.querySelector(".confirm-dialog__lead")?.textContent).toContain("lose 2 unsent messages.");
    await press(`.confirm-dialog__button:not(${CONFIRM})`);
    const input = pick<HTMLTextAreaElement>(root, ".chat__input");
    input.value = "Also check the logs";
    input.dispatchEvent(new Event("input"));
    await pressRemove();
    expect(root.querySelector(".confirm-dialog__lead")?.textContent)
      .toBe("You’ll lose 2 unsent messages and your draft. Copy anything you need first.");
    await press(`.confirm-dialog__button:not(${CONFIRM})`);
    expect(root.querySelector<HTMLTextAreaElement>(".chat__input")?.value).toBe("Also check the logs");
    expect(removals()).toHaveLength(0);
  });

  it("removes an agent from the row menu after the confirmation", async () => {
    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, approvalBiometric: false });
    removableRow();
    const { root, row, pressRemove, press, removals: all } = await openRemovable();
    const before = all().length;
    const removals = () => all().slice(before);

    await pressRemove();
    expect(root.querySelector(".confirm-dialog__lead")).toBeNull();
    await press(`.confirm-dialog__button:not(${CONFIRM})`);
    expect(removals()).toEqual([]);

    // The computer's refusal is said, and the row stays.
    refuseNextAgentRemove = "source_retained";
    await pressRemove();
    await press(CONFIRM);
    expect(root.textContent).toContain(t("agentRemove.refused.sourceRetained"));
    expect(row()).toBeDefined();

    await pressRemove();
    await press(CONFIRM);
    expect(removals()).toHaveLength(2);
    expect(removals()[1]?.args).toMatchObject({ id: HUB_ID, input: { agentId: "agent-dead-1" } });
    expect(root.querySelector(".toast--neutral")?.textContent).toBe(t("agentRemove.done"));
    expect(row()).toBeUndefined();
  });

  it("removes nothing when the owner check after the confirmation does not pass", async () => {
    // This phone has no way to check its owner, and the check is on by default.
    removableRow();
    const { row, pressRemove, press, removals } = await openRemovable();
    const before = removals().length;
    await pressRemove();
    await press(CONFIRM);
    expect(removals()).toHaveLength(before);
    expect(row()).toBeDefined();
  });

  it("keeps the open terminal's details when the Host answers after its computer", async () => {
    const { ipc } = await import("./ipc");
    const account = { user: "dev", host_key_fingerprints: ["key"] };
    const host = { ...hubRow(), id: "server", account };
    hubRows = [hubRow(), host];
    let answer!: () => void;
    const pending = new Promise<void>((resolve) => { answer = resolve; });
    const reset = Date.now() + 3_600_000;
    const probe = vi.spyOn(ipc, "hubOpen").mockImplementation(async (id) => {
      if (id === host.id) await pending;
      const computer = id === HUB_ID;
      return {
        ...hubProbe(), id, agent_spawn: undefined,
        boxes: computer ? [{ ...account, box_id: "build" }] : [],
        layout: computer ? {
          desktop_order: ["Main"],
          placements: { shared: { desktop: "Main", project: "Tools", branch: "feature", order: 0 } },
        } : null,
        sessions: [{
          ...remoteSession(), session_id: "shared", session_name: "Builder",
          box_id: computer ? "build" : "this-laptop", box_label: "Build",
          presentation: computer ? { displayState: "error", limitResetsAtMs: reset } : undefined,
        }],
      };
    });
    const status = vi.spyOn(ipc, "hubGitStatus").mockImplementation(() => new Promise(() => {}));
    try {
      const root = await openAllSessions();
      pick(root, '[data-session-id="shared"]').click();
      await settle();
      const before = pick(root, ".session__detail").textContent;
      expect(before).toContain("Main · Tools");
      answer();
      await settle();
      pick(root, ".tray__toggle--history").click();
      await settle();
      expect(pick(root, ".session__detail").textContent).toBe(before);
      pick(root, ".session__icon--connection").click();
      await settle();
      expect(status).toHaveBeenCalledWith(HUB_ID, "shared", "changes");
      expect(pick(root, ".scm__branch-name").textContent).toBe("feature");
    } finally {
      answer();
      probe.mockRestore();
      status.mockRestore();
    }
  });

  it("switches boxes in the sidebar and leaves the other terminal open after removal", async () => {
    const { ipc } = await import("./ipc");
    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, approvalBiometric: false });
    const boxes = ["Alpha", "Beta"].map((box_id) => ({ box_id, user: "dev", host_key_fingerprints: [box_id] }));
    const hosts = boxes.map((account) => ({ ...hubRow(), id: account.box_id, account }));
    hubRows = [hubRow(), ...hosts];
    const probe = vi.spyOn(ipc, "hubOpen").mockImplementation(async (id) => ({
      ...hubProbe(), id, agent_spawn: undefined, boxes: id === HUB_ID ? boxes : [],
      sessions: boxes.filter(({ box_id }) => id === HUB_ID || id === box_id).map(({ box_id }) => ({
        ...remoteSession(), session_id: "shared", session_name: box_id, box_label: box_id,
        box_id: id === HUB_ID ? box_id : "this-laptop",
        presentation: id === HUB_ID ? { displayState: "working" as const, agentId: box_id, removable: true } : undefined,
      })),
    }));
    try {
      const root = await openAllSessions();
      const row = (name: string) => [...root.querySelectorAll<HTMLButtonElement>(".work-row__open")]
        .find((node) => node.textContent?.includes(name));
      row("Alpha")?.click();
      await settle();
      row("Beta")?.click();
      await settle();
      expect(pick(root, ".session .session__title").textContent).toBe("Beta");
      await holdRow(row("Alpha"));
      [...root.querySelectorAll<HTMLButtonElement>(".row-menu__item")]
        .find((item) => item.textContent === t("agentRemove.action"))?.click();
      await settle();
      pick(root, CONFIRM).click();
      await settle();
      expect(root.querySelector(".confirm-dialog")).toBeNull();
      expect(invocations.filter(({ command }) => command === "hub_remove_agent").pop()?.args)
        .toMatchObject({ id: HUB_ID, input: { agentId: "Alpha" } });
      expect(pick(root, ".session .session__title").textContent).toBe("Beta");
    } finally {
      probe.mockRestore();
    }
  });

  it("keeps placement, reset time and attach errors with the selected Work row", async () => {
    const { ipc } = await import("./ipc");
    const server = { ...hubRow(), id: "other", account: { user: "dev", host_key_fingerprints: ["key"] } };
    hubRows = [hubRow(), server];
    const reset = Date.now() + 3_600_000;
    const { recoveryText } = await import("./agentRowText");
    const limit = recoveryText({ limitResetsAtMs: reset }, Date.now());
    const probe = vi.spyOn(ipc, "hubOpen").mockImplementation(async (id) => ({
      ...hubProbe(), id, agent_spawn: undefined,
      layout: id === HUB_ID ? {
        desktop_order: ["Main"],
        placements: { shared: { desktop: "Main", project: "Tools", branch: "feature", order: 0 } },
      } : null,
      sessions: [{
        ...remoteSession(), session_id: "shared", session_name: id === HUB_ID ? "Local" : "Copy",
        box_id: "this-laptop", box_label: "Box",
        presentation: id === HUB_ID ? { displayState: "error", limitResetsAtMs: reset } : undefined,
      }],
    }));
    try {
      const root = await openAllSessions();
      const row = (name: string) => [...root.querySelectorAll<HTMLButtonElement>(".work-row__open")]
        .find((node) => node.textContent?.includes(name));
      const info = async (name: string) => {
        await holdRow(row(name));
        [...root.querySelectorAll<HTMLButtonElement>(".row-menu__item")]
          .find((item) => item.textContent === t("sessionInfo.action"))?.click();
        await settle();
        const sheet = pick(root, ".session-info");
        sheet.click();
        await settle();
        return (id: string) => sheet.querySelector(`[data-fact="${id}"] dd`)?.textContent;
      };
      const open = async (name: string) => {
        row(name)?.click();
        await settle();
        const detail = pick(root, ".session__detail").textContent;
        pick(root, ".session__back").click();
        await settle();
        return detail;
      };
      refuseWritableAttach = true;
      expect(await open("Local")).toBe(`${limit} · Main · Tools`);
      const copy = await info("Copy");
      expect.soft(copy("branch")).toBeUndefined();
      expect.soft(copy("lastError")).toBeUndefined();
      refuseWritableAttach = false;
      const detail = await open("Copy");
      expect.soft(detail).not.toContain(limit);
      expect.soft(detail).not.toContain("Tools");
      expect.soft(detail).not.toContain("feature");
      const local = await info("Local");
      expect(local("branch")).toBe("feature");
      expect(local("lastError")).toContain("Another client controls");
    } finally {
      refuseWritableAttach = false;
      probe.mockRestore();
    }
  });

  it("shows why the last attach was refused until a controlling attach succeeds", async () => {
    pairedLaptop();
    refuseWritableAttach = true;
    const root = await openAllSessions();
    const liveRow = () =>
      [...root.querySelectorAll<HTMLButtonElement>(".work-row__open")].find((node) =>
        node.textContent?.includes("배선"),
      );
    const lastError = async (): Promise<string | null | undefined> => {
      await holdRow(liveRow());
      await settle();
      [...root.querySelectorAll<HTMLButtonElement>(".row-menu__item")]
        .find((item) => item.textContent === t("sessionInfo.action"))?.click();
      await settle();
      const value = root.querySelector('.session-info [data-fact="lastError"] dd')?.textContent;
      root.querySelector<HTMLElement>(".session-info")?.click();
      await settle();
      return value;
    };
    const leaveTerminal = async (): Promise<void> => {
      pick(root, ".session__header .icon-tap").click();
      await settle();
    };

    liveRow()?.click();
    await settle();
    await leaveTerminal();
    expect(await lastError()).toContain("Another client controls this Hmux session");

    refuseWritableAttach = false;
    liveRow()?.click();
    await settle();
    await leaveTerminal();
    expect(await lastError()).toBeUndefined();
  });

  it("opens a formerly offline session after a successful refresh", async () => {
    pairedLaptop();
    const root = await openAllSessions();
    hubUnreachable = true;
    await pullDown(root);

    const before = invocations.filter((entry) => entry.command === "attach_hub_session").length;
    hubUnreachable = false;
    await pullDown(root);
    const row = [...root.querySelectorAll<HTMLButtonElement>(".work-row__open")]
      .find((node) => node.textContent?.includes("배선"));
    expect(row?.disabled).toBe(false);
    row?.click();
    await settle();
    await settle();

    expect(invocations.filter((entry) => entry.command === "attach_hub_session")).toHaveLength(before + 1);
  });

  it("노트북이 중간에 꺼지면 로컬 줄만 비활성이고 SSH 줄은 계속 열린다", async () => {
    pairedLaptop();
    const root = await openAllSessions();
    hubUnreachable = true;
    // 홈에는 보이는 새로고침 버튼이 없다 — 목록을 끌어내리는 것이 다시 묻는
    // 길이다. 끌기를 쓸 수 없는 사람을 위한 같은 동작은 아래 시험이 잡는다.
    await pullDown(root);

    const local = [...root.querySelectorAll<HTMLButtonElement>(".work-row__open")].find((row) =>
      row.textContent?.includes("배선"),
    );
    expect(local?.disabled).toBe(true);
    expect(root.querySelector(".project--offline")).toBeNull();
    expect(root.querySelector(".project__state--retry")).toBeNull();

    local?.click();
    await settle();
    expect(root.querySelector(".toast")).toBeNull();
    expect(root.querySelector(".work-foot")).not.toBeNull();

    // The server's SSH row keeps opening whatever the laptop does.
    const server = [...root.querySelectorAll<HTMLButtonElement>(".work-row__open")].find((row) =>
      row.textContent?.includes("lab"),
    );
    expect(server?.disabled).toBe(false);
  });

  /**
   * 2026-08-12 에 실제로 밟은 것. 사이드바가 빈 노트북에 붙으면 세션은 99개가
   * 오는데 자리는 0개다. 그때 "실행 중인 세션이 없습니다" 라고 쓰면 그건
   * 거짓말이고, 사용자는 에이전트가 전부 죽은 줄 안다. The Work list seats no
   * Space, so it lists them all.
   */
  it("lists the sessions a computer's sidebar placed nowhere", async () => {
    hubRows = [hubRow()];
    // 데스크탑은 있는데 아무 세션도 올려두지 않은 사이드바.
    hubLayouts = { [HUB_ID]: { placements: {}, desktop_order: ["Main"] } };
    censusReports = [
      {
        server_id: "lab",
        server_label: "Loopback lab",
        outcome: { state: "listed", sessions: [remoteSession()] },
      },
    ];

    const root = await openAllSessions();

    expect(root.textContent).not.toContain(t("실행 중인 세션이 없습니다"));
    const names = [...root.querySelectorAll(".work-row__name")].map((node) => node.textContent);
    expect(names).toEqual(expect.arrayContaining(["배선", "lab"]));
  });

  /**
   * 노트북을 한 번도 페어링하지 않은 사람에게는 데스크탑이라는 것이 없다. 그
   * 화면에서 묶음별로 그리려 들면 모든 줄이 자리 없음으로 떨어져 빈 화면이 된다.
   */
  it("묶음을 모르면 예전처럼 한 줄씩 그린다", async () => {
    censusReports = [
      {
        server_id: "lab",
        server_label: "Loopback lab",
        outcome: { state: "listed", sessions: [remoteSession()] },
      },
    ];

    const root = await openAllSessions();

    expect(root.querySelectorAll(".tab")).toHaveLength(0);
    expect(root.querySelectorAll(".project__header")).toHaveLength(0);
    expect(root.textContent).toContain("lab");
  });
});

/**
 * 설정 › 호스트 — 상세, 키 화면, 지문 없는 예전 항목, 페어링된 호스트의 제거.
 *
 * 호스트 상세는 저장된 상자 한 대에 대한 사실의 화면이고, 키 화면은 그 상자가
 * 신뢰해야 하는 공개 키와 이 폰이 들고 있는 개인키 슬롯이다. 둘 다 그 상자의
 * 저장된 키가 유일한 권위다 — 화면은 읽어서 보여 줄 뿐 두 번째 사본을 두지 않는다.
 */
describe("설정 › 호스트", () => {
  beforeEach(() => {
    invocations.length = 0;
    censusReports = [];
  });

  async function openDetail(): Promise<HTMLElement> {
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    pick(root, ".settings__host").click();
    pick(root, ".host-settings__list-row").click();
    await settle();
    return root;
  }

  it("keeps Work after a group tap during session creation", async () => {
    hubRows = [hubRow()];
    createRefusal = false;
    const root = await openDetail();
    pick(root, ".host-settings__start").click();
    tapGroup();
    await settle();
    const calls = invocations.map((entry) => entry.command);
    expect(calls).toContain("ssh_create_session");
    expect(calls).not.toContain("attach_session");
    expect(root.querySelector(".work-search")).not.toBeNull();
  });

  it("호스트 상세에서 SSH 키 화면에 들어간다", async () => {
    const root = await openDetail();
    pick(root, ".host-settings__keys").click();
    await settle();

    expect(root.querySelector(".host-keys")).not.toBeNull();
    expect(pick(root, ".host-keys .banner--warn").textContent).toBe(sshKeyStorageNotice());
    expect(root.querySelectorAll("textarea")).toHaveLength(2);
    expect(pick(root, ".host-keys__public-key").textContent).toBe(PUBLIC_KEY_LINE);
  });

  it("공개 키를 읽지 못하면 키 화면이 그 이유를 말한다", async () => {
    failPublicKey = true;
    const root = await openDetail();
    pick(root, ".host-settings__keys").click();
    await settle();

    expect(root.querySelector(".host-keys__public-key")).toBeNull();
    expect(pick(root, ".host-keys__public-key-failure").textContent).toContain("저장된 키가 없습니다");
  });

  it("붙여넣은 개인키를 그 서버의 연결용 슬롯에 저장한다", async () => {
    const privateKeyPem =
      "-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n-----END OPENSSH PRIVATE KEY-----";
    const root = await openDetail();
    pick(root, ".host-settings__keys").click();
    await settle();

    const attach = root.querySelector<HTMLTextAreaElement>("textarea");
    if (!attach) throw new Error("no attach textarea");
    attach.value = privateKeyPem;
    attach.dispatchEvent(new Event("input", { bubbles: true }));
    pick(root, ".host-keys__save").click();
    await settle();

    expect(invocations).toContainEqual({
      command: "save_identity",
      args: { serverId: "lab", role: "attach", privateKeyPem },
    });
    expect(root.querySelector<HTMLTextAreaElement>("textarea")?.value).toBe("");
    expect(root.querySelector(".host-keys__stored")?.textContent).toBe(
      t("등록됨 — 새로 붙여넣으면 대체됩니다"),
    );
  });

  /**
   * The line on screen is the public half of the key the phone dials with.
   * After a replacement is saved the old line — and its 복사됨 — must go: the
   * one the person pastes into authorized_keys next has to be the new key's.
   */
  it("연결용 키를 저장하면 공개 키를 다시 읽어 새 줄을 보여 준다", async () => {
    const root = await openDetail();
    pick(root, ".host-settings__keys").click();
    await settle();
    pick(root, ".host-keys__copy").click();
    await settle();
    expect(pick(root, ".host-keys__copy").textContent).toBe(t("복사됨"));

    const attach = root.querySelector<HTMLTextAreaElement>("textarea");
    if (!attach) throw new Error("no attach textarea");
    attach.value = "-----BEGIN OPENSSH PRIVATE KEY-----\nnew\n-----END OPENSSH PRIVATE KEY-----";
    attach.dispatchEvent(new Event("input", { bubbles: true }));
    pick(root, ".host-keys__save").click();
    await settle();

    const reads = invocations.filter((entry) => entry.command === "server_public_key");
    expect(reads).toHaveLength(2);
    expect(pick(root, ".host-keys__public-key").textContent).toBe(REPLACED_PUBLIC_KEY_LINE);
    expect(pick(root, ".host-keys__copy").textContent).toBe(t("복사"));
  });

  /**
   * A key picked from the system picker is a draft like a pasted one: it has
   * to land in the textarea and arm 키 저장, or the pick did nothing anybody
   * can see and the next keystroke silently replaces it.
   */
  it("키 파일을 고르면 그 키가 칸에 서고 저장할 수 있다", async () => {
    pickedPath = "/Users/me/.ssh/id_ed25519";
    const root = await openDetail();
    pick(root, ".host-settings__keys").click();
    await settle();
    expect((pick(root, ".host-keys__save") as HTMLButtonElement).disabled).toBe(true);

    pick(root, ".host-keys__pick").click();
    await settle();

    expect(invocations).toContainEqual({
      command: "read_ssh_private_key",
      args: { path: "/Users/me/.ssh/id_ed25519" },
    });
    expect(root.querySelector<HTMLTextAreaElement>("textarea")?.value).toBe(PICKED_PRIVATE_KEY_PEM);
    expect((pick(root, ".host-keys__save") as HTMLButtonElement).disabled).toBe(false);

    pick(root, ".host-keys__save").click();
    await settle();
    expect(invocations).toContainEqual({
      command: "save_identity",
      args: { serverId: "lab", role: "attach", privateKeyPem: PICKED_PRIVATE_KEY_PEM },
    });
  });

  // The host check fired by the detail lands after the person has moved on to
  // the keys screen and started pasting. Its redraw must not eat the paste —
  // which is why the drafts live in state rather than in the textarea alone.
  it("확인 응답이 늦게 와도 붙여넣던 키는 남는다", async () => {
    holdServerDiscovery = true;
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    pick(root, ".settings__host").click();
    pick(root, ".host-settings__list-row").click();
    await settle();
    pick(root, ".host-settings__keys").click();
    await settle();

    const attach = root.querySelector<HTMLTextAreaElement>("textarea");
    if (!attach) throw new Error("no attach textarea");
    attach.value = "-----BEGIN OPENSSH";
    attach.dispatchEvent(new Event("input", { bubbles: true }));
    releaseServerDiscovery?.(false);
    await settle();

    expect(root.querySelector<HTMLTextAreaElement>("textarea")?.value).toBe("-----BEGIN OPENSSH");
  });

  /**
   * A row without a pin came from a hand-edited file — the phone never writes
   * one. The screen says why it cannot connect, skips the 5 s retry loop that
   * would only ever fail, and still lets an edit through: refusing the save
   * would leave the entry in a state nothing can fix.
   */
  it("지문이 없는 예전 호스트도 저장되고 그 이유가 화면에 있다", async () => {
    serverRows = [serverRow({ host_key_fingerprint: "", paired: false })];
    const root = await openDetail();

    expect(pick(root, ".host-settings__status--unpinned").textContent).toBe(
      t("호스트 키 지문이 없어 연결할 수 없습니다"),
    );
    expect(root.querySelector(".host-settings__retry")).toBeNull();
    expect(invocations.some((entry) => entry.command === "discover_sessions")).toBe(false);

    const port = root.querySelector<HTMLInputElement>('[name="port"]');
    if (!port) throw new Error("host port input missing");
    port.value = "2222";
    port.dispatchEvent(new Event("input", { bubbles: true }));
    pick(root, ".host-settings__save").click();
    await settle();

    const saved = invocations.find((entry) => entry.command === "save_server")?.args.entry as
      | ReturnType<typeof serverRow>
      | undefined;
    expect(saved?.id).toBe("lab");
    expect(saved?.port).toBe(2222);
    expect(saved?.host_key_fingerprint).toBe("");
  });

  it("모양이 틀린 지문은 배너로 말한다", async () => {
    serverRows = [serverRow({ host_key_fingerprint: "MD5:xx" })];
    const root = await openDetail();

    const port = root.querySelector<HTMLInputElement>('[name="port"]');
    if (!port) throw new Error("host port input missing");
    port.value = "2222";
    port.dispatchEvent(new Event("input", { bubbles: true }));
    pick(root, ".host-settings__save").click();
    await settle();

    expect(pick(root, ".toast--destructive").textContent).toContain(
      t("지문은 SHA256:로 시작하는 값이어야 합니다"),
    );
    expect(invocations.some((entry) => entry.command === "save_server")).toBe(false);
  });

  it("페어링된 호스트 제거는 확인을 거친다", async () => {
    const root = await openDetail();
    pick(root, ".host-settings__remove").click();
    await settle();

    expect(root.querySelector(".confirm-dialog")).not.toBeNull();
    pick(root, ".confirm-dialog__button").click();
    await settle();
    expect(root.querySelector(".confirm-dialog")).toBeNull();
    expect(root.querySelector(".host-settings__form")).not.toBeNull();
    expect(invocations.some((entry) => entry.command === "delete_server")).toBe(false);
    expect(document.activeElement?.classList.contains("host-settings__remove")).toBe(true);

    pick(root, ".host-settings__remove").click();
    await settle();
    pick(root, ".confirm-dialog__button--confirm").click();
    await settle();
    expect(invocations.some((entry) => entry.command === "delete_server")).toBe(true);
    expect(root.querySelector(".host-settings__body--list")).not.toBeNull();
  });

  it("페어링되지 않은 호스트는 바로 지운다", async () => {
    serverRows = [serverRow({ paired: false })];
    const root = await openDetail();
    pick(root, ".host-settings__remove").click();
    await settle();

    expect(root.querySelector(".confirm-dialog")).toBeNull();
    expect(invocations.some((entry) => entry.command === "delete_server")).toBe(true);
  });

  it("기본 포트는 목록에서 :22 없이 보인다", async () => {
    serverRows = [serverRow({ port: 22 })];
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    pick(root, ".settings__host").click();

    expect(pick(root, ".host-settings__endpoint").textContent).toBe("kattpish@127.0.0.1");
    expect(root.textContent).not.toContain(":22");
  });

  it("설정 행의 요약은 호스트 수를 따라간다", async () => {
    // A computer keeps the home off the first-run screen with no hosts.
    hubRows = [hubRow()];
    serverRows = [];
    const none = await launch();
    pick(none, ".work-foot__settings").click();
    expect(settingsRow(none, "hosts").querySelector(".settings__row-detail")?.textContent).toBe(
      t("연결 없음"),
    );

    serverRows = [serverRow(), serverRow({ id: "two", label: "Zwei", host: "10.0.0.2" })];
    const two = await launch();
    pick(two, ".work-foot__settings").click();
    expect(settingsRow(two, "hosts").querySelector(".settings__row-detail")?.textContent).toBe(
      t("{host} 외 {count}", { host: "Loopback lab", count: 1 }),
    );
  });

  it("호스트 추가는 추가 화면을 열고 그 뒤로는 목록으로 돌아온다", async () => {
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    pick(root, ".settings__host").click();
    pick(root, ".host-settings__add").click();
    await settle();

    expect(root.querySelector(".ssh-add")).not.toBeNull();
    pick(root, ".ssh-add .icon-tap").click();
    await settle();
    expect(root.querySelector(".host-settings__body--list")).not.toBeNull();
  });

  it("답하지 못한 호스트는 목록에서 연결 안 됨을 단다", async () => {
    censusReports = [
      {
        server_id: "lab",
        server_label: "Loopback lab",
        outcome: { state: "unreachable", code: "x", detail: "y" },
      },
    ];
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    pick(root, ".settings__host").click();

    expect(root.querySelector(".host-settings__offline")).not.toBeNull();
  });
});

/**
 * 설정 › 컴퓨터 — 짝지은 컴퓨터를 이 폰에서 잊는다.
 *
 * 잊기는 이 폰의 줄과 그 컴퓨터가 준 묶음만 지운다. 그 컴퓨터가 넣어 준 SSH
 * 호스트는 남는다 — 서버 항목에는 어느 컴퓨터가 넣었는지가 없어서 골라 지울 수
 * 없고, 대화상자가 그 사실을 그대로 말한다. 해지는 노트북에서 한다.
 */
describe("설정 › 컴퓨터", () => {
  beforeEach(() => {
    invocations.length = 0;
    censusReports = [];
    hubRows = [
      hubRow(),
      { ...hubRow(), id: `${HUB_ID}-2`, box_label: "작업실", endpoint: "192.168.0.13:47821" },
    ];
  });

  async function openComputers(): Promise<HTMLElement> {
    const root = await launch();
    pick(root, ".work-foot__settings").click();
    settingsRow(root, "computers").click();
    await settle();
    return root;
  }

  it("keeps servers granted by a paired computer out of Settings Computers", async () => {
    const granted = { ...serverRow(), granted_by: [HUB_ID] };
    serverRows = [granted];
    const root = await openComputers();
    const names = [...root.querySelectorAll(".host-settings__row-name")].map(row => row.textContent);
    expect(names).toEqual(["맥북", "작업실"]);
  });

  it("설정의 컴퓨터 행은 호스트 위에 서고 짝지은 컴퓨터를 요약한다", async () => {
    const root = await launch();
    pick(root, ".work-foot__settings").click();

    const rows = [...root.querySelectorAll<HTMLElement>(".settings__row")].map(
      (row) => row.dataset.row,
    );
    expect(rows.indexOf("computers")).toBeLessThan(rows.indexOf("hosts"));
    expect(
      settingsRow(root, "computers").querySelector(".settings__row-detail")?.textContent,
    ).toBe(t("{host} 외 {count}", { host: "맥북", count: 1 }));
  });

  it.each([false, true])("keeps Work after a group tap during Forget (refused %s)", async (refused) => {
    rejectHubForget = refused;
    const root = await openComputers();
    pick(root, ".host-settings__forget").click();
    pick(root, ".confirm-dialog__button--confirm").click();
    tapGroup(`${HUB_ID}-2`);
    await settle();
    expect(hubRows.some((row) => row.id === HUB_ID)).toBe(refused);
    expect(root.querySelector(".work-search")).not.toBeNull();
  });

  it("설정 › 컴퓨터의 잊기는 확인 뒤 hub_forget 을 부르고 그 컴퓨터만 지운다", async () => {
    const root = await openComputers();
    expect(root.querySelectorAll(".host-settings__forget")).toHaveLength(2);

    pick(root, ".host-settings__forget").click();
    await settle();
    const dialog = pick(root, '[role="alertdialog"]');
    expect(dialog.textContent).toContain("맥북");
    pick(root, ".confirm-dialog__button--confirm").click();
    await settle();

    const calls = invocations.map((entry) => entry.command);
    const forget = calls.indexOf("hub_forget");
    expect(invocations[forget]).toEqual({ command: "hub_forget", args: { id: HUB_ID } });
    expect(calls.indexOf("hub_list", forget)).toBeGreaterThan(forget);
    // #660: the computers still paired get the epoch the forget raised.
    expect(calls.indexOf("sync_push_notifications", forget)).toBeGreaterThan(forget);
    expect(root.querySelector(".confirm-dialog")).toBeNull();
    const left = [...root.querySelectorAll(".host-settings__row-name")].map((name) => name.textContent);
    expect(left).toEqual(["작업실"]);
  });

  /** #1246: phones reach a relay computer only through the relay, and a
   *  computer whose backend hosts the hub names port 0. */
  it("설정 › 컴퓨터는 릴레이로 닿는 컴퓨터의 주소를 적지 않는다", async () => {
    hubRows = [
      { ...hubRow(), endpoint: "192.168.0.12:0" },
      { ...hubRow(), id: `${HUB_ID}-2`, box_label: "작업실", relay_offered: false },
    ];
    const root = await openComputers();

    const lines = [...root.querySelectorAll(".host-settings__endpoint")].map((line) => line.textContent);
    expect(lines).toEqual([
      t("밖에서도 연결됩니다"),
      `${hubRow().endpoint} · ${t("인터넷 릴레이가 없습니다 · 다시 페어링하세요")}`,
    ]);
    expect(root.textContent).not.toContain(":0");
  });

  it("잊기를 취소하면 아무것도 부르지 않는다", async () => {
    const root = await openComputers();
    pick(root, ".host-settings__forget").click();
    await settle();
    pick(root, ".confirm-dialog__button").click();
    await settle();

    expect(root.querySelector(".confirm-dialog")).toBeNull();
    expect(invocations.some((entry) => entry.command === "hub_forget")).toBe(false);
    expect(root.querySelectorAll(".host-settings__forget")).toHaveLength(2);
    expect(document.activeElement?.classList.contains("host-settings__forget")).toBe(true);
  });

  // Focus returns to the 잊기 that opened the dialog — the second row's, when
  // that is the one pressed — not to whichever comes first in the list.
  it("두 번째 컴퓨터의 잊기를 취소하면 그 행의 잊기로 돌아간다", async () => {
    const root = await openComputers();
    const second = root.querySelectorAll<HTMLButtonElement>(".host-settings__forget")[1];
    if (!second) throw new Error("two forget buttons expected");
    second.click();
    await settle();
    pick(root, ".confirm-dialog__button").click();
    await settle();

    const buttons = [...root.querySelectorAll<HTMLButtonElement>(".host-settings__forget")];
    expect(buttons).toHaveLength(2);
    expect(document.activeElement).toBe(buttons[1]);
  });

  it("hub_forget 이 실패하면 컴퓨터가 남고 배너가 말한다", async () => {
    rejectHubForget = true;
    const root = await openComputers();
    pick(root, ".host-settings__forget").click();
    await settle();
    pick(root, ".confirm-dialog__button--confirm").click();
    await settle();

    expect(root.querySelectorAll(".host-settings__forget")).toHaveLength(2);
    expect(pick(root, ".toast--destructive").textContent).toContain("store locked");
  });

  it("마지막 컴퓨터를 잊으면 홈이 첫 화면으로 돌아간다", async () => {
    serverRows = [];
    hubRows = [hubRow()];
    const root = await openComputers();
    pick(root, ".host-settings__forget").click();
    await settle();
    pick(root, ".confirm-dialog__button--confirm").click();
    await settle();

    expect(root.textContent).toContain(t("짝지은 컴퓨터가 없습니다"));
    pick(root, ".host-settings .icon-tap").click();
    pick(root, ".settings .icon-tap").click();
    expect(root.querySelector(".first-run")).not.toBeNull();
  });

  // The census that was already asking that computer must not put its
  // sessions back when the answer lands — the forget bumps the epoch.
  it("인구조사가 도는 중에 잊은 컴퓨터는 답이 와도 돌아오지 않는다", async () => {
    hubRows = [hubRow()];
    holdHubOpen = true;
    const root = await openComputers();
    pick(root, ".host-settings__forget").click();
    await settle();
    pick(root, ".confirm-dialog__button--confirm").click();
    await settle();

    releaseHubOpen?.();
    await settle();
    pick(root, ".host-settings .icon-tap").click();
    pick(root, ".settings .icon-tap").click();
    expect(root.textContent).not.toContain("배선");
    expect(root.textContent).not.toContain("맥북");
  });
});

it("does not refresh the Home catalog or replace terminal input while the terminal is open", async () => {
  hubRows = [hubRow()];
  censusReports = [];
  refuseWritableAttach = false;
  const root = await openTerminal();
  const input = root.querySelector<HTMLTextAreaElement>(".tray__box");
  expect(input).not.toBeNull();
  if (!input) return;
  input.focus();
  const terminal = root.querySelector(".terminal");
  const before = invocations.filter((call) => call.command === "hub_open").length;
  vi.useFakeTimers();
  try {
    window.dispatchEvent(new Event("pageshow"));
    await vi.advanceTimersByTimeAsync(60_000);
    expect(invocations.filter((call) => call.command === "hub_open")).toHaveLength(before);
    expect(root.querySelector(".terminal")).toBe(terminal);
    expect(root.querySelector(".tray__box")).toBe(input);
    expect(document.activeElement).toBe(input);
  } finally {
    vi.useRealTimers();
  }
});

describe("watchingBecause", () => {
  /**
   * 이 문장은 세션 화면의 읽기 전용 줄에 들어간다. 원래 이 자리에는 위쪽
   * 빨간 배너로 `Hmux Host refused attach (ControllerConflict): …
   * (hmux_controller_conflict)` 가 그대로 떴다 — 세션은 **열렸는데** 열리지
   * 않은 것처럼 읽히고, 어휘도 이 앱의 것이 아니었다.
   */
  it("남이 잡고 있는 것과 보기 전용으로 짝지어진 것을 갈라 말한다", async () => {
    const { watchingBecause } = await import("./app");

    expect(
      watchingBecause(
        "Hmux Host refused attach (ControllerConflict): … (hmux_controller_conflict)",
      ),
    ).toBe("Watch-only — someone else is typing");

    expect(
      watchingBecause(
        "Hmux Host refused attach (AuthorizationDenied): … (hmux_authorization_denied)",
      ),
    ).toBe("Watch-only — this connection was paired for watching");
  });

  /** 모르는 코드는 지어내지 않고 원문을 남긴다. */
  it("모르는 거절은 원문을 들고 간다", async () => {
    const { watchingBecause } = await import("./app");

    expect(watchingBecause("Hmux Host refused attach (ReplayGap): … (hmux_replay_gap)")).toContain(
      "hmux_replay_gap",
    );
  });

  /** 이유를 모르면 아무 말도 만들지 않는다 — 그 줄은 역할만 말한다. */
  it("이유가 없으면 문장을 만들지 않는다", async () => {
    const { watchingBecause } = await import("./app");

    expect(watchingBecause(undefined)).toBeUndefined();
  });
});

describe("입장 모션 (#851)", () => {
  beforeEach(() => {
    hubRows = [hubRow()];
    censusReports = [];
  });

  it("a sheet enters with motion on the render it opens and stands still when rebuilt", async () => {
    const root = await launch();
    pick(root, ".work-foot__computers").click();
    await settle();
    const sheet = root.querySelector(".sheet");
    expect(sheet?.classList.contains("motion-enter")).toBe(true);

    // Home asks its computers again, and the render that follows rebuilds
    // the tree with the sheet still open: a new node, and no second entrance.
    pick(root, ".home__refresh").click();
    await settle();
    const rebuilt = root.querySelector(".sheet");
    expect(rebuilt).not.toBeNull();
    expect(rebuilt).not.toBe(sheet);
    expect(rebuilt?.classList.contains("motion-enter")).toBe(false);
  });

  it("the view fades in only when the screen changes", async () => {
    const root = await launch();
    expect(root.querySelector(".view")?.classList.contains("motion-screen")).toBe(false);
    pick(root, ".work-row__open").click();
    await settle();
    expect(root.querySelector(".view")?.classList.contains("motion-screen")).toBe(true);
  });
});
