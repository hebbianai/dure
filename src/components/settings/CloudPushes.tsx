import { useEffect, useState } from "react";
import { FilePath } from "@/components/common/FilePath";
import { SettingRow, SettingsSection } from "@/components/settings/SettingsSection";
import { Switch } from "@/components/ui/switch";
import { t } from "@/lib/i18n";
import { BACKEND_FEATURES, backendSupports } from "@/lib/ipc";
import {
	allowCloudPush,
	type CloudPushGrant,
	cloudPushGrants,
	takeBackCloudPush,
} from "@/lib/ipc/dureCloudPush";
import { errorMessage } from "@/lib/payloadGuards";
import { showErrorToast } from "@/lib/toast";
import { formatMoment } from "@/lib/ui/moment";
import { isMainWindow } from "@/lib/workspace/window/windows";

/** The repositories the person said Always for on a cloud agent's question
 *  (#4429), each with its switch. Nothing where there are none. */
export function CloudPushes() {
	const [grants, setGrants] = useState<readonly CloudPushGrant[]>([]);
	useEffect(() => {
		let current = true;
		const read = async () => {
			if (!(await backendSupports(BACKEND_FEATURES.cloudPushAllowed))) return;
			const given = await cloudPushGrants();
			if (current) setGrants(given);
		};
		read().catch((error: unknown) => console.error("[cloud push]", error));
		return () => {
			current = false;
		};
	}, []);
	if (grants.length === 0) return null;
	return (
		<SettingsSection label={t("settings.cloudPush.title")} className="gap-5">
			<p className="text-xs text-muted-foreground">{t("settings.cloudPush.desc")}</p>
			{grants.map((grant) => (
				<CloudPush key={grant.repository} grant={grant} />
			))}
		</SettingsSection>
	);
}

/** One turned off stays while Settings shows it, to be turned on again. */
function CloudPush({ grant: { repository, seenBy, atMs } }: { grant: CloudPushGrant }) {
	const [allowedAtMs, setAllowedAtMs] = useState<number | null>(atMs);
	const [busy, setBusy] = useState(false);
	const change = async (next: boolean) => {
		setBusy(true);
		try {
			await (next ? allowCloudPush(repository, seenBy) : takeBackCloudPush(repository));
			setAllowedAtMs(next ? Date.now() : null);
		} catch (error) {
			showErrorToast(t("settings.cloudPush.failed", { error: errorMessage(error) }));
		} finally {
			setBusy(false);
		}
	};
	const allowed =
		allowedAtMs !== null &&
		[
			t("settings.cloudPush.on", {
				date: formatMoment("dateTime", { dateStyle: "medium", timeStyle: "short" }, allowedAtMs),
			}),
			...(seenBy === "internal" ? [t("settings.cloudPush.companyOnly")] : []),
		].join(" · ");
	return (
		<SettingRow
			title={repository}
			shownTitle={<FilePath path={repository} className="font-sans text-sm" />}
			desc={allowed || undefined}
		>
			<Switch
				checked={allowedAtMs !== null}
				disabled={busy || !isMainWindow()}
				aria-label={`${t("settings.cloudPush.title")}: ${repository}`}
				onCheckedChange={(next) => void change(next)}
			/>
		</SettingRow>
	);
}
