/**
 * Actual mobile app with disposable IPC fixtures; no camera, pairing or network operations.
 *
 * `?lang=en|ko|auto` picks the language (`auto` follows the device's). `?code=spent|unlisted|outdated`
 * pastes a one-time computer code and presses Connect on its confirm screen: the computer no
 * longer takes the code, or it pairs and then cannot be reached for its session list, or it
 * pairs and lists its sessions in a newer format than this version reads. `?code=online|offline`
 * pastes an online pairing QR, or an offline one and pairs with its code, and the phone's secure
 * store does not keep the key (the `identity_not_kept` error Rust gives for both).
 */
import "../src/styles.css";
import { mockIPC } from "@tauri-apps/api/mocks";
import { startApp } from "../src/app";
import { DEFAULT_SETTINGS_PREFERENCES, saveSettingsPreferences } from "../src/settingsPreferences";

const query = new URLSearchParams(location.search);
const code = query.get("code");
const lang = query.get("lang");
const root = document.querySelector<HTMLElement>("#app")!;

saveSettingsPreferences({
  ...DEFAULT_SETTINGS_PREFERENCES,
  language: lang === "ko" || lang === "auto" ? lang : "en",
  notifications: "off",
});
const computer = {
  id: "SHA256:q0m3Vd0bq1Uo9c6yR2pX7tLw8sZkJ4nHfEaGvYiTbMs",
  box_label: "Studio Mac",
  endpoint: "192.168.0.12:0",
  relay_offered: true,
};
const unlisted =
  code === "outdated"
    ? { code: "hub_phone_outdated", message: "Newer list format in QA" }
    : { code: "hub_unreachable", message: "Unreachable in QA" };
const keyNotKept = {
  code: "identity_not_kept",
  message: "keep the SSH key failed: the keychain refused (-26276); Reset device in Settings, then pair again",
};
let paired = false;

mockIPC((command, args) => {
  switch (command) {
    case "list_servers": return { version: 3, servers: [] };
    case "take_session_census": return [];
    case "hub_list": return paired ? [computer] : [];
    case "hub_open": throw unlisted;
    case "hub_layouts": return {};
    case "sync_push_notifications": return { supported: false, outcomes: [] };
    case "pairing_flow_for":
      return pairingFlowFor(String((args as { scanned?: string }).scanned));
    case "pairing_code_normalize": return String((args as { typed?: string }).typed).toUpperCase();
    case "pair_offline": throw keyNotKept;
    case "pair_from_scan":
      throw code === "online" ? keyNotKept : { code: "pairing_not_a_code", message: "Invalid pairing code" };
    case "hub_preview": return { ...computer, fingerprint: computer.id };
    case "hub_probe":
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

/** What each scripted case pastes; the rest paste a one-time computer code. */
const PASTED: Readonly<Record<string, string>> = { online: "hmux-pair:1?a=qa", offline: "hmux-pair:2?s=qa" };

if (code) {
  (await drawn(".first-run__paste")).click();
  (await drawn<HTMLTextAreaElement>(".paste__payload")).value = PASTED[code] ?? "dure-hub:4?o=qa";
  (await drawn(".paste__submit")).click();
  if (code === "offline") {
    (await drawn<HTMLInputElement>(".form__input--code")).value = "K7F2QX";
    (await drawn(".pair__code")).click();
  } else if (code !== "online") {
    (await drawn(".confirm__connect")).click();
  }
}
