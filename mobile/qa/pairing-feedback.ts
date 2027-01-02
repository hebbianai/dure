/**
 * Actual mobile app with disposable IPC fixtures; no camera, pairing or network operations.
 *
 * `?lang=en|ko|auto` picks the language (`auto` follows the device's). `?code=spent|unlisted|outdated`
 * pastes a one-time computer code and presses Connect on its confirm screen: the computer no
 * longer takes the code, or it pairs and then cannot be reached for its session list, or it
 * pairs and lists its sessions in a newer format than this version reads. `?code=online|offline`
 * pastes an online pairing QR, or an offline one and pairs with its code, and the phone's secure
 * store does not keep the key (the `identity_not_kept` error Rust gives for both).
 * `?code=host` pastes a full Host's own hub's code and stays on its confirm screen, which names
 * the account the phone will reach there (#2247); `&long=1` gives the Host and the account long
 * names. `?code=forget-host` opens Settings › Computers with that Host paired beside the computer
 * and asks to forget the Host.
 * `?code=every-server|one-failed|several-failed` pairs with a computer, then reads
 * the servers that arrived with its next list.
 * `?code=read-failed` cannot read the saved computers and has no SSH servers.
 */
import "../src/styles.css";
import { mockIPC } from "@tauri-apps/api/mocks";
import { startApp } from "../src/app";
import { DEFAULT_SETTINGS_PREFERENCES, saveSettingsPreferences } from "../src/settingsPreferences";

const query = new URLSearchParams(location.search);
const code = query.get("code");
const lang = query.get("lang");
const long = query.get("long") === "1";
const serverCase = code === "every-server" || code === "one-failed" || code === "several-failed";
const root = document.querySelector<HTMLElement>("#app")!;

saveSettingsPreferences({
  ...DEFAULT_SETTINGS_PREFERENCES,
  language: lang === "ko" || lang === "auto" ? lang : "en",
  notifications: "off",
});
const computer = {
  id: "SHA256:q0m3Vd0bq1Uo9c6yR2pX7tLw8sZkJ4nHfEaGvYiTbMs",
  box_label: serverCase ? (lang === "ko" ? "디자인 스튜디오의 작업용 MacBook Pro" : "Design Studio MacBook Pro") : "Studio Mac",
  endpoint: "192.168.0.12:0",
  relay_offered: true,
};
/** What a full Host's own hub's code says beside a computer's (`?code=host`). */
const host = {
  box_label: long ? "Build box in the basement rack, second shelf from the top" : "Build box",
  account: {
    user: long ? "continuous-integration-runner-for-the-platform-team" : "dev",
    host_key_fingerprints: ["SHA256:Nq7kRZQ9bBGrV1xTrDHCkQpn0hd0D2YBm2bVyGMyKdM"],
  },
};
const unlisted =
  code === "outdated"
    ? { code: "hub_phone_outdated", message: "Newer list format in QA" }
    : { code: "hub_unreachable", message: "Unreachable in QA" };
const keyNotKept = {
  code: "identity_not_kept",
  message: "keep the SSH key failed: the keychain refused (-26276); Reset device in Settings, then pair again",
};
/** The Host as the phone keeps it once paired (`?code=forget-host`). */
const pairedHost = {
  id: "SHA256:Zx0c8qXw1yS3r2l4vB6n7m9k8j7h6g5f4d3s2a1q0wE",
  endpoint: "build.example:0",
  relay_offered: true,
  ...host,
};
let paired = code === "forget-host";
const servers = (lang === "ko"
  ? ["서울 사무실의 모바일 앱 빌드", "테스트 자동화", "문서 미리보기", "디자인 검토"]
  : ["Seoul mobile application build runner", "Test automation", "Documentation preview", "Design review"]
).map((label, index) => ({
  id: `runner-${index}`, label, host: `runner-${index}.example`, port: 22, username: "dev",
  host_key_fingerprint: "SHA256:Nq7kRZQ9bBGrV1xTrDHCkQpn0hd0D2YBm2bVyGMyKdM",
  paired: true, has_attach_key: true, has_list_key: true, attach_key_confinement: "forced_command",
}));
const failed = code === "one-failed" ? 1 : code === "several-failed" ? 3 : 0;
let listed = false;
const catalog = {
  ...computer, device_label: "My phone", layout: null, layout_note: null,
  direct_pairing: null, direct_pairing_error: null, unreachable: [],
  sessions: servers.map(({ id, label }) => ({
    session_id: id, session_name: label, workspace_id: "studio", session_class: "standalone",
    lifecycle: "ready", provider_id: "codex", runner_principal: "dev", runner_instance: id,
    presentation: { displayState: "working" },
    channel_epoch: "1", host_instance_id: id, terminal_epoch: "1", capabilities: [], ready: true,
    box_id: `ssh:${id}`, box_label: label, launch_program: null,
  })),
};

mockIPC((command, args) => {
  switch (command) {
    case "list_servers": return { version: 3, servers: listed ? servers.slice(failed) : [] };
    case "take_session_census": return [];
    case "hub_list":
      if (code === "read-failed") throw new Error("storage file is unreadable");
      return paired ? [computer, ...(code === "forget-host" ? [pairedHost] : [])] : [];
    case "hub_open":
      if (!serverCase) throw unlisted;
      listed = true;
      return { ...catalog, host_labels_revision: 1, failed_servers: servers.slice(0, failed).map(({ id, label }) => ({ id, label })) };
    case "hub_layouts": return {};
    case "sync_push_notifications": return { supported: false, outcomes: [] };
    case "pairing_flow_for":
      return pairingFlowFor(String((args as { scanned?: string }).scanned));
    case "pairing_code_normalize": return String((args as { typed?: string }).typed).toUpperCase();
    case "pair_offline": throw keyNotKept;
    case "pair_from_scan":
      throw code === "online" ? keyNotKept : { code: "pairing_not_a_code", message: "Invalid pairing code" };
    case "hub_preview":
      return { ...computer, fingerprint: computer.id, ...(code === "host" ? host : {}) };
    case "hub_probe":
      if (serverCase) {
        paired = true;
        return { ...catalog, sent_server_key: true };
      }
      if (code !== "unlisted" && code !== "outdated") throw { code: "hub_offer_spent", message: "Spent pairing code" };
      paired = true;
      return {
        ...computer, device_label: "My phone", sessions: [], layout: null, layout_note: null,
        direct_pairing: null, direct_pairing_error: null, unreachable: [], list_error: unlisted,
      };
    case "plugin:barcode-scanner|check_permissions": return { camera: "granted" };
    case "plugin:barcode-scanner|scan": throw { message: "Camera unavailable in QA", code: "camera_unavailable" };
    case "plugin:barcode-scanner|cancel": return;
    default: throw new Error(`Unexpected fixture command: ${command}`);
  }
});
startApp(root);

function pairingFlowFor(scanned: string): string {
  if (scanned.startsWith("dure-hub:")) return "hub";
  return scanned.startsWith("hmux-pair:2") ? "offline" : "online";
}

/** The element once the app has drawn it. */
async function drawn<T extends HTMLElement>(selector: string): Promise<T> {
  for (;;) {
    const found = root.querySelector<T>(selector);
    if (found) return found;
    await new Promise(requestAnimationFrame);
  }
}

/** Taps `target` until `next` is drawn. */
async function tapUntil(target: string, next: string): Promise<void> {
  while (!root.querySelector(next)) {
    root.querySelector<HTMLElement>(target)?.click();
    await new Promise((done) => setTimeout(done, 100));
  }
}

/** What each scripted case pastes; the rest paste a one-time computer code. */
const PASTED: Readonly<Record<string, string>> = {
  online: "hmux-pair:1?a=qa",
  offline: "hmux-pair:2?s=qa",
  host: "dure-hub:5?o=qa",
};

if (code === "forget-host") {
  // Startup may draw Home again over an early tap, so tap until the next screen shows.
  await tapUntil(".home__settings", '.settings__row[data-row="computers"]');
  await tapUntil('.settings__row[data-row="computers"]', ".host-settings__forget");
  await tapUntil(`.host-settings__forget[data-id="${CSS.escape(pairedHost.id)}"]`, ".confirm-dialog");
} else if (code && code !== "read-failed") {
  (await drawn(".first-run__paste")).click();
  (await drawn<HTMLTextAreaElement>(".paste__payload")).value = PASTED[code] ?? "dure-hub:4?o=qa";
  (await drawn(".paste__submit")).click();
  if (code === "offline") {
    (await drawn<HTMLInputElement>(".form__input--code")).value = "K7F2QX";
    (await drawn(".pair__code")).click();
  } else if (code !== "online" && code !== "host") {
    (await drawn(".confirm__connect")).click();
  }
}
