import { useEffect, useState } from "react";
import { FilePath } from "@/components/common/FilePath";
import { SettingRow, SettingsSection } from "@/components/settings/SettingsSection";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import { BACKEND_FEATURES, backendSupports } from "@/lib/ipc";
import { type CloudUseGrant, cloudUseGrants, takeBackCloudUse } from "@/lib/ipc/dureCloudUse";
import { errorMessage } from "@/lib/payloadGuards";
import { showErrorToast } from "@/lib/toast";
import { cloudProvider } from "@/lib/work/cloudPlace";
import { isMainWindow } from "@/lib/workspace/window/windows";
import type { Provider } from "@/types";

const cloudName = (provider: string) => {
	const cloud = cloudProvider(provider as Provider);
	return cloud?.calledIn?.() ?? cloud?.name ?? provider;
};

/** The repositories the person set to use the cloud when possible (#4429).
 *  Nothing where there are none: New turns it on. */
export function CloudUses() {
	const [grants, setGrants] = useState<readonly CloudUseGrant[]>([]);
	const [busy, setBusy] = useState(false);
	useEffect(() => {
		let current = true;
		const read = async () => {
			if (!(await backendSupports(BACKEND_FEATURES.cloudUseAllowed))) return;
			const given = await cloudUseGrants();
			if (current) setGrants(given);
		};
		read().catch((error: unknown) => console.error("[cloud use]", error));
		return () => {
			current = false;
		};
	}, []);
	const turnOff = async (repository: string) => {
		setBusy(true);
		try {
			await takeBackCloudUse(repository);
			setGrants((all) => all.filter((grant) => grant.repository !== repository));
		} catch (error) {
			showErrorToast(t("settings.cloudPush.failed", { error: errorMessage(error) }));
		} finally {
			setBusy(false);
		}
	};
	if (grants.length === 0) return null;
	return (
		<SettingsSection label={t("settings.cloudUse.title")} className="@container gap-5">
			<p className="text-xs text-muted-foreground">{t("settings.cloudUse.desc")}</p>
			{grants.map(({ repository, clouds }) => (
				<SettingRow
					key={repository}
					align="center"
					wrapsNarrow
					title={repository}
					shownTitle={
						<>
							<FilePath path={repository} className="font-sans text-sm" />
							<span className="text-xs font-normal text-muted-foreground"> · {clouds.map(cloudName).join(", ")}</span>
						</>
					}
				>
					<Button
						variant="outline"
						size="sm"
						disabled={busy || !isMainWindow()}
						aria-label={`${t("settings.backends.messages.turnOff")}: ${repository}`}
						onClick={() => void turnOff(repository)}
					>
						{t("settings.backends.messages.turnOff")}
					</Button>
				</SettingRow>
			))}
		</SettingsSection>
	);
}
