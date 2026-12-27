import { usageProviderName, usageProviders } from "@/lib/usage/accountUsageProfiles";
import { Switch } from "@/components/ui/switch";
import { Minus, Plus } from "lucide-react";
import { useEffect, useState } from "react";
import { NumberField } from "@/components/settings/NumberField";
import { Segmented } from "@/components/ui/segmented";
import { SettingRow, SettingSwitch, SettingsSection } from "@/components/settings/SettingsSection";
import { useAccountUsageReport } from "@/components/usage/useAccountUsageReport";
import { useInterfaceMode } from "@/components/workspace/useInterfaceMode";
import { SelectField, SelectOption } from "@/components/ui/select-field";
import { ThemeSchemePicker } from "@/components/settings/ThemeSchemePicker";
import { TerminalFontPreview } from "@/components/terminal/TerminalFontPreview";
import { Separator } from "@/components/ui/separator";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import { type FontFamily, systemFontFamilies } from "@/lib/ipc";
import {
  MAX_SPLITTER_SIZE,
  MIN_SPLITTER_SIZE,
  normalizeSplitterSize,
} from "@/lib/settings/paneLayout";
import {
  MAX_TERMINAL_LINE_HEIGHT,
  MIN_TERMINAL_LINE_HEIGHT,
  normalizeTerminalLineHeight,
  TERMINAL_LINE_HEIGHT_STEP,
} from "@/lib/terminal/renderer/terminalFont";
import {
  DEFAULT_UI_PREFS,
  useAppearancePageState,
} from "@/components/settings/useAppearancePageState";


const BUNDLED_FONT_VALUE = "Geist Mono Variable";

export function TextSettings() {
  const { fontSize, setFontSize, ui, setUi } = useAppearancePageState();
  const [installedFonts, setInstalledFonts] = useState<FontFamily[]>([]);
  useEffect(() => {
    systemFontFamilies()
      .then(fonts => setInstalledFonts(fonts ?? []))
      .catch(() => setInstalledFonts([]));
  }, []);
  // Preserve a saved family even when the system cannot enumerate it.
  const stored = ui.terminalFontFamily;
  const storedMissing =
    stored !== "" &&
    stored !== BUNDLED_FONT_VALUE &&
    !installedFonts.some((f) => f.name === stored);

  return (
    <>
      <SettingsSection first label={t("settings.appearance.section.terminalFont")}>
        {/* 왼쪽 두 줄과 오른쪽 미리보기(320px)가 같은 높이로 선다 */}
        <div className="flex w-full items-stretch gap-6">
          <div className="flex min-w-0 flex-1 flex-col gap-4">
            <SettingRow title={t("settings.appearance.fontFamily.title")} desc={t("settings.appearance.fontFamily.desc")} align="center">
              <SelectField
                value={ui.terminalFontFamily || "__default"}
                onValueChange={(v) =>
                  setUi({ terminalFontFamily: v === "__default" ? "" : v })
                }
                className="w-[166px]"
                contentClassName="max-h-[320px]"
                aria-label={t("settings.appearance.fontFamily.title")}
              >
                <SelectOption value="__default">
                  {t("settings.appearance.fontFamily.systemDefault")}
                </SelectOption>
                {/* 번들 글꼴은 설치 여부와 무관하게 항상 쓸 수 있다. */}
                <SelectOption value={BUNDLED_FONT_VALUE}>Geist Mono</SelectOption>
                {storedMissing && (
                  <SelectOption value={stored}>
                    {t("settings.appearance.fontFamily.notInstalled", { name: stored })}
                  </SelectOption>
                )}
                {installedFonts.map((f) => (
                  <SelectOption key={f.name} value={f.name}>
                    {f.name}
                  </SelectOption>
                ))}
              </SelectField>
            </SettingRow>

            <Separator />

            <SettingRow title={t("settings.appearance.fontSize.title")} desc={t("settings.appearance.fontSize.desc")} align="center">
              <div className="flex items-center gap-2">
                {/* The stepper's two buttons are Button outline at the icon
                    size, and the readout between them wears the same face so
                    the three still read as one control (owner, 2026-09-13:
                    pre-September frames follow the primitives). */}
                <Button
                  type="button"
                  variant="outline"
                  size="icon"
                  aria-label={t("settings.appearance.fontSize.decrease")}
                  onClick={() => setFontSize((n) => n - 1)}
                >
                  <Minus className="size-[15px]" />
                </Button>
                <span className="flex h-8 w-14 items-center justify-center rounded-md border border-border bg-background text-sm font-medium text-foreground dark:border-input dark:bg-input/30">
                  {fontSize}
                </span>
                <Button
                  type="button"
                  variant="outline"
                  size="icon"
                  aria-label={t("settings.appearance.fontSize.increase")}
                  onClick={() => setFontSize((n) => n + 1)}
                >
                  <Plus className="size-[15px]" />
                </Button>
                <span className="pl-2 text-xs text-muted-foreground">px</span>
              </div>
            </SettingRow>

            <Separator />

            <SettingRow
              title={t("settings.appearance.lineHeight.title")}
              desc={t("settings.appearance.lineHeight.desc")}
              align="center"
            >
              <div className="flex items-center gap-2">
                <NumberField
                  className="h-8 w-16 text-xs"
                  min={MIN_TERMINAL_LINE_HEIGHT}
                  max={MAX_TERMINAL_LINE_HEIGHT}
                  step={TERMINAL_LINE_HEIGHT_STEP}
                  value={ui.terminalLineHeight}
                  onCommit={(raw) =>
                    setUi({ terminalLineHeight: normalizeTerminalLineHeight(raw) })
                  }
                  ariaLabel={t("settings.appearance.lineHeight.title")}
                />
                <span className="text-xs text-muted-foreground">×</span>
              </div>
            </SettingRow>
          </div>
          <TerminalFontPreview />
        </div>
      </SettingsSection>
      <SettingsSection label={t("common.fileExplorer")}>
        <SettingSwitch name="appearance.showGitIgnored" checked={ui.showGitIgnored} onChange={(v) => setUi({ showGitIgnored: v })} />
      </SettingsSection>
    </>
  );
}

export function AppearancePage() {
  const { ui, setUi } = useAppearancePageState();
  const interfaceMode = useInterfaceMode();
  return (
    <>
      <SettingsSection label={t("settings.appearance.theme.title")}>
        <SettingRow
          title={t("settings.appearance.title")}
          desc={t("settings.appearance.theme.desc")}
          align="center"
        >
          <Segmented
            variant="pills"
            value={ui.theme}
            onChange={(v) => setUi({ theme: v })}
            options={[
              { value: "system", label: t("settings.appearance.theme.system") },
              { value: "dark", label: t("settings.appearance.theme.dark") },
              { value: "light", label: t("settings.appearance.theme.light") },
            ]}
          />
        </SettingRow>

        {/* 스킴 갤러리는 제목·설명·카드 격자를 자기가 그린다 — 행 하나가 아니다. */}
        <ThemeSchemePicker />
      </SettingsSection>
      {interfaceMode === "pro" && (
        <>
          <SettingsSection label={t("settings.appearance.section.splitPanes")}>
            <SettingRow
              title={t("settings.appearance.splitter.title")}
              desc={t("settings.appearance.splitter.desc")}
              align="center"
            >
              <div className="flex items-center gap-2">
                <NumberField
                  className="h-8 w-16 text-xs"
                  min={MIN_SPLITTER_SIZE}
                  max={MAX_SPLITTER_SIZE}
                  step={1}
                  value={ui.splitterSize}
                  ariaLabel={t("settings.appearance.splitter.title")}
                  onCommit={(raw) =>
                    setUi({
                      splitterSize: normalizeSplitterSize(raw, DEFAULT_UI_PREFS.splitterSize),
                    })
                  }
                />
                <span className="text-xs text-muted-foreground">px</span>
              </div>
            </SettingRow>
          </SettingsSection>
          <SettingsSection label={t("settings.appearance.section.statusBar")}>
              <SettingSwitch name="appearance.resourceMonitor" checked={ui.showResourceMonitor} onChange={(v) => setUi({ showResourceMonitor: v })} />
          </SettingsSection>
        </>
      )}
    </>
  );
}

export function UsageIndicators() {
  const { accounts, ui, setUi } = useAppearancePageState();
  // Grok Build is listed once its plan was read, also while its ring is hidden.
  const report = useAccountUsageReport("grok", true);
  return (
    <SettingsSection label={t("settings.appearance.section.statusBar")}>
      {usageProviders(accounts, report).map((provider) => {
        const name = usageProviderName(provider);
        const title = t("settings.appearance.usage.title", { provider: name });
        const others = ui.hiddenUsageProviders.filter((p) => p !== provider);
        return (
          <SettingRow
            key={provider}
            title={title}
            desc={t("settings.appearance.usage.desc", { provider: name })}
          >
            <Switch
              checked={!ui.hiddenUsageProviders.includes(provider)}
              aria-label={title}
              onCheckedChange={(v) =>
                setUi({ hiddenUsageProviders: v ? others : [...others, provider] })
              }
            />
          </SettingRow>
        );
      })}
    </SettingsSection>
  );
}
