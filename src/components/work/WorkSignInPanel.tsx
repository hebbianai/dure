import { X } from "lucide-react";
import { useContext } from "react";
import { createPortal } from "react-dom";
import { TerminalView } from "@/components/terminal/TerminalView";
import { IconButton } from "@/components/ui/icon-button";
import type { WorkSignIn } from "@/components/work/useWorkSignIn";
import { WorkSignInSide } from "@/components/work/WorkConversationArea";
import { t } from "@/lib/i18n";

/** The terminal of a sign-in under way, beside the conversation. It closes once
 * that worked, unless `onSignedIn` says what happens then. */
export function WorkSignInPanel({ signIn: { panel, close }, onSignedIn = close }: {
	signIn: WorkSignIn;
	onSignedIn?: () => void;
}) {
	const side = useContext(WorkSignInSide);
	if (!panel || !side?.current) return null;
	return createPortal(
		<aside data-slot="work-sign-in" aria-label={panel.label} className="flex min-h-0 w-[clamp(19rem,45%,28rem)] shrink-0 flex-col border-l border-glass-hairline">
			<div className="flex items-center gap-2 border-b border-glass-hairline px-3 py-2">
				<span className="flex-1 truncate text-xs">{panel.label}</span>
				<IconButton title={t("common.close")} onClick={close}><X className="size-3.5" /></IconButton>
			</div>
			{panel.shell ? (
				<div className="relative flex min-h-0 flex-1 flex-col overflow-hidden">
					<TerminalView
						kind="pty" sessionId={panel.shell.sessionId} surfaceId={panel.shell.ownerId} binding={panel.shell.binding}
						onHmuxSessionExit={({ exitCode }) => {
							if (exitCode === 0) onSignedIn();
						}}
					/>
				</div>
			) : (
				<p role="status" className="p-3 text-xs">{t("work.side.terminal.starting")}</p>
			)}
		</aside>, side.current,
	);
}
