import { useState } from "react";
import { useFolderTrustNames } from "@/components/agents/useFolderQuestionNames";
import { FilePath } from "@/components/common/FilePath";
import { KeepWhole } from "@/components/common/KeepWhole";
import { useHeldAnswers } from "@/components/common/useHeldAnswers";
import { SettingsSection } from "@/components/settings/SettingsSection";
import { useTrustedFolders } from "@/components/settings/useTrustedFolders";
import { Button } from "@/components/ui/button";
import { trustPlace } from "@/lib/agents/folderQuestions";
import { listOf, t } from "@/lib/i18n";
import { type FolderTrustGrant, takeBackFolderTrust } from "@/lib/ipc/dureFolderQuestions";
import {
	goesByOtherApp,
	type PhoneServer,
	refusalDetails,
	unpinnedServerLine,
} from "@/lib/settings/serverPhones";
import { showErrorToast } from "@/lib/toast";
import { formatMoment } from "@/lib/ui/moment";
import { visiblePath } from "@/lib/ui/visibleText";
import { isMainWindow } from "@/lib/workspace/window/windows";

/** The person's own login, where accounts take their trust from it. */
const OWN_LOGINS: Record<string, string> = {
	codex: "settings.trustedFolders.codexOwnLogin",
};

/** The folders the person trusted on Dure's card, here and on each server, each
 *  with its way back. Nothing where there are none. */
export function TrustedFolders() {
	const { places, readAgain } = useTrustedFolders();
	const unread = places.flatMap(({ server, unread }) => (server && unread ? [server.name] : []));
	if (unread.length === 0 && places.every(({ grants }) => grants.length === 0)) return null;
	return (
		<SettingsSection label={t("settings.trustedFolders.title")} className="gap-4">
			<p className="text-xs text-muted-foreground">{t("settings.trustedFolders.desc")}</p>
			{places.flatMap(({ server, grants }) =>
				grants.map((grant) => (
					<TrustedFolder
						key={JSON.stringify([server?.profileId, grant])}
						grant={grant}
						server={server}
						onTakenBack={readAgain}
					/>
				)),
			)}
			{unread.length > 0 && (
				<p className="text-xs break-words text-muted-foreground">
					{t("settings.trustedFolders.unread", { servers: listOf(unread) })}
				</p>
			)}
		</SettingsSection>
	);
}

function TrustedFolder({
	grant,
	server,
	onTakenBack,
}: {
	grant: FolderTrustGrant;
	server?: PhoneServer;
	onTakenBack: () => void;
}) {
	const [busy, setBusy] = useState(false);
	const [taken, setTaken] = useState(false);
	const { answers, pressHandlers } = useHeldAnswers(undefined, taken);
	const names = useFolderTrustNames(grant, server?.profileId);
	const folder = visiblePath(grant.folder);
	const date = formatMoment("dateTime", { dateStyle: "medium", timeStyle: "short" }, grant.atMs);
	const ownLogin = OWN_LOGINS[grant.provider];
	const label = t("settings.trustedFolders.takeBackFolder", { folder });
	const takeBack = async (replace = false) => {
		setBusy(true);
		try {
			await takeBackFolderTrust(grant, server?.profileId, replace);
			setTaken(false);
			onTakenBack();
		} catch (error) {
			const other = goesByOtherApp(error);
			setTaken(other);
			if (other) return;
			// The server may have done it all the same.
			onTakenBack();
			showErrorToast(
				(server && unpinnedServerLine(error, server.name)) ||
					t("settings.trustedFolders.failed", { error: refusalDetails(error) }),
			);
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
					<KeepWhole
						name={server?.name}
						text={[
							names.provider,
							names.account
								? t("agents.folderTrust.account", { account: names.account })
								: t(ownLogin ?? "agents.folderTrust.ownLogin", { where: trustPlace(server?.name) }),
							// The words for Codex's own login name the server already.
							...(server && (names.account || !ownLogin) ? [server.name] : []),
							grant.phone
								? t("settings.trustedFolders.onPhone", { date, phone: grant.phone.name })
								: t("settings.trustedFolders.on", { date }),
						].join(" · ")}
					/>
				</p>
				{taken && server && (
					<div className="mt-1 flex flex-col items-start gap-2" {...pressHandlers}>
						<p role="status" className="text-xs break-words text-status-warn">
							<KeepWhole
								text={t("settings.mobile.answers.otherAppReplace", { server: server.name })}
								name={server.name}
							/>
						</p>
						<div className="flex flex-wrap gap-2">
							<Button
								type="button"
								size="sm"
								variant="outline"
								disabled={busy}
								onClick={() => setTaken(false)}
							>
								{t("common.cancel")}
							</Button>
							<Button
								type="button"
								size="sm"
								variant="outline"
								disabled={busy}
								onClick={(click) => {
									if (answers(click)) void takeBack(true);
								}}
							>
								{t("settings.trustedFolders.replace")}
							</Button>
						</div>
					</div>
				)}
			</div>
			{isMainWindow() && !taken && (
				<Button
					type="button"
					size="sm"
					variant="outline"
					disabled={busy}
					aria-label={server ? `${label}: ${server.name}` : label}
					onClick={() => void takeBack()}
				>
					{t("settings.trustedFolders.takeBack")}
				</Button>
			)}
		</div>
	);
}
