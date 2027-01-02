import { afterEach, describe, expect, it } from "vitest";
import { resetQuestion } from "./resetQuestion";
import { DEFAULT_SETTINGS_PREFERENCES, saveSettingsPreferences } from "./settingsPreferences";

const IPHONE =
  "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Mobile/15E148";
const ANDROID = "Mozilla/5.0 (Linux; Android 16; SM-S928N Build/BP2A; wv) AppleWebKit/537.36";

function setLanguage(language: "en" | "ko"): void {
  saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
}

afterEach(() => localStorage.clear());

describe("resetQuestion", () => {
  it("says on Android that Dure closes, in English and in Korean", () => {
    setLanguage("en");
    expect(resetQuestion(2, ANDROID)).toMatch(/^2 host.*cannot be undone\. Dure closes when it's done\.$/);
    setLanguage("ko");
    expect(resetQuestion(2, ANDROID)).toMatch(/^호스트 2개.*되돌릴 수 없습니다\. 끝나면 Dure가 닫힙니다\.$/);
  });

  it("says nothing of it on an iPhone, where Dure stays open", () => {
    setLanguage("en");
    expect(resetQuestion(2, IPHONE)).toMatch(/^2 host.*cannot be undone\.$/);
  });
});
