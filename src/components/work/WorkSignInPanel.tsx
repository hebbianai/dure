import { X } from "lucide-react";
import { BackendSignInDialog } from "@/components/agents/BackendSignInDialog";
import { TerminalView } from "@/components/terminal/TerminalView";
import { IconButton } from "@/components/ui/icon-button";
import type { WorkSignIn } from "@/components/work/useWorkSignIn";
import { cn } from "@/lib/utils";
import { t } from "@/lib/i18n";

/** The terminal of a sign-in under way, beside the conversation. Behind the
 * agent's side panel it goes on. A named login of a remote backend has a
 * dialog instead. */
export function WorkSignInPanel({ signIn: { panel, dialog, signedIn, exited, close }, behind }: {
	signIn: WorkSignIn;
	behind: boolean;
}) {
	if (dialog) return <BackendSignInDialog target={dialog} onSignedIn={signedIn} onClose={close} />;
	if (!panel) return null;
	// The words of the button that opened it, whose "…" says it opens more.
	const title = panel.label.replace(/…$/, "");
	return (
		<aside data-slot="work-sign-in" aria-label={title} className={cn("flex min-h-0 w-[clamp(19rem,45%,28rem)] shrink-0 flex-col border-l border-glass-hairline", behind && "hidden")}>
			<div className="flex items-center gap-2 border-b border-glass-hairline px-3 py-2">
				<span className="flex-1 truncate text-xs">{title}</span>
				<IconButton title={t("common.close")} onClick={close}><X className="size-3.5" /></IconButton>
			</div>
			<SignInTerminal shell={panel.shell} exited={exited} />
		</aside>
	);
}

/** The terminal itself, once it is there. */
export function SignInTerminal({ shell, exited, onFirstPaint }: Pick<WorkSignIn, "exited"> & Pick<NonNullable<WorkSignIn["panel"]>, "shell"> & { onFirstPaint?: () => void }) {
	if (!shell) return <p role="status" className="p-3 text-xs">{t("work.side.terminal.starting")}</p>;
	return (
		<div className="relative flex min-h-0 flex-1 flex-col overflow-hidden">
			<TerminalView
				key={shell.sessionId}
				kind="pty" sessionId={shell.sessionId} surfaceId={shell.ownerId} binding={shell.binding}
				onHmuxSessionExit={({ exitCode }) => exited(exitCode)}
				onFirstPaint={onFirstPaint}
			/>
		</div>
	);
}
