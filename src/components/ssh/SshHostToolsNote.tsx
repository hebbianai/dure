import { useState } from "react";
import { Button } from "@/components/ui/button";
import { WholeWords } from "@/components/ui/whole-words";
import { t } from "@/lib/i18n";
import { failHostTools, updateHostTools, useHostToolsNote } from "@/lib/ssh/hostTools";
import { hostToolsFailure, hostToolsNotSetUp } from "@/lib/ssh/hostToolsFailure";
import { showSshFailureToast } from "@/lib/ssh/sshFailureToast";
import { sshRefusalOf } from "@/lib/ssh/sshHostRefusal";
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
			// The app has told the row why a download failed.
			if (hostToolsFailure(error)) return;
			const refusal = await sshRefusalOf(error);
			failHostTools(host, refusal?.message ?? hostToolsNotSetUp(error, host.name));
			// What to do about a refused key is a command, which the row can't hold.
			if (refusal) void showSshFailureToast(error, (detail) => detail);
		} finally {
			setBusy(false);
		}
	};
	return (
		<div className="flex flex-col items-start gap-1.5 pt-1.5 text-xs text-muted-foreground">
			<p role={note.failed ? "status" : undefined} className="break-words tabular-nums">
				<WholeWords text={note.text} />
			</p>
			{note.failed && (
				<Button type="button" variant="outline" size="xs" disabled={busy} onClick={() => void retry()}>
					{t("common.retry")}
				</Button>
			)}
		</div>
	);
}
