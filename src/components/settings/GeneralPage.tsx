import { AccountRecoverySettings } from "@/components/settings/AccountRecoverySettings";
import { AgentLaunchPreferences } from "@/components/settings/AgentLaunchPreferences";
import { ProviderLaunchFeatures } from "@/components/settings/ProviderLaunchFeatures";
import { LanguageSelectOptions } from "@/components/settings/LanguageSelectOptions";
import { Button } from "@/components/ui/button";
import { NumberField } from "@/components/settings/NumberField";
import { Segmented } from "@/components/ui/segmented";
import { SettingRow, SettingSwitch, SettingsSection } from "@/components/settings/SettingsSection";
import { SelectField, SelectOption } from "@/components/ui/select-field";
import { langSettingFrom, t } from "@/lib/i18n";
import { normalizeAutoSaveDelay } from "@/lib/settings/autoSave";
import {
  hiddenAgentToolbarControlDescriptors,
  withAgentToolbarControlRestored,
} from "@/lib/workspace/pane/agentToolbarControls";
import { agentSpawnInteractionPreference, resolveEffectiveInterfaceMode } from "@/lib/workspace/pane/interfaceMode";
import {
  DEFAULT_UI_PREFS,
  useGeneralPageState,
} from "@/components/settings/useGeneralPageState";
import type { UiPrefs } from "@/store";

export function InterfaceSettings() {
  const { ui, setUi, language, setLanguage } = useGeneralPageState();
  const interfaceMode = resolveEffectiveInterfaceMode(ui.interfaceMode);
  const hiddenControls = hiddenAgentToolbarControlDescriptors({
    hiddenToolbarControls: ui.hiddenToolbarControls,
  });
  const showInterfaceSection = interfaceMode.selectable || hiddenControls.length > 0;

  return (
    <>
      <SettingsSection first label={t("settings.common.app")}>
        <SettingRow
          title={t("settings.general.language.title")}
          desc={t("settings.general.language.desc")}
          align="center"
        >
          <SelectField
            value={language}
            onValueChange={(v) => setLanguage(langSettingFrom(v))}
            className="w-[180px]"
          >
            <LanguageSelectOptions />
          </SelectField>
        </SettingRow>
      </SettingsSection>
      {showInterfaceSection && (
        <SettingsSection label={t("settings.general.section.interface")}>
          {interfaceMode.selectable && (
            <SettingRow
              title={t("settings.general.interfaceMode.title")}
              desc={t("settings.general.interfaceMode.desc")}
              align="center"
            >
              <Segmented
                variant="pills"
                value={interfaceMode.mode}
                onChange={(v) => setUi({ interfaceMode: v })}
                options={[
                  { value: "basic", label: t("settings.general.interfaceMode.basic") },
                  { value: "pro", label: t("settings.general.interfaceMode.pro") },
                ]}
              />
            </SettingRow>
          )}
          {hiddenControls.length > 0 && (
            <SettingRow
              title={t("settings.general.hiddenControls.title")}
              desc={t("settings.general.hiddenControls.desc")}
            >
              <div className="flex flex-col items-end gap-1">
                {hiddenControls.map((control) => (
                  <div key={control.id} className="flex items-center gap-2">
                    <span className="text-xs text-muted-foreground">
                      {t(control.labelKey)}
                    </span>
                    <Button
                      type="button"
                      size="xs"
                      variant="ghost"
                      onClick={() =>
                        setUi({
                          hiddenToolbarControls: withAgentToolbarControlRestored(
                            ui.hiddenToolbarControls,
                            control.id,
                          ),
                        })
                      }
                    >
                      {t("settings.general.hiddenControls.restore")}
                    </Button>
                  </div>
                ))}
              </div>
            </SettingRow>
          )}
        </SettingsSection>
      )}

      <SettingsSection label={t("settings.general.section.navigation")}>
        <SettingRow title={t("settings.general.tabOrder.title")} align="center">
          <SelectField
            value={ui.tabOrder}
            onValueChange={(v) => setUi({ tabOrder: v as UiPrefs["tabOrder"] })}
            className="w-[180px]"
          >
            <SelectOption value="recent">
              {t("settings.general.tabOrder.recent")}
            </SelectOption>
            <SelectOption value="manual">
              {t("settings.general.tabOrder.manual")}
            </SelectOption>
          </SelectField>
        </SettingRow>

        <SettingSwitch name="general.confirmClosePinnedTab" checked={ui.confirmClosePinnedTab} onChange={(v) => setUi({ confirmClosePinnedTab: v })} />
      </SettingsSection>
    </>
  );
}

export function EditorSettings() {
  const { ui, setUi } = useGeneralPageState();
  return (
    <SettingsSection label={t("common.editor")}>
      <SettingSwitch name="general.autoSaveFiles" checked={ui.autoSaveFiles} onChange={(v) => setUi({ autoSaveFiles: v })} />

      <SettingRow
        title={t("settings.general.autoSaveDelay.title")}
        desc={t("settings.general.autoSaveDelay.desc")}
        align="center"
      >
        <div className="flex items-center gap-2">
          {/* Normalize only on commit so partial input remains editable. */}
          <NumberField
            className="h-8 w-[108px] text-xs"
            value={ui.autoSaveDelayMs}
            onCommit={(raw) =>
              setUi({ autoSaveDelayMs: normalizeAutoSaveDelay(raw, DEFAULT_UI_PREFS.autoSaveDelayMs) })
            }
          />
          <span className="text-xs text-muted-foreground">ms</span>
        </div>
      </SettingRow>

      <SettingRow
        title={t("settings.general.defaultDiffView.title")}
        desc={t("settings.general.defaultDiffView.desc")}
        align="center"
      >
        <Segmented
          variant="pills"
          value={ui.defaultDiffView}
          onChange={(v) => setUi({ defaultDiffView: v })}
          options={[
            { value: "inline", label: t("settings.general.defaultDiffView.inline") },
            { value: "split", label: t("settings.general.defaultDiffView.split") },
          ]}
        />
      </SettingRow>

      <SettingRow
        title={t("settings.general.diffWordWrap.title")}
        desc={t("settings.general.diffWordWrap.desc")}
        align="center"
      >
        <Segmented
          variant="pills"
          value={ui.diffWordWrap ? "on" : "off"}
          onChange={(v) => setUi({ diffWordWrap: v === "on" })}
          options={[
            { value: "off", label: t("common.off") },
            { value: "on", label: t("common.on") },
          ]}
        />
      </SettingRow>

      <SettingRow
        title={t("settings.general.diffFileTree.title")}
        desc={t("settings.general.diffFileTree.desc")}
        align="center"
      >
        <Segmented
          variant="pills"
          value={ui.defaultDiffFileTree}
          onChange={(v) => setUi({ defaultDiffFileTree: v })}
          options={[
            { value: "shown", label: t("settings.general.diffFileTree.shown") },
            { value: "hidden", label: t("common.hidden") },
          ]}
        />
      </SettingRow>

      <SettingSwitch name="general.minimap" checked={ui.minimap} onChange={(v) => setUi({ minimap: v })} />

      <SettingSwitch name="general.markdownReviewNotes" checked={ui.markdownReviewNotes} onChange={(v) => setUi({ markdownReviewNotes: v })} />
    </SettingsSection>
  );
}

export function AgentSettings() {
  const { ui, setUi } = useGeneralPageState();
  return (
    <SettingsSection first>
      <SettingRow
        title={t("settings.general.defaultAgentPane.title")}
        desc={t("settings.general.defaultAgentPane.desc")}
        align="center"
      >
        <Segmented<"terminal" | "chat">
          variant="pills"
          value={agentSpawnInteractionPreference(ui) ? "terminal" : "chat"}
          onChange={(defaultAgentPane) => setUi({ defaultAgentPane })}
          options={[
            { value: "terminal", label: t("common.terminal") },
            { value: "chat", label: t("settings.general.defaultAgentPane.chat") },
          ]}
        />
      </SettingRow>
      <AccountRecoverySettings />

      <AgentLaunchPreferences />
      <ProviderLaunchFeatures />
    </SettingsSection>
  );
}
