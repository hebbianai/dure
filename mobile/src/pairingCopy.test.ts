import { afterEach, describe, expect, it } from "vitest";
import type { HubProbe } from "./ipc";
import { describePairingError, pairedNotice } from "./pairingCopy";
import { DEFAULT_SETTINGS_PREFERENCES, saveSettingsPreferences } from "./settingsPreferences";

function speak(language: "en" | "ko"): void {
  saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
}

afterEach(() => localStorage.clear());

describe("describePairingError", () => {
  it("words a spent code in the person's language, with its code set apart", () => {
    const spent = { code: "hub_offer_spent", message: "from Rust" };

    speak("en");
    expect(describePairingError(spent)).toEqual({
      title:
        "This pairing code has expired or was already used. Show a new code on the computer and try again",
      detail: "hub_offer_spent",
    });
    speak("ko");
    expect(describePairingError(spent)).toEqual({
      title:
        "페어링 코드가 만료되었거나 이미 사용되었습니다. 컴퓨터에서 새 코드를 띄우고 다시 시도하세요",
      detail: "hub_offer_spent",
    });
  });

  it("keeps the sentence of every other failure", () => {
    expect(describePairingError({ code: "hub_unreachable", message: "No route" })).toEqual({
      title: "No route",
      detail: "hub_unreachable",
    });
    expect(describePairingError(new Error("broke"))).toEqual({ title: "Error: broke" });
  });
});

describe("pairedNotice", () => {
  const paired: HubProbe = {
    id: "SHA256:a",
    box_label: "Studio",
    device_label: "My phone",
    relay_offered: true,
    sessions: [],
    layout: null,
    layout_note: null,
    direct_pairing: null,
    direct_pairing_error: null,
    unreachable: [],
  };

  it("says nothing about a pairing that worked", () => {
    expect(pairedNotice(paired)).toBeUndefined();
  });

  it("reports a list that has not loaded without calling it a failure", () => {
    speak("en");
    expect(
      pairedNotice({ ...paired, list_error: { code: "hub_unreachable", message: "lost" } }),
    ).toEqual({
      tone: "neutral",
      title: "Studio is paired. Dure keeps trying to load its sessions",
      detail: "hub_unreachable",
    });
  });

  /** Asking again won't read a list from a newer computer: only an update of this phone does. */
  it("says to update the phone when the computer lists in a newer format", () => {
    speak("en");
    expect(
      pairedNotice({ ...paired, list_error: { code: "hub_phone_outdated", message: "newer" } }),
    ).toEqual({
      tone: "neutral",
      title: "Studio is paired. Update Dure on this phone to see its sessions",
      detail: "hub_phone_outdated",
    });
  });

  /** One lost connection often costs both, and only the list comes back on its own. */
  it("says the servers that were not added before a list that will load", () => {
    expect(
      pairedNotice({
        ...paired,
        list_error: { code: "hub_unreachable", message: "lost" },
        direct_pairing_error: { code: "pairing_unreachable", message: "No servers were added" },
      }),
    ).toEqual({
      tone: "destructive",
      title: "No servers were added",
      detail: "pairing_unreachable",
    });
  });
});
