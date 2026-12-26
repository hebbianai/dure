import { useCallback, useEffect, useState } from "react";
import { KeepWhole } from "@/components/common/KeepWhole";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import { confirmServerId, type ServerIdNotice, serverIdNotices } from "@/lib/ipc/serverIds";
import { refusalDetails } from "@/lib/settings/serverPhones";
import { showErrorToast } from "@/lib/toast";
import { isMainWindow } from "@/lib/workspace/window/windows";

/** The servers whose ID the person has to look at, read with each `pass` of the
 *  backends watch and after each answer. */
export function useServerIds(pass: unknown): {
	notices: readonly ServerIdNotice[];
	readAgain: () => void;
} {
	const [notices, setNotices] = useState<readonly ServerIdNotice[]>([]);
	const [reads, setReads] = useState(0);
	useEffect(() => {
		void pass;
		void reads;
		let current = true;
		serverIdNotices().then(
			(read) => current && setNotices(read),
			(error) => console.error("[server ids]", error),
		);
		return () => {
			current = false;
		};
	}, [pass, reads]);
	return { notices, readAgain: useCallback(() => setReads((count) => count + 1), []) };
}

/** Under a server's row: this app sends it no answer, and why. The person
 *  confirms its ID here, unless another server reports the same one. */
export function ServerIdLine({
	notice,
	server,
	nameOf,
	onAnswered,
}: {
	notice: ServerIdNotice;
	server: string;
	nameOf: (profileId: string) => string;
	onAnswered: () => void;
}) {
	const [busy, setBusy] = useState(false);
	const other = notice.sharedWith === null ? undefined : nameOf(notice.sharedWith);
	const confirm = async () => {
		setBusy(true);
		try {
			await confirmServerId(notice);
		} catch (error) {
			showErrorToast(t("settings.backends.serverId.failed", { error: refusalDetails(error) }));
		} finally {
			setBusy(false);
			onAnswered();
		}
	};
	return (
		<div data-server-id className="flex flex-col items-start gap-2">
			<span className="text-xs text-status-warn">
				<KeepWhole
					text={
						other === undefined
							? t(`settings.backends.serverId.${notice.news}`)
							: t("settings.backends.serverId.shared", { other })
					}
					name={other}
				/>
			</span>
			{other === undefined && !isMainWindow() && (
				<span className="text-xs text-muted-foreground">
					{t("settings.backends.serverId.mainWindow")}
				</span>
			)}
			{other === undefined && isMainWindow() && (
				<Button
					type="button"
					size="sm"
					variant="outline"
					disabled={busy}
					aria-label={`${t("settings.backends.serverId.confirm")}: ${server}`}
					onClick={() => void confirm()}
				>
					{t("settings.backends.serverId.confirm")}
				</Button>
			)}
		</div>
	);
}
