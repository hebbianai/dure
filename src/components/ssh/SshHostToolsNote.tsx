import { useState } from "react";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import { updateHostTools, useHostToolsNote } from "@/lib/ssh/hostTools";
import { hostToolsFailure } from "@/lib/ssh/hostToolsFailure";
import { showSshFailureToast } from "@/lib/ssh/sshFailureToast";
import type { SshHostConfig } from "@/types";

/** Under a Host's name while its tools download, and after that failed. */
export function SshHostToolsNote({ host, hosts }: { host: SshHostConfig; hosts: readonly SshHostConfig[] }) {
	const note = useHostToolsNote(host);
	const [busy, setBusy] = useState(false);
	if (!note) return null;
	const retry = async () => {
		setBusy(true);
		try {
			await updateHostTools(hosts, host);
		} catch (error) {
			// The row says why a download failed; anything else has no place there.
			if (!hostToolsFailure(error)) {
				void showSshFailureToast(error, (detail, refused) =>
					refused
						? detail
						: t("ssh.hostTools.notSetUp", {
								host: host.name,
								reason: detail.replace(/^(?:[a-z\d]+(?:_[a-z\d]+)+: )+/, ""),
							}),
				);
			}
		} finally {
			setBusy(false);
		}
	};
	return (
		<div className="flex flex-col items-start gap-1.5 pt-1.5 text-xs text-muted-foreground">
			<p role={note.failed ? "status" : undefined} className="break-words tabular-nums">
				{note.text}
			</p>
			{note.failed && (
				<Button type="button" variant="outline" size="xs" disabled={busy} onClick={() => void retry()}>
					{t("common.retry")}
				</Button>
			)}
		</div>
	);
}
