import { useEffect, useState, useSyncExternalStore } from "react";
import {
	AgentUpdateAutomaticRow,
	AgentUpdateSettingRow,
} from "@/components/agents/AgentUpdateSettingRow";
import { UpdateNoticeCard } from "@/components/common/UpdateNoticeCard";
import {
	SettingRow,
	SettingsSection,
} from "@/components/settings/SettingsSection";
import { useGeneralPageState } from "@/components/settings/useGeneralPageState";
import { WhatsNewDialog } from "@/components/settings/WhatsNewDialog";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { t } from "@/lib/i18n";
import { getsBetaVersions } from "@/lib/ipc/appUpdateFeed";
import { backendCapabilities } from "@/lib/ipc/core";
import {
	APP_UPDATE_SOURCE_REF,
	appUpdateCheckSnapshot,
	checkForAppUpdates,
	subscribeAppUpdateChecks,
} from "@/lib/platform/updater";
import { worktreeReleaseProfile } from "@/lib/platform/worktreeReleaseProfile";
import { useUpdateNoticeSnapshot } from "@/lib/updates/useUpdateNoticeSnapshot";
import { useWhatsNew } from "@/lib/updates/useWhatsNew";
import { isMainWindow } from "@/lib/workspace/window/windows";

export function AppUpdatesSection() {
	const worktreeRelease = worktreeReleaseProfile();
	const [version, setVersion] = useState<string | null>();
	const status = useSyncExternalStore(
		subscribeAppUpdateChecks,
		appUpdateCheckSnapshot,
	);
	const notice = useUpdateNoticeSnapshot().notices.find(
		(entry) => entry.sourceRef === APP_UPDATE_SOURCE_REF,
	);
	const whatsNew = useWhatsNew(version, true);
	const [whatsNewOpen, setWhatsNewOpen] = useState(false);
	// Whether the person takes every version from the Beta feed (#2865).
	const { ui, setUi } = useGeneralPageState();
	const beta = getsBetaVersions(ui);
	useEffect(() => {
		let disposed = false;
		void backendCapabilities().then((capabilities) => {
			if (!disposed) setVersion(capabilities?.packageVersion ?? null);
		});
		return () => {
			disposed = true;
		};
	}, []);

	return (
		<SettingsSection
			label={t("settings.general.appUpdates.section")}
			first
			className="gap-3"
		>
			<SettingRow
				title={t("settings.general.appUpdates.installedVersion")}
				desc={
					version === undefined
						? t("common.loading")
						: (version ?? t("settings.general.appUpdates.versionUnavailable"))
				}
				align="center"
			>
				{whatsNew?.listed && (
					<Button type="button" variant="ghost" onClick={() => setWhatsNewOpen(true)}>
						{t("platform.whatsNew.title")}
					</Button>
				)}
				{!worktreeRelease && (
					<Button
						type="button"
						variant="outline"
						disabled={status === "checking" || notice?.phase === "running"}
						onClick={() => void checkForAppUpdates()}
					>
						{status === "checking"
							? t("settings.general.appUpdates.checking")
							: status === "error"
								? t("common.retry")
								: t("settings.general.appUpdates.check")}
					</Button>
				)}
			</SettingRow>
			<WhatsNewDialog version={version} open={whatsNewOpen} onOpenChange={setWhatsNewOpen} />
			{worktreeRelease && (
				<p className="text-xs text-muted-foreground">
					{t("settings.general.appUpdates.worktreeRebuild")}
				</p>
			)}
			{status === "error" ? (
				<p role="alert" className="text-xs text-destructive">
					{t("settings.general.appUpdates.failed")}
				</p>
			) : status === "checking" || status === "current" ? (
				<p role="status" className="text-xs text-muted-foreground">
					{status === "checking"
						? t("settings.general.appUpdates.checking")
						: status === "current"
							? t("settings.general.appUpdates.current")
							: null}
				</p>
			) : null}
			{notice && <UpdateNoticeCard notice={notice} />}
			{isMainWindow() ? (
				// Rows of their own, at the page's row gap: the section keeps its
				// update lines close to the version. The main window owns the
				// update offer, so the feed is chosen there.
				<div className="mt-3 flex flex-col gap-6">
					{!worktreeRelease && (
						<SettingRow
							title={t("settings.general.appUpdates.betaTitle")}
							desc={t("settings.general.appUpdates.betaDesc")}
						>
							<Switch
								checked={beta}
								onCheckedChange={(on) => {
									setUi({ appUpdateBeta: on });
									// The other feed's offer, if any, replaces this one at once.
									void checkForAppUpdates();
								}}
								aria-label={t("settings.general.appUpdates.betaTitle")}
							/>
						</SettingRow>
					)}
					<AgentUpdateSettingRow />
					<AgentUpdateAutomaticRow />
				</div>
			) : null}
		</SettingsSection>
	);
}
