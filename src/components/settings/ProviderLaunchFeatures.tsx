import { ProviderGlyph } from "@/components/agents/ProviderLogo";
import { SettingRow } from "@/components/settings/SettingsSection";
import { useProviderLaunchFeatures } from "@/components/settings/useAgentLaunchPreferences";
import { Switch } from "@/components/ui/switch";
import { t } from "@/lib/i18n";

/** The provider features Dure turns on when it launches a provider, such as
 * Claude Code's experimental Code Mode. Settings only: first-run setup keeps
 * to the launch preferences a person needs to start. */
export function ProviderLaunchFeatures() {
	const { rows, updating, updateFeature } = useProviderLaunchFeatures();
	return (
		<>
			{rows.map(({ provider, feature, enabled }) => {
				const title = t(`settings.general.launchFeature.${feature}.title`);
				return (
					<SettingRow
						key={`${provider}:${feature}`}
						leading={<ProviderGlyph provider={provider} className="size-5" />}
						title={title}
						desc={t(`settings.general.launchFeature.${feature}.desc`)}
					>
						<Switch
							checked={enabled}
							disabled={updating}
							aria-label={title}
							onCheckedChange={(value) =>
								updateFeature(provider, feature, value)
							}
						/>
					</SettingRow>
				);
			})}
		</>
	);
}
