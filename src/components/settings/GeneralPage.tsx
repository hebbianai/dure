import { DefaultProvider } from "@/components/settings/AgentLaunchPreferences";
import { DictationModelSection } from "@/components/settings/DictationModelSection";
import { HeavyTurnLimitSetting } from "@/components/settings/HeavyTurnLimitSetting";
import { WorkingAgentsLimitSetting } from "@/components/settings/WorkingAgentsLimitSetting";
import { LanguageSelectOptions } from "@/components/settings/LanguageSelectOptions";
import { Button } from "@/components/ui/button";
import { Segmented } from "@/components/ui/segmented";
import { SettingRow, SettingSwitch, SettingsSection } from "@/components/settings/SettingsSection";
import { SelectField, SelectOption } from "@/components/ui/select-field";
import { langSettingFrom, t } from "@/lib/i18n";
import {
  hiddenAgentToolbarControlDescriptors,
  withAgentToolbarControlRestored,
} from "@/lib/workspace/pane/agentToolbarControls";
import { agentSpawnInteractionPreference, resolveEffectiveInterfaceMode } from "@/lib/workspace/pane/interfaceMode";
import { useGeneralPageState } from "./useGeneralPageState";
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
      <DictationModelSection />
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

      <SettingSwitch name="general.markdownReviewNotes" checked={ui.markdownReviewNotes} onChange={(v) => setUi({ markdownReviewNotes: v })} />
    </SettingsSection>
  );
}

export function AgentSettings() {
  const { ui, setUi } = useGeneralPageState();
  return (
    <SettingsSection first label={t("settings.agents.new")} className="gap-3">
      <DefaultProvider showUpgrade />
      <SettingRow
        shownTitle={<span data-part="pane">{t("settings.general.defaultAgentPane.title")}</span>}
        title={t("settings.general.defaultAgentPane.title")}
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
      <WorkingAgentsLimitSetting />
      <HeavyTurnLimitSetting />
    </SettingsSection>
  );
}
