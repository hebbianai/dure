// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import type { ProviderUsage } from "@/lib/usage/usageMeter";
import { servedLogin } from "@/test/loginUsageFixture";

// Radix Select가 여는 순간 쓰는 레이아웃 API는 jsdom에 없다. 이 파일 안에서만
// 채운다 — 전역 setup에 넣으면 다른 테스트의 환경까지 바꾼다.
beforeAll(() => {
  Element.prototype.scrollIntoView = vi.fn();
  Element.prototype.hasPointerCapture = vi.fn(() => false);
  Element.prototype.releasePointerCapture = vi.fn();
});

const usageRecentMock = vi.fn();
const usageStatsMock = vi.fn();
const collectorStatusMock = vi.fn();
const checkBehindMock = vi.fn();
const usageRefreshMock = vi.fn();

vi.mock("@tauri-apps/plugin-dialog", () => ({ message: vi.fn() }));
vi.mock("@/lib/ipc", () => ({
  usageRecent: (hours: number) => usageRecentMock(hours),
  usageStats: (...args: unknown[]) => usageStatsMock(...args),
  claudeCollectorStatus: () => collectorStatusMock(),
  claudeCollectorInstall: () => Promise.resolve("installed"),
  accountUsageProfilesSync: () => Promise.resolve(),
  accountUsageCheckBehind: (provider: string) => checkBehindMock(provider),
  usageRefresh: (provider: string) => usageRefreshMock(provider),
  accountLoginIdentity: () => Promise.resolve({ email: null, plan: null }),
}));

import { StatsPage } from "@/components/settings/StatsPage";
import { listOf, t } from "@/lib/i18n";
import { DEFAULT_SCAN_DAYS } from "@/lib/usage/usageScope";
import { useStore } from "@/store";

/** The default Claude login's 5-hour window as its statusLine just read it. */
function claudeLogins(usedPercent: number) {
  return [
    servedLogin(null, {
      capturedAt: Math.floor(Date.now() / 1000),
      fiveHour: { usedPercent, resetsAt: null },
    }),
  ];
}

function providerUsage(over: Partial<ProviderUsage> = {}): ProviderUsage {
  return {
    input: 100,
    output: 50,
    cacheRead: 0,
    cacheWrite: 0,
    total: 150,
    usedPercent: null,
    usedPercentWeekly: null,
    resetsAt: null,
    weeklyResetsAt: null,
    rateLimits: [],
    ...over,
  };
}

const EMPTY_STATS = {
  input: 0,
  output: 0,
  cacheRead: 0,
  cacheWrite: 0,
  total: 0,
  sessions: 0,
  turns: 0,
  daily: [],
};

beforeEach(() => {
  useStore.getState().setInstalledAgents(["claude", "codex"]);
  checkBehindMock.mockResolvedValue(false);
  collectorStatusMock.mockResolvedValue("installed");
  usageStatsMock.mockResolvedValue({ claude: EMPTY_STATS, codex: EMPTY_STATS });
  usageRecentMock.mockResolvedValue({
    claude: providerUsage({ total: 1_000 }),
    codex: providerUsage(),
    codexAccounts: [],
    claudeLogins: claudeLogins(42),
  });
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  useStore.setState({
    uiPrefs: { ...useStore.getState().uiPrefs, hiddenUsageProviders: [], usageScanProviders: undefined, usageScanDays: undefined },
  });
});

async function selectScope(name: string) {
  // 스캔 기간 선택기가 생겨 combobox가 둘이다 — 접근성 이름으로 특정한다.
  fireEvent.click(screen.getByRole("combobox", { name: "집계 범위" }));
  fireEvent.click(await screen.findByRole("option", { name }));
}

describe("StatsPage", () => {
  it("shows readable trillion totals and exact non-overlapping token counts without hover", async () => {
    usageStatsMock.mockResolvedValue({
      claude: EMPTY_STATS,
      codex: {
        ...EMPTY_STATS,
        input: 1_200_000_000_000,
        output: 19_988_300_000,
        cacheRead: 1_190_000_000_000,
        total: 29_988_300_000,
      },
    });
    render(<StatsPage />);
    expect(await screen.findByText("1.22T")).toBeTruthy();
    expect(screen.getByText("1,219,988,300,000")).toBeTruthy();
    expect(screen.getByText("29,988,300,000")).toBeTruthy();
    expect(screen.getByText("10,000,000,000")).toBeTruthy();
    expect(screen.getByText("19,988,300,000")).toBeTruthy();
    expect(screen.getByText("1,190,000,000,000")).toBeTruthy();
    expect(screen.getAllByText("97.54%").length).toBeGreaterThan(0);
  });

  it("집계 범위 트리거에 아이콘이 한 번만 뜬다", async () => {
    render(<StatsPage />);
    await waitFor(() => expect(usageStatsMock).toHaveBeenCalled());

    const trigger = screen.getByRole("combobox", { name: "집계 범위" });
    // SelectValue가 고른 항목의 children(아이콘 + 라벨)을 그대로 그린다. 여기에
    // 트리거의 펼침 화살표를 더해 svg는 둘이어야 한다. 트리거가 아이콘을 또
    // 그리면 셋이 되고, 화면에는 같은 아이콘이 나란히 두 번 찍힌다.
    expect(trigger.querySelectorAll("svg").length).toBe(2);
  });

  it("공급자를 고르면 배지와 같은 한도 상세를 보여준다", async () => {
    // 한도 %는 42일 로그 스캔(usage_stats)에 없는 값이다 — 이게 뜬다는 것은
    // 설정 화면이 배지와 같은 usage_recent 출처를 쓰고 있다는 뜻이다.
    render(<StatsPage />);
    await waitFor(() => expect(usageRecentMock).toHaveBeenCalled());

    await selectScope("Claude");

    expect(await screen.findByText("42%")).toBeTruthy();
    expect(usageRecentMock).toHaveBeenCalledWith(5);
    expect(usageRecentMock).toHaveBeenCalledWith(24);
  });

  it("checks a provider's account readings again when its detail shows them behind schedule", async () => {
    const fresh = {
      claude: providerUsage({ total: 1_000 }),
      codex: providerUsage(),
      codexAccounts: [],
      claudeLogins: claudeLogins(57),
    };
    usageRefreshMock.mockResolvedValue({ fiveHours: fresh, twentyFourHours: fresh });
    checkBehindMock.mockResolvedValue(true);
    render(<StatsPage />);
    await waitFor(() => expect(usageRecentMock).toHaveBeenCalled());
    // The overview shows no account readings.
    expect(checkBehindMock).not.toHaveBeenCalled();

    await selectScope("Claude");

    expect(await screen.findByText("57%")).toBeTruthy();
    expect(checkBehindMock.mock.calls).toEqual([["claude"]]);
    expect(usageRefreshMock.mock.calls).toEqual([["claude"]]);
  });

  it("says the same single source sentence as the badge popover", async () => {
    usageRecentMock.mockResolvedValue({
      claude: providerUsage(),
      codex: providerUsage(),
      codexAccounts: [],
    });
    render(<StatsPage />);
    await waitFor(() => expect(usageRecentMock).toHaveBeenCalled());

    await selectScope("Claude");

    // The collector is installed: no advice to install it beside that.
    expect(await screen.findByText(t("usage.collector.installedNotice"))).toBeTruthy();
    expect(screen.queryByText(t("usage.collector.missingPct"))).toBeNull();
    expect(screen.queryByRole("button", { name: t("usage.collector.install") })).toBeNull();
  });

  it("offers the collector install with the popover's action", async () => {
    collectorStatusMock.mockResolvedValue("not_installed");
    usageRecentMock.mockResolvedValue({
      claude: providerUsage(),
      codex: providerUsage(),
      codexAccounts: [],
    });
    render(<StatsPage />);
    await waitFor(() => expect(usageRecentMock).toHaveBeenCalled());

    await selectScope("Claude");

    expect(await screen.findByText(t("usage.collector.missingPct"))).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: t("usage.collector.install") }));
    expect(await screen.findByText(t("usage.collector.installedNotice"))).toBeTruthy();
    expect(screen.queryByRole("button", { name: t("usage.collector.install") })).toBeNull();
  });

  it("shows Codex's 5-hour and weekly rows and notices from the shared view", async () => {
    usageRecentMock.mockResolvedValue({
      claude: providerUsage(),
      codex: providerUsage({ usedPercent: 100, usedPercentWeekly: 34 }),
      codexAccounts: [],
    });
    render(<StatsPage />);
    await waitFor(() => expect(usageRecentMock).toHaveBeenCalled());

    await selectScope("Codex");

    expect(await screen.findByText(t("usage.limit.fiveHour"))).toBeTruthy();
    expect(screen.getByText(t("usage.window.weeklyAllModels"))).toBeTruthy();
    // Only the used-up 5-hour budget wears the danger colour.
    const bars = Array.from(
      document.querySelectorAll<HTMLElement>('[data-slot="usage-popover-limit-value"]'),
    );
    expect(bars.map((bar) => bar.dataset.reached ?? null)).toEqual(["true", null]);
    expect(screen.getByText(t("usage.source.sessionRecord"))).toBeTruthy();
    expect(screen.getByText(t("usage.attribution.noneTotal"))).toBeTruthy();
  });

  it("uses saved statistics choices until the first successful installation check", async () => {
    useStore.setState({ installedAgents: [], installedAgentsDetected: false });
    useStore.getState().setUiPrefs({ usageScanProviders: ["codex"] });
    render(<StatsPage />);
    expect(usageStatsMock).toHaveBeenCalledWith(DEFAULT_SCAN_DAYS, ["codex"]);
    await act(async () => { useStore.getState().setInstalledAgents([]); });
    expect(usageStatsMock).toHaveBeenCalledTimes(1);
    await act(async () => { useStore.getState().setInstalledAgents(["claude", "codex"]); });
    expect(usageStatsMock).toHaveBeenCalledTimes(2);
    expect(usageStatsMock).toHaveBeenLastCalledWith(DEFAULT_SCAN_DAYS, ["codex"]);
    expect(useStore.getState().uiPrefs.usageScanProviders).toEqual(["codex"]);
  });

  it("scans only installed supported agents and offers no switches in an empty report", async () => {
    useStore.getState().setInstalledAgents(["claude", "gemini"]);
    render(<StatsPage />);
    expect(await screen.findByText("토큰 추적 시작")).toBeTruthy();
    expect(usageStatsMock).toHaveBeenCalledWith(DEFAULT_SCAN_DAYS, ["claude"]);
    expect(screen.queryByRole("button", { name: /스캔 중|활성화/ })).toBeNull();
    expect(useStore.getState().uiPrefs.usageScanProviders).toBeUndefined();
    act(() => useStore.getState().setInstalledAgents(["codex"]));
    expect(usageStatsMock).toHaveBeenLastCalledWith(DEFAULT_SCAN_DAYS, ["codex"]);
  });

  it("keeps an exclusion through reinstall and includes it only on request beside a populated report", async () => {
    useStore.getState().setUiPrefs({ usageScanProviders: ["claude"], hiddenUsageProviders: ["claude"] });
    usageStatsMock.mockResolvedValue({ claude: { ...EMPTY_STATS, input: 25, total: 25 }, codex: EMPTY_STATS });
    render(<StatsPage />);
    expect(await screen.findByText("1 활성화됨 · 1 데이터 있음")).toBeTruthy();
    act(() => useStore.getState().setInstalledAgents(["claude"]));
    act(() => useStore.getState().setInstalledAgents(["claude", "codex"]));
    expect(useStore.getState().uiPrefs.usageScanProviders).toEqual(["claude"]);
    for (const call of usageStatsMock.mock.calls) expect(call).toEqual([DEFAULT_SCAN_DAYS, ["claude"]]);
    expect(screen.getByText(t("settings.stats.providers.excluded", { name: "Codex" }))).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: t("settings.stats.providers.include", { name: "Codex" }) }));
    expect(useStore.getState().uiPrefs.usageScanProviders).toEqual(["claude", "codex"]);
    expect(useStore.getState().uiPrefs.hiddenUsageProviders).toEqual(["claude"]);
    expect(usageStatsMock).toHaveBeenLastCalledWith(DEFAULT_SCAN_DAYS, ["claude", "codex"]);
    expect(screen.queryByText(t("settings.stats.providers.excluded", { name: "Codex" }))).toBeNull();
  });

  it("names every provider that is left out, and includes them with one button", async () => {
    useStore.getState().setUiPrefs({ usageScanProviders: [] });
    render(<StatsPage />);
    expect(usageStatsMock).not.toHaveBeenCalled();
    expect(screen.getByText(t("settings.stats.providers.excludedMany", { names: listOf(["Claude", "Codex"]) }))).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: t("settings.stats.providers.includeAll") }));
    expect(useStore.getState().uiPrefs.usageScanProviders).toEqual(["claude", "codex"]);
    expect(usageStatsMock).toHaveBeenCalledWith(DEFAULT_SCAN_DAYS, ["claude", "codex"]);
    await waitFor(() => expect(screen.queryByRole("button", { name: t("settings.stats.providers.includeAll") })).toBeNull());
  });
});

describe("StatsPage 스캔 기간", () => {
  it("기간을 바꾸면 그 창으로 다시 조회한다", async () => {
    render(<StatsPage />);
    await waitFor(() => expect(usageStatsMock).toHaveBeenCalledWith(DEFAULT_SCAN_DAYS, ["claude", "codex"]));

    fireEvent.click(screen.getByRole("combobox", { name: "스캔 기간" }));
    fireEvent.click(await screen.findByRole("option", { name: "최근 14일" }));

    await waitFor(() => expect(usageStatsMock).toHaveBeenCalledWith(14, ["claude", "codex"]));
  });
});

describe("StatsPage 스캔 상태", () => {
  it("기본 기간은 42일이 아니라 짧게 — 첫 스캔에 1분을 기다리게 하지 않는다", async () => {
    // 실측: 캐시가 빈 42일 스캔은 62초였다. 기본값이 그걸 강제하면 안 된다.
    render(<StatsPage />);
    await waitFor(() => expect(usageStatsMock).toHaveBeenCalled());

    expect(DEFAULT_SCAN_DAYS).toBeLessThan(42);
    expect(usageStatsMock).toHaveBeenCalledWith(DEFAULT_SCAN_DAYS, ["claude", "codex"]);
    expect(usageStatsMock.mock.calls.map(([days]) => days)).not.toContain(42);
  });

  it("고른 기간을 저장해 다시 열어도 유지한다", async () => {
    render(<StatsPage />);
    await waitFor(() => expect(usageStatsMock).toHaveBeenCalled());

    fireEvent.click(screen.getByRole("combobox", { name: "스캔 기간" }));
    fireEvent.click(await screen.findByRole("option", { name: /최근 30일/ }));

    await waitFor(() => expect(usageStatsMock).toHaveBeenCalledWith(30, ["claude", "codex"]));
    expect(useStore.getState().uiPrefs?.usageScanDays).toBe(30);
  });

  it("스캔이 실패하면 '스캔 중'이 아니라 실패라고 말하고 재시도를 준다", async () => {
    usageStatsMock.mockRejectedValue(new Error("boom"));
    render(<StatsPage />);

    expect(await screen.findByText(/스캔 실패/)).toBeTruthy();
    expect(screen.queryByText(/로그 스캔 중/)).toBeNull();

    usageStatsMock.mockResolvedValue({ claude: EMPTY_STATS, codex: EMPTY_STATS });
    fireEvent.click(screen.getByRole("button", { name: "다시 시도" }));
    await waitFor(() => expect(screen.queryByText(/스캔 실패/)).toBeNull());
  });

  it("스캔 중에는 취소를 주고, 취소 후 늦게 온 결과는 버린다", async () => {
    let resolveScan: (v: unknown) => void = () => {};
    usageStatsMock.mockReturnValue(new Promise((r) => { resolveScan = r; }));
    render(<StatsPage />);

    expect(await screen.findByText(/로그 스캔 중/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "취소" }));
    expect(screen.getByText("스캔을 취소했습니다.")).toBeTruthy();

    resolveScan({ claude: EMPTY_STATS, codex: EMPTY_STATS });
    await waitFor(() => expect(screen.getByText("스캔을 취소했습니다.")).toBeTruthy());
    expect(screen.queryByText(/로그 스캔 중/)).toBeNull();
  });
});

describe("StatsPage 레이아웃 (시안 2527:77100 / 2527:78081)", () => {
  it("카드 없이 구획으로 나눈다", async () => {
    const { container } = render(<StatsPage />);
    await waitFor(() => expect(usageStatsMock).toHaveBeenCalled());

    // 720px 카드(rounded-xl border bg-background)가 다시 붙으면 실패한다.
    // 통계·공급자 카드는 rounded-[12px]라 여기에 걸리지 않는다.
    expect(container.querySelector('[class*="rounded-xl"]')).toBeNull();
    // 구획 경계는 hairline 하나뿐이다.
    expect(container.querySelectorAll("section").length).toBe(3);
  });
});
