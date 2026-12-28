// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { LaunchPermissions } from "./AgentLaunchPreferences";
import { ProviderLaunchFeatures } from "./ProviderLaunchFeatures";
import { InterfaceSettings, AgentSettings, EditorSettings } from "@/components/settings/GeneralPage";
import { t } from "@/lib/i18n";
import { DEFAULT_UI_PREFS, useStore } from "@/store";
import { normalizePersistedState, persistedSlice } from "@/lib/persistence/persistedAppState";

function GeneralSettings() {
  return <><InterfaceSettings /><AgentSettings /><LaunchPermissions /><ProviderLaunchFeatures /><EditorSettings /></>;
}

afterEach(() => {
  cleanup();
  vi.unstubAllEnvs();
  useStore.setState({
    language: "system",
    uiPrefs: { ...DEFAULT_UI_PREFS },
    providerLaunchDefaults: null,
    providerLaunchDefaultsBackend: null,
    providerLaunchDefaultsProfileId: null,
    providerLaunchDefaultsError: null,
  });
});

describe("GeneralPage", () => {

  it("lets public builds select Beta, persist it, and return to Basic", () => {
    vi.stubEnv("PROD", true);
    useStore.setState({ uiPrefs: { ...DEFAULT_UI_PREFS } });
    const agents = useStore.getState().agents;
    const view = render(<GeneralSettings />);
    const basic = () => screen.getByRole("radio", { name: t("settings.general.interfaceMode.basic") });
    const beta = () => screen.getByRole("radio", { name: t("settings.general.interfaceMode.pro") });
    expect(basic().getAttribute("aria-checked")).toBe("true");
    expect(screen.getByRole("radio", { name: t("settings.general.defaultAgentPane.chat") })).toBeTruthy();
    fireEvent.click(beta());
    expect(useStore.getState().uiPrefs.interfaceMode).toBe("pro");
    const roundTrip = normalizePersistedState(JSON.parse(JSON.stringify(persistedSlice(useStore.getState()))));
    expect(roundTrip.uiPrefs.interfaceMode).toBe("pro");
    view.unmount();
    useStore.setState({ uiPrefs: roundTrip.uiPrefs });
    render(<GeneralSettings />);
    expect(beta().getAttribute("aria-checked")).toBe("true");
    expect(screen.getByRole("radio", { name: t("settings.general.defaultAgentPane.chat") })).toBeTruthy();
    fireEvent.click(basic());
    expect(useStore.getState().uiPrefs.interfaceMode).toBe("basic");
    expect(screen.getByRole("radio", { name: t("settings.general.defaultAgentPane.chat") })).toBeTruthy();
    expect(useStore.getState().agents).toBe(agents);
  });

  it.each([
    ["basic", false],
    ["pro", true],
  ] as const)("lets the %s interface choose new Agent panes and persists the choice without changing existing agents", (interfaceMode, production) => {
    vi.stubEnv("PROD", production);
    useStore.setState((state) => ({ uiPrefs: { ...state.uiPrefs, interfaceMode } }));
    const agents = useStore.getState().agents;
    const view = render(<GeneralSettings />);
    const chat = () => screen.getByRole("radio", { name: t("settings.general.defaultAgentPane.chat") });
    const terminal = () => screen.getByRole("radio", { name: t("common.terminal") });
    expect(chat().getAttribute("aria-checked")).toBe("true");
    fireEvent.click(terminal());
    expect(useStore.getState().uiPrefs.defaultAgentPane).toBe("terminal");
    const roundTrip = normalizePersistedState(JSON.parse(JSON.stringify(persistedSlice(useStore.getState()))));
    expect(roundTrip.uiPrefs.defaultAgentPane).toBe("terminal");
    expect(useStore.getState().agents).toBe(agents);
    view.unmount();
    render(<GeneralSettings />);
    expect(terminal().getAttribute("aria-checked")).toBe("true");
    fireEvent.click(chat());
    expect(useStore.getState().uiPrefs.defaultAgentPane).toBe("chat");
  });

  it("keeps the pane choice in a Basic-only build", () => {
    vi.stubEnv("VITE_DURE_INTERFACE_MODE_POLICY", "basic-only");
    useStore.setState((state) => ({ uiPrefs: { ...state.uiPrefs, interfaceMode: "pro", defaultAgentPane: "terminal" } }));
    render(<GeneralSettings />);
    expect(screen.queryByRole("radio", { name: t("settings.general.interfaceMode.pro") })).toBeNull();
    expect(screen.getByRole("radio", { name: t("common.terminal") }).getAttribute("aria-checked")).toBe("true");
  });

  it("offers every language under its own name and stores the one chosen", () => {
    render(<GeneralSettings />);
    fireEvent.click(
      screen.getAllByRole("combobox").find((field) => field.textContent === t("settings.language.defaultEnglish"))!,
    );
    expect(screen.getAllByRole("option").map((option) => option.textContent)).toEqual([
      t("settings.language.defaultEnglish"),
      "English", "中文", "한국어", "日本語", "Español", "Français", "Português",
    ]);
    fireEvent.click(screen.getByRole("option", { name: "Português" }));
    expect(useStore.getState().language).toBe("pt");
  });

  it.each([undefined, false])("keeps saved choices without editor or pinned-tab defaults (%s)", (saved) => {
    const { uiPrefs } = normalizePersistedState({ uiPrefs: saved === undefined ? {} : {
      minimap: false, confirmClosePinnedTab: false, defaultDiffView: "split", defaultDiffFileTree: "hidden",
    } });
    useStore.setState({ uiPrefs });
    render(<GeneralSettings />);
    for (const label of ["미니맵", "고정된 탭을 닫기 전에 확인", "기본 Diff 파일 트리", "기본 차이점 보기", "자동 저장 지연"]) {
      expect.soft(screen.queryByText(label)).toBeNull();
    }
    expect(screen.queryByRole("radio", { name: "나란히" })).toBeNull();
    expect(screen.queryByRole("radio", { name: "숨김" })).toBeNull();
    expect(uiPrefs.autoSaveFiles).toBe(false);
    fireEvent.click(screen.getByRole("switch", { name: t("settings.general.autoSaveFiles.title") }));
    expect(useStore.getState().uiPrefs).toMatchObject({
      autoSaveFiles: true, minimap: saved ?? true, confirmClosePinnedTab: saved ?? true,
      defaultDiffView: saved === undefined ? "inline" : "split",
      defaultDiffFileTree: saved === undefined ? "shown" : "hidden",
    });
  });

  it("hides only the mode selector in Basic-only and preserves hidden-control restore", () => {
    vi.stubEnv("VITE_DURE_INTERFACE_MODE_POLICY", "basic-only");
    useStore.setState((state) => ({
      uiPrefs: {
        ...state.uiPrefs,
        interfaceMode: "pro" as const,
        hiddenToolbarControls: ["launch-model"],
      },
    }));
    render(<GeneralSettings />);

    expect(screen.queryByText(t("settings.general.interfaceMode.title"))).toBeNull();
    expect(screen.getByText(t("settings.general.hiddenControls.title"))).toBeTruthy();
    const restore = screen.getByRole("button", {
      name: t("settings.general.hiddenControls.restore"),
    });
    fireEvent.click(restore);
    expect(useStore.getState().uiPrefs.hiddenToolbarControls).toEqual([]);
  });

  it("backend projection 실패를 같은 영역에 남기고 provider 토글을 잠근다", () => {
    useStore.setState({
      providerLaunchDefaults: null,
      providerLaunchDefaultsError: "provider_launch_defaults_malformed",
    });
    render(<GeneralSettings />);

    expect(screen.getByRole("alert").textContent).toContain(
      t("settings.general.providerDefaults.failed"),
    );
    for (const control of screen.getAllByRole("switch", {
      name: /권한 확인 건너뛰고 실행/,
    })) {
      expect((control as HTMLButtonElement).disabled).toBe(true);
    }
  });

  it("기본 에이전트 칩을 고르면 uiPrefs.defaultProvider에 반영되고 Auto는 지운다", () => {
    render(<GeneralSettings />);

    fireEvent.click(screen.getByRole("radio", { name: /Codex/ }));
    expect(useStore.getState().uiPrefs.defaultProvider).toBe("codex");

    fireEvent.click(
      screen.getByRole("radio", { name: t("settings.general.defaultProvider.auto") }),
    );
    expect(useStore.getState().uiPrefs.defaultProvider).toBeUndefined();
  });
});
