import { useEffect, useState } from "react";
import { useFolderTrustNames } from "@/components/agents/useFolderQuestionNames";
import { FilePath } from "@/components/common/FilePath";
import { SettingsSection } from "@/components/settings/SettingsSection";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import { BACKEND_FEATURES, backendSupports } from "@/lib/ipc";
import {
	type FolderTrustGrant,
	folderTrustGiven,
	takeBackFolderTrust,
} from "@/lib/ipc/dureFolderQuestions";
import { errorMessage } from "@/lib/payloadGuards";
import { showErrorToast } from "@/lib/toast";
import { formatMoment } from "@/lib/ui/moment";
import { visiblePath } from "@/lib/ui/visibleText";
import { isMainWindow } from "@/lib/workspace/window/windows";

/** The person's own login, where accounts take their trust from it. */
const OWN_LOGINS: Record<string, string> = {
	codex: "settings.trustedFolders.codexOwnLogin",
};

/** The folders the person trusted on Dure's card, each with its way back.
 *  Nothing where there are none. */
export function TrustedFolders() {
	const [grants, setGrants] = useState<readonly FolderTrustGrant[]>([]);
	const [reads, setReads] = useState(0);
	// biome-ignore lint/correctness/useExhaustiveDependencies: `reads` is when
	useEffect(() => {
		let current = true;
		backendSupports(BACKEND_FEATURES.folderTrustAnswers)
			.then((supported) => (supported ? folderTrustGiven() : []))
			.then(
				(given) => current && setGrants(given),
				(error) => console.error("[folder trust]", error),
			);
		return () => {
			current = false;
		};
	}, [reads]);
	if (grants.length === 0) return null;
	return (
		<SettingsSection label={t("settings.trustedFolders.title")} className="gap-4">
			<p className="text-xs text-muted-foreground">{t("settings.trustedFolders.desc")}</p>
			{grants.map((grant) => (
				<TrustedFolder
					key={JSON.stringify(grant)}
					grant={grant}
					onTakenBack={() => setReads((count) => count + 1)}
				/>
			))}
		</SettingsSection>
	);
}

function TrustedFolder({
	grant,
	onTakenBack,
}: {
	grant: FolderTrustGrant;
	onTakenBack: () => void;
}) {
	const [busy, setBusy] = useState(false);
	const names = useFolderTrustNames(grant);
	const folder = visiblePath(grant.folder);
	const date = formatMoment("dateTime", { dateStyle: "medium", timeStyle: "short" }, grant.atMs);
	const takeBack = async () => {
		setBusy(true);
		try {
			await takeBackFolderTrust(grant);
			onTakenBack();
		} catch (error) {
			showErrorToast(t("settings.trustedFolders.failed", { error: errorMessage(error) }));
		} finally {
			setBusy(false);
		}
	};
	return (
		<div className="flex w-full items-start gap-3">
			<div className="flex min-w-0 flex-1 flex-col gap-1">
				<p className="text-xs">
					<FilePath path={folder} className="text-xs" />
				</p>
				<p className="text-xs break-words text-muted-foreground">
					{[
						names.provider,
						names.account
							? t("agents.folderTrust.account", { account: names.account })
							: t(OWN_LOGINS[grant.provider] ?? "agents.folderTrust.ownLogin"),
						grant.phone
							? t("settings.trustedFolders.onPhone", { date, phone: grant.phone.name })
							: t("settings.trustedFolders.on", { date }),
					].join(" · ")}
				</p>
			</div>
			{isMainWindow() && (
				<Button
					type="button"
					size="sm"
					variant="outline"
					disabled={busy}
					aria-label={t("settings.trustedFolders.takeBackFolder", { folder })}
					onClick={() => void takeBack()}
				>
					{t("settings.trustedFolders.takeBack")}
				</Button>
			)}
		</div>
	);
}
