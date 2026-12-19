import { describe, expect, it } from "vitest";
import { detectDesktopPlatform, isMacPlatform } from "@/lib/workspace/desktop/desktopPlatform";

describe("desktop platform detection", () => {
  it("recognizes the native desktop platform identities used by WebKit", () => {
    expect(detectDesktopPlatform("MacIntel Mozilla/5.0 (Macintosh)")).toBe("macos");
    expect(detectDesktopPlatform("Linux x86_64 Mozilla/5.0 (X11; Linux x86_64)")).toBe(
      "linux",
    );
    expect(detectDesktopPlatform("Win32 Mozilla/5.0 (Windows NT 10.0)")).toBe(
      "windows",
    );
  });

  it("reads Linux in a test that asks for no desktop, whatever machine runs it", () => {
    expect(detectDesktopPlatform()).toBe("linux");
  });

  it("reads jsdom's identity as the OS the tests run on", () => {
    // jsdom's navigator.platform is empty, and its user agent names
    // process.platform: `Mozilla/5.0 (${process.platform}) ... jsdom/<v>`.
    const jsdom = (os: string) =>
      ` Mozilla/5.0 (${os}) AppleWebKit/537.36 (KHTML, like Gecko) jsdom/30.1.3`;
    expect(detectDesktopPlatform(jsdom("linux"))).toBe("linux");
    expect(detectDesktopPlatform(jsdom("darwin"))).toBe("macos");
    expect(detectDesktopPlatform(jsdom("win32"))).toBe("windows");
  });

  it("does not expose macOS-only surfaces on Linux or unknown platforms", () => {
    expect(isMacPlatform("Linux x86_64")).toBe(false);
    expect(isMacPlatform("")).toBe(false);
    expect(isMacPlatform("MacIntel")).toBe(true);
  });
});
