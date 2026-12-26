import { X } from "lucide-react";
import { useContext, useEffect, useRef } from "react";
import { createPortal } from "react-dom";
import { BackendSignInDialog, type BackendSignInDialogTarget } from "@/components/agents/BackendSignInDialog";
import { TerminalView } from "@/components/terminal/TerminalView";
import { Button } from "@/components/ui/button";
import { IconButton } from "@/components/ui/icon-button";
import { WorkSignInSide } from "@/components/work/WorkConversationArea";
import { t } from "@/lib/i18n";
import { useFailedStarts } from "@/lib/work/failedStartStore";
import type { FailedStart } from "@/lib/work/failedStart";
import { useWorkStartSignIn } from "@/components/work/useWorkStartSignIn";

/** Login is an explicit action, never a restored side tab or a retry of the first message. */
export function WorkStartSignIn({ start, profile, busy }: {
	start: FailedStart;
	profile: string;
	busy: boolean;
}) {
	const side = useContext(WorkSignInSide);
	const { label, panel, open, close } = useWorkStartSignIn(start, profile);
	if (!side || (!label && !panel)) return null;
	const signedIn = () => useFailedStarts.getState().signedIn(start);
	return (
		<>
			<Button size="xs" variant="outline" disabled={busy || !!panel} onClick={() => { if (side.current) void open(); }}>
				{panel?.label ?? label}
			</Button>
			{panel?.dialog && <StartSignInDialog target={panel.dialog} onSignedIn={signedIn} onClose={close} />}
			{panel?.terminal && side.current && createPortal(
				<aside aria-label={panel.label} className="flex min-h-0 w-[clamp(19rem,45%,28rem)] shrink-0 flex-col border-l border-glass-hairline">
					<div className="flex items-center gap-2 border-b border-glass-hairline px-3 py-2">
						<span className="flex-1 truncate text-xs">{panel.label}</span>
						<IconButton title={t("common.close")} onClick={close}><X className="size-3.5" /></IconButton>
					</div>
					{panel.shell ? (
						<div className="relative flex min-h-0 flex-1 flex-col overflow-hidden">
							<TerminalView
								kind="pty" sessionId={panel.shell.sessionId} surfaceId={panel.shell.ownerId} binding={panel.shell.binding}
								onHmuxSessionExit={({ exitCode }) => {
									if (exitCode === 0) signedIn();
								}}
							/>
						</div>
					) : (
						<p role="status" className="p-3 text-xs">{t("work.side.terminal.starting")}</p>
					)}
				</aside>, side.current,
			)}
		</>
	);
}

/** Answers the start once the dialog is gone: a child's row goes with its
 * answer, and the dialog with the row, before the person could read it. */
function StartSignInDialog({ target, onSignedIn, onClose }: {
	target: BackendSignInDialogTarget; onSignedIn: () => void; onClose: () => void;
}) {
	const answer = useRef<() => void>(undefined);
	useEffect(() => () => answer.current?.(), []);
	return <BackendSignInDialog target={target} onSignedIn={() => { answer.current = onSignedIn; }} onClose={onClose} />;
}
