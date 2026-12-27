import { describe, expect, it } from "vitest";
import externalLinks from "../src-tauri/capabilities/external-links.json";
import { APP_STORE_URL, FEEDBACK_ISSUES_URL, HELP_URL, TESTFLIGHT_URL, feedbackUrl, openExternal, privacyPolicyUrl } from "./openExternal";

/**
 * The globs the opener capability allows, read from the capability file itself
 * so the test and the app agree on one authority for what may be opened.
 */
function allowedPrefixes(): string[] {
  return externalLinks.permissions.flatMap((permission) =>
    permission.allow.map((entry) => entry.url.replace(/\*$/, "")),
  );
}

describe("openExternal", () => {
  it("피드백 주소는 이슈 폼을 버전과 UA로 미리 채운다", () => {
    const url = new URL(feedbackUrl({ version: "0.1.4", userAgent: "Mozilla/5.0 (iPhone)" }));
    expect(url.origin).toBe("https://github.com");
    expect(url.pathname).toBe("/hebbianai/hebbian-releases/issues/new");
    expect(url.searchParams.get("title")).toBe("[mobile] ");
    expect(url.searchParams.get("body")).toContain("Dure Mobile 0.1.4");
    expect(url.searchParams.get("body")).toContain("Mozilla/5.0 (iPhone)");
  });

  it("도움말, 피드백, App Store, TestFlight 주소는 opener 권한 범위 안에 있다", () => {
    const prefixes = allowedPrefixes();
    expect(prefixes.length).toBeGreaterThan(0);
    for (const url of [HELP_URL, FEEDBACK_ISSUES_URL, APP_STORE_URL, TESTFLIGHT_URL, privacyPolicyUrl("en")]) {
      expect(prefixes.some((prefix) => url.startsWith(prefix))).toBe(true);
    }
  });

  it("links the privacy policy in the app's language", () => {
    expect(privacyPolicyUrl("en")).toBe("https://docs.dureai.dev/en/privacy-and-telemetry");
    expect(privacyPolicyUrl("ko")).toBe("https://docs.dureai.dev/ko/privacy-and-telemetry");
  });

  it("opener가 거부한 이유를 그대로 돌려준다", async () => {
    await expect(
      openExternal("https://x/", () => Promise.reject("Not allowed to open url x")),
    ).resolves.toBe("Not allowed to open url x");
  });

  it("열리면 null을 돌려준다", async () => {
    await expect(openExternal("https://x/", () => Promise.resolve())).resolves.toBeNull();
  });
});
