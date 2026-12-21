import { TextSettings } from "./AppearancePage";
import { EditorSettings } from "./GeneralPage";
import { PageTitle } from "@/components/settings/PageTitle";
import {
	SettingSwitch,
	SettingsSection,
} from "@/components/settings/SettingsSection";
import { useInterfaceMode } from "@/components/workspace/useInterfaceMode";
import { t } from "@/lib/i18n";
import { useStore } from "@/store";

/** Terminal settings backed by active structured-surface behavior. */
export function TerminalPage() {
	const prefs = useStore((state) => state.terminalPrefs);
	const set = useStore((state) => state.setTerminalPrefs);
	const mode = useInterfaceMode();
	const finalResponseOnly = useStore(
		(state) => state.uiPrefs.agentFinalResponseOnly,
	);
	const setUiPrefs = useStore((state) => state.setUiPrefs);

	return (
		<>
			<PageTitle title={t("settings.nav.terminal")} />
			<div className="flex w-full flex-col">
				<TextSettings />
				{mode === "pro" && (
					<SettingsSection
						label={t("settings.terminal.section.agentResponses")}
					>
						<SettingSwitch
							name="terminal.finalResponseOnly"
							checked={finalResponseOnly === true}
							onChange={(agentFinalResponseOnly) =>
								setUiPrefs({ agentFinalResponseOnly })
							}
						/>
					</SettingsSection>
				)}
				<SettingsSection label={t("settings.terminal.section.interaction")}>
					<SettingSwitch
						name="terminal.copyOnSelect"
						checked={prefs.copyOnSelect}
						onChange={(copyOnSelect) => set({ copyOnSelect })}
					/>

					<SettingSwitch
						name="terminal.osc52"
						checked={prefs.osc52}
						onChange={(osc52) => set({ osc52 })}
					/>
				</SettingsSection>
				<EditorSettings />
			</div>
		</>
	);
}
