// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  availableProviders,
  detectInstalledProviders,
  refreshInstalledProviders,
  useAvailableProviders,
} from "@/lib/agents/agentInstalls";
import { agentLogoIds } from "@/lib/agents/agentLogos";
import { providerGlyphShape } from "@/lib/agents/providerGlyphs";
import { useStore } from "@/store";
import { PROVIDERS, type Provider } from "@/types";

const mocks = vi.hoisted(() => ({
  homeDir: vi.fn(),
  providerPreflight: vi.fn(),
  runShell: vi.fn(),
}));

vi.mock("@/lib/ipc/process", () => ({ runShell: mocks.runShell }));
vi.mock("@/lib/ipc", () => ({
  homeDir: mocks.homeDir,
  providerPreflight: mocks.providerPreflight,
}));
vi.mock("@/lib/workspace/desktop/desktopPlatform", () => ({
  detectDesktopPlatform: () => "windows",
}));

beforeEach(() => {
  useStore.setState({
    installedAgents: [],
    installedAgentsDetected: false,
    uiPrefs: { ...useStore.getState().uiPrefs, interfaceMode: "pro" },
  });
  mocks.homeDir.mockReset().mockResolvedValue("C:\\Users\\me");
  mocks.providerPreflight.mockReset().mockImplementation(async ({ provider }) => ({
    provider,
    executable: provider === "codex" || provider === "command-code",
    ready: provider === "codex",
  }));
  mocks.runShell.mockReset().mockResolvedValue({ stdout: "", stderr: "", code: 0 });
});

afterEach(() => { cleanup(); vi.unstubAllEnvs(); });

describe("메뉴에 띄울 에이전트", () => {
  it("감지 전에는 기본 세 개만 — 메뉴가 비지 않는다", () => {
    expect(availableProviders()).toEqual(["claude", "codex", "kimi"]);
  });

  it("설치된 에이전트가 PROVIDERS 순서대로 합류한다", () => {
    useStore.setState({ installedAgents: ["opencode", "gemini"] });
    expect(availableProviders()).toEqual(["claude", "codex", "kimi", "gemini", "opencode"]);
  });

  it("설치되지 않은 에이전트는 실행 메뉴에 뜨지 않는다", () => {
    useStore.setState({ installedAgents: ["gemini"] });
    expect(availableProviders()).not.toContain("hermes");
  });
});

describe("로고 연결", () => {
  it("spec의 logo가 가리키는 파일이 실제로 번들돼 있다", () => {
    const bundled = new Set(agentLogoIds());
    const missing = (Object.keys(PROVIDERS) as Provider[])
      .map((id) => PROVIDERS[id].logo)
      .filter((logo): logo is string => !!logo)
      .filter((logo) => !bundled.has(logo));
    expect(missing).toEqual([]);
  });

  it("번들된 로고 파일은 모두 글리프가 없는 spec의 logo가 가리킨다", () => {
    const providers = Object.keys(PROVIDERS) as Provider[];
    const shown = new Set(
      providers
        .filter((id) => !providerGlyphShape(id))
        .map((id) => PROVIDERS[id].logo),
    );
    expect(agentLogoIds().filter((logo) => !shown.has(logo))).toEqual([]);
  });

  it("내장 글리프가 있는 에이전트는 로고 파일을 지정하지 않는다", () => {
    const providers = Object.keys(PROVIDERS) as Provider[];
    expect(
      providers.filter((id) => providerGlyphShape(id) && PROVIDERS[id].logo),
    ).toEqual([]);
  });

  it("내장 글리프가 없는 에이전트는 모두 로고가 붙어 있다", () => {
    const withoutLogo = (Object.keys(PROVIDERS) as Provider[]).filter(
      (id) => !PROVIDERS[id].logo && !providerGlyphShape(id),
    );
    expect(withoutLogo).toEqual([]);
  });
});

describe("detectInstalledProviders", () => {
  it.each(["macos", "linux"] as const)(
    "detects the native Claude launcher through the existing %s shell lookup",
    async (platform) => {
      mocks.runShell.mockResolvedValue({
        stdout: "claude\t/Users/me/.local/bin/claude\n",
        stderr: "",
        code: 0,
      });

      await expect(detectInstalledProviders(platform)).resolves.toEqual(["claude"]);
      expect(mocks.runShell).toHaveBeenCalledTimes(1);
      expect(mocks.providerPreflight).not.toHaveBeenCalled();
    },
  );

  it("uses the native Windows provider lookup instead of a POSIX shell probe", async () => {
    const providers = await detectInstalledProviders();
    expect(providers).toContain("codex");
    expect(mocks.providerPreflight).toHaveBeenCalledWith(
      expect.objectContaining({
        provider: "codex",
        command: "codex",
        cwd: "C:\\Users\\me",
      }),
    );
    expect(providers).not.toContain("command-code");
    expect(mocks.runShell).not.toHaveBeenCalled();
  });

  it("keeps the single-shell POSIX discovery path", async () => {
    mocks.runShell.mockResolvedValue({
      stdout: "codex\t/usr/local/bin/codex\npi\t\n",
      stderr: "",
      code: 0,
    });

    await expect(detectInstalledProviders("linux")).resolves.toContain("codex");
    expect(mocks.runShell).toHaveBeenCalledTimes(1);
  });

  it("rejects when the login shell could not run the lookup, instead of reporting none", async () => {
    mocks.runShell.mockResolvedValue({ stdout: "", stderr: "shell: No such file or directory", code: -1 });
    await expect(detectInstalledProviders("macos")).rejects.toThrow(/shell failed/);
    mocks.runShell.mockRejectedValue(new Error("ipc closed"));
    await expect(detectInstalledProviders("linux")).rejects.toThrow("ipc closed");
  });

  it("trusts a printed lookup even when the shell exits non-zero afterwards", async () => {
    mocks.runShell.mockResolvedValue({ stdout: "codex\t/usr/local/bin/codex\n", stderr: "", code: 1 });
    await expect(detectInstalledProviders("linux")).resolves.toEqual(["codex"]);
  });
});

describe("refreshInstalledProviders", () => {
  const readyFor = (ready: readonly Provider[]) =>
    mocks.providerPreflight.mockImplementation(async ({ provider }) => ({
      provider,
      executable: ready.includes(provider),
      ready: ready.includes(provider),
    }));

  it("publishes a fresh detection to every surface that reads the store", async () => {
    readyFor(["codex", "gemini"]);
    expect(useStore.getState().installedAgentsDetected).toBe(false);
    await refreshInstalledProviders();
    expect(useStore.getState().installedAgents).toEqual(["codex", "gemini"]);
    expect(useStore.getState().installedAgentsDetected).toBe(true);
  });

  it("marks detection resolved even when no providers are installed, and leaves it false on failure", async () => {
    mocks.homeDir.mockRejectedValueOnce(new Error("no home"));
    await refreshInstalledProviders();
    expect(useStore.getState().installedAgentsDetected).toBe(false);

    readyFor([]);
    await refreshInstalledProviders();
    expect(useStore.getState().installedAgents).toEqual([]);
    expect(useStore.getState().installedAgentsDetected).toBe(true);
  });

  it("keeps an older refresh's result when a newer one fails", async () => {
    let releaseOlder!: (home: string) => void;
    mocks.homeDir.mockReturnValueOnce(
      new Promise<string>((resolve) => {
        releaseOlder = resolve;
      }),
    );
    readyFor(["codex", "gemini"]);
    const older = refreshInstalledProviders();
    mocks.homeDir.mockRejectedValueOnce(new Error("no home"));
    await refreshInstalledProviders();
    releaseOlder("C:\\Users\\me");
    await older;
    expect(useStore.getState().installedAgents).toEqual(["codex", "gemini"]);
  });

  it("lets only the newest refresh publish, so an older one cannot undo an install", async () => {
    let releaseOlder!: (home: string) => void;
    mocks.homeDir.mockReturnValueOnce(
      new Promise<string>((resolve) => {
        releaseOlder = resolve;
      }),
    );
    const older = refreshInstalledProviders();
    readyFor(["codex", "gemini"]);
    await refreshInstalledProviders();
    readyFor(["codex"]);
    releaseOlder("C:\\Users\\me");
    await older;
    expect(useStore.getState().installedAgents).toEqual(["codex", "gemini"]);
  });

  it("keeps the last published list when detection fails", async () => {
    useStore.setState({ installedAgents: ["codex"] });
    mocks.homeDir.mockRejectedValueOnce(new Error("no home"));
    await refreshInstalledProviders();
    expect(useStore.getState().installedAgents).toEqual(["codex"]);
  });
});

describe("provider rollout", () => {
	it("hides installed unqualified providers in Basic", () => {
		useStore.setState({
			installedAgents: Object.keys(PROVIDERS) as Provider[],
			uiPrefs: { ...useStore.getState().uiPrefs, interfaceMode: "basic" },
		});
		expect(availableProviders()).toEqual(["claude", "codex", "kimi"]);
	});

	it("uses effective Basic under the Basic-only policy even with a saved Beta preference", () => {
		vi.stubEnv("VITE_DURE_INTERFACE_MODE_POLICY", "basic-only");
		useStore.setState({ installedAgents: ["gemini"] });
		expect(availableProviders()).toEqual(["claude", "codex", "kimi"]);
	});

	it("offers installed Beta providers in a production build", () => {
		vi.stubEnv("PROD", true);
		useStore.setState({ installedAgents: ["gemini"] });
		expect(availableProviders()).toContain("gemini");
	});

	it("updates launch menus when the mode changes without changing installed facts", () => {
		useStore.setState({ installedAgents: ["gemini", "codex"] });
		const { result } = renderHook(() => ({
			available: useAvailableProviders(),
		}));
		expect(result.current.available).toContain("gemini");
		act(() =>
			useStore.setState({
				uiPrefs: { ...useStore.getState().uiPrefs, interfaceMode: "basic" },
			}),
		);
		expect(result.current.available).toEqual(["claude", "codex", "kimi"]);
		expect(useStore.getState().installedAgents).toEqual(["gemini", "codex"]);
		act(() =>
			useStore.setState({
				uiPrefs: { ...useStore.getState().uiPrefs, interfaceMode: "pro" },
			}),
		);
		expect(result.current.available).toContain("gemini");
	});
});

it("hides a shutdown provider even on hosts that have its binary", async () => {
  useStore.setState({ installedAgents: ["codebuff", "gemini"] });
  expect(availableProviders()).toContain("gemini");
  expect(availableProviders()).not.toContain("codebuff");
  mocks.runShell.mockResolvedValue({ stdout: "codebuff\t/bin/codebuff\n", code: 0 });
  await expect(detectInstalledProviders("linux")).resolves.toEqual([]);
  expect(mocks.runShell.mock.calls[0][0]).not.toContain("codebuff");
  await detectInstalledProviders("windows");
  expect(mocks.providerPreflight).not.toHaveBeenCalledWith(expect.objectContaining({ provider: "codebuff" }));
});
