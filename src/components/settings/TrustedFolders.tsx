import { useEffect, useState } from "react";
import { useFolderTrustNames } from "@/components/agents/useFolderQuestionNames";
import { SettingsSection } from "@/components/settings/SettingsSection";
import { Button } from "@/components/ui/button";
import { readablePath } from "@/lib/agents/folderQuestions";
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
import { isMainWindow } from "@/lib/workspace/window/windows";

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
	const folder = readablePath(grant.folder);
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
				<p className="font-mono text-xs break-words whitespace-pre-wrap select-text">{folder}</p>
				<p className="text-xs break-words text-muted-foreground">
					{[
						names.provider,
						names.account
							? t("agents.folderTrust.account", { account: names.account })
							: t("agents.folderTrust.ownLogin"),
						grant.answeredOn === "window"
							? t("settings.trustedFolders.here", { date })
							: t("settings.trustedFolders.phone", { date, phone: grant.answeredOn.phone }),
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
