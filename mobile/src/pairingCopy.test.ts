import { afterEach, describe, expect, it } from "vitest";
import type { HubProbe } from "./ipc";
import { describePairingError, describePairingErrorLine, pairedNotice } from "./pairingCopy";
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

  /**
   * A key the phone's secure store does not keep: the phone says what to do in
   * its own language, not the store's sentence and status. Online pairing shows
   * the code on a line of its own; the offline code screen on the same line.
   */
  it("words a pairing key this phone could not save, with the advice to reset", () => {
    const notSaved = {
      code: "identity_not_kept",
      message: "keep the SSH key failed: the keychain refused (-26276); Reset device in Settings, then pair again",
    };

    speak("en");
    expect(describePairingError(notSaved)).toEqual({
      title: "This phone couldn't save the pairing key. Reset device in Settings, then pair again.",
      detail: "identity_not_kept",
    });
    expect(describePairingErrorLine(notSaved)).toBe(
      "This phone couldn't save the pairing key. Reset device in Settings, then pair again. (identity_not_kept)",
    );
    speak("ko");
    expect(describePairingErrorLine(notSaved)).toBe(
      "이 휴대폰에 페어링 키를 저장하지 못했습니다. 설정에서 기기를 초기화한 뒤 다시 페어링하세요. (identity_not_kept)",
    );
  });

  it("keeps the sentence of every other failure", () => {
    expect(describePairingError({ code: "hub_unreachable", message: "No route" })).toEqual({
      title: "No route",
      detail: "hub_unreachable",
    });
    // A key store error other than a key it did not keep, such as a delete
    // after a pairing that worked, gives no advice to reset.
    const deleteFailed = { code: "identity_io", message: "delete the SSH key failed: refused" };
    expect(describePairingError(deleteFailed)).toEqual({
      title: "delete the SSH key failed: refused",
      detail: "identity_io",
    });
    expect(describePairingError(new Error("broke"))).toEqual({ title: "Error: broke" });
    expect(describePairingErrorLine({ code: "pair_code_rejected", message: "Check the code" })).toBe(
      "Check the code (pair_code_rejected)",
    );
    expect(describePairingErrorLine(new Error("broke"))).toBe("Error: broke");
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

  /**
   * A list from a newer computer is no failure of the pairing: Home's update
   * line says what to do, so the notice only confirms, with no code under it.
   */
  it("only confirms the pairing when the computer lists in a newer format", () => {
    speak("en");
    expect(
      pairedNotice({ ...paired, list_error: { code: "hub_phone_outdated", message: "newer" } }),
    ).toEqual({ tone: "neutral", title: "Studio is paired." });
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
