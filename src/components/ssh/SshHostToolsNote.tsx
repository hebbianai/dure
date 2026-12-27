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
			if (!hostToolsFailure(error)) void showSshFailureToast(error, (detail) => detail);
		} finally {
			setBusy(false);
		}
	};
	return (
		// 30px is the row's padding, its glyph and the gap: under the name.
		<div className="flex flex-col items-start gap-1 pr-2 pb-2 pl-[30px] text-meta text-sidebar-foreground/70">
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
