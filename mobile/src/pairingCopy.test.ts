import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import type { HubProbe } from "./ipc";
import { createServerNotices, describeOfferError, describePairingError, pairedNotice } from "./pairingCopy";
import { DEFAULT_SETTINGS_PREFERENCES, saveSettingsPreferences } from "./settingsPreferences";

/** Reads a list and draws the notice that comes of it. */
function told(notices: ReturnType<typeof createServerNotices>, ...read: Parameters<typeof notices.read>) {
  const notice = notices.read(...read);
  if (notice) notices.shown(notice);
  return notice;
}

function speak(language: "en" | "ko"): void {
  saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
}

afterEach(() => localStorage.clear());

const offerErrors = JSON.parse(
  readFileSync(resolve(__dirname, "../testdata/offer-errors-v1.json"), "utf8"),
) as { case: keyof typeof offerMessages | "missing_payload"; pasted: string; code: string }[];

const offerMessages = {
  not_an_offer: {
    en: "This is not a Dure pairing code. Show a pairing code in Dure on your computer under Settings › Phone.",
    ko: "Dure 페어링 코드가 아닙니다. 컴퓨터의 Dure에서 설정 › 휴대폰을 열고 페어링 코드를 띄우세요.",
  },
  ssh_pairing: {
    en: "Couldn't read this pairing code. Show a new code on the computer and scan it, or copy all of it.",
    ko: "페어링 코드를 읽을 수 없습니다. 컴퓨터에서 새 코드를 띄워 스캔하거나 전체를 복사하세요.",
  },
  newer_version: {
    en: "This pairing code is from a newer version of Dure. Update the app and try again.",
    ko: "더 새 버전의 Dure 페어링 코드입니다. 앱을 업데이트한 뒤 다시 시도하세요.",
  },
  malformed: {
    en: "Couldn't read this pairing code. Show a new code on the computer and scan it, or copy all of it.",
    ko: "페어링 코드를 읽을 수 없습니다. 컴퓨터에서 새 코드를 띄워 스캔하거나 전체를 복사하세요.",
  },
};

describe.each(["en", "ko"] as const)("offer errors in %s", (language) => {
  const unreadable = offerMessages.malformed[language];

  it.each(offerErrors)("explains $case without a code", (entry) => {
    speak(language);
    const expected = entry.case === "missing_payload" ? unreadable : offerMessages[entry.case][language];
    for (const describeError of [describePairingError, describeOfferError]) {
      const notice = describeError({ code: entry.code, message: "from Rust" });
      expect(notice.title).toBe(expected);
      expect(notice.detail).toBeUndefined();
    }
  });

  it("uses the Dure not-a-code advice without a bare code for pairing_not_a_code", () => {
    speak(language);
    expect(describePairingError({ code: "pairing_not_a_code", message: "from Rust" })).toEqual({
      title: offerMessages.not_an_offer[language],
    });
  });

  it("gives the same advice for legacy or unknown offer errors", () => {
    speak(language);
    for (const notice of [
      describePairingError({ code: "hub_offer", message: "from Rust" }),
      describePairingError({ code: "hub_offer_future", message: "from Rust" }),
      describeOfferError({ code: "some_unknown_code", message: "from Rust" }),
    ]) {
      expect(notice.title).toBe(unreadable);
      expect(notice.detail).toBeUndefined();
    }
    expect(describeOfferError(new Error("broke"))).toEqual({ title: "Error: broke" });
  });
});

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
   * its own language, not the store's sentence and status.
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
    speak("ko");
    expect(describePairingError(notSaved)).toEqual({
      title: "이 휴대폰에 페어링 키를 저장하지 못했습니다. 설정에서 기기를 초기화한 뒤 다시 페어링하세요.",
      detail: "identity_not_kept",
    });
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

  it("reports each failure until restart only for a pairing that sent the server key", () => {
    speak("en");
    const notices = createServerNotices();
    const failed = (...ids: string[]) => ({
      ...paired, failed_servers: ids.map((id) => ({ id, label: `Build ${id}` })),
    });
    expect(told(notices, failed("A"))).toBeUndefined();
    notices.paired(paired);
    expect(told(notices, failed("A"))).toBeUndefined();
    const sent = { ...paired, sent_server_key: true };
    notices.paired(sent);
    expect(told(notices, paired)).toBeUndefined();
    expect(told(notices, { ...failed("A"), id: "older" })).toBeUndefined();
    expect(told(notices, failed("A"))).toEqual({
      tone: "destructive",
      updateKey: paired.id,
      title: "Couldn't set up access to Build A. Try again in Settings → Phone on Studio.",
    });
    expect(told(notices, failed("A"))).toBeUndefined();
    expect(told(notices, failed("A", "B", "C"))?.title).toBe(
      "Couldn't set up access to 2 servers. Try again in Settings → Phone on Studio.",
    );
    expect(told(notices, failed("C", "A", "B"))).toBeUndefined();
    speak("ko");
    expect(told(notices, failed("D"))?.title).toBe(
      "Build D 서버에 접속할 수 있도록 설정하지 못했습니다. Studio의 설정 → 휴대폰에서 다시 시도하세요.",
    );
    expect(told(notices, failed("E"))?.title).toContain("Build E");
    expect(told(createServerNotices(), failed("F"))).toBeUndefined();
    notices.paired(sent);
    expect(told(notices, failed("A", "B"))?.title).toBe(
      "서버 2대에 접속할 수 있도록 설정하지 못했습니다. Studio의 설정 → 휴대폰에서 다시 시도하세요.",
    );
    notices.paired(paired);
    expect(told(notices, failed("C"))).toBeUndefined();
  });

  it("counts successive failures together only while this computer's notice is visible", () => {
    speak("en");
    const notices = createServerNotices();
    notices.paired({ ...paired, sent_server_key: true });
    const failed = (id: string) => ({ ...paired, failed_servers: [{ id, label: id }] });
    const first = told(notices, failed("Builder"));
    expect(first?.title).toContain("Builder");
    expect(told(notices, failed("Builder"), first)).toBeUndefined();
    const second = told(notices, failed("Runner"), first);
    expect(second?.title).toBe("Couldn't set up access to 2 servers. Try again in Settings → Phone on Studio.");
    expect(second?.updateKey).toBe(first?.updateKey);
    expect(told(notices, failed("Docs"), second)?.title).toContain("3 servers");
    expect(told(notices, failed("Backup"))?.title).toContain("Backup");
    expect(told(notices, failed("Builder"))).toBeUndefined();
  });

  it("counts a failure as told only once its notice was drawn", () => {
    speak("en");
    const notices = createServerNotices();
    notices.paired({ ...paired, sent_server_key: true });
    const failed = (...ids: string[]) => ({ ...paired, failed_servers: ids.map((id) => ({ id, label: id })) });
    const undrawn = notices.read(failed("Builder", "Runner"));
    expect(undrawn?.title).toContain("2 servers");
    expect(notices.read(failed("Builder", "Runner"), undrawn)).toBeUndefined();
    const drawn = told(notices, failed("Runner"), undrawn);
    expect(drawn?.title).toContain("Runner");
    expect(notices.read(failed("Runner"))).toBeUndefined();
    expect(notices.read(failed("Builder"))?.title).toContain("Builder");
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
