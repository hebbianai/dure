import { X } from "lucide-react";
import { BackendSignInDialog } from "@/components/agents/BackendSignInDialog";
import { TerminalView } from "@/components/terminal/TerminalView";
import { Button } from "@/components/ui/button";
import { ErrorText } from "@/components/ui/error-text";
import { IconButton } from "@/components/ui/icon-button";
import type { WorkSignIn } from "@/components/work/useWorkSignIn";
import { t } from "@/lib/i18n";
import { cn } from "@/lib/utils";

/** The terminal of a sign-in under way, beside the conversation. Behind the
 * agent's side panel it goes on. A named login of a remote backend has a
 * dialog instead. */
export function WorkSignInPanel({ signIn: { panel, dialog, signedIn, exited, retry, close }, behind }: {
	signIn: WorkSignIn;
	behind: boolean;
}) {
	if (dialog) return <BackendSignInDialog target={dialog} onSignedIn={signedIn} onClose={close} />;
	if (!panel) return null;
	const { title } = panel;
	return (
		<aside data-slot="work-sign-in" aria-label={title} className={cn("flex min-h-0 w-[clamp(19rem,45%,28rem)] shrink-0 flex-col border-l border-glass-hairline", behind && "hidden")}>
			<div className="flex items-center gap-2 border-b border-glass-hairline px-3 py-2">
				<span className="flex-1 truncate text-xs">{title}</span>
				<IconButton title={t("common.close")} onClick={close}><X className="size-3.5" /></IconButton>
			</div>
			<SignInTerminal attemptId={panel.attemptId} shell={panel.shell} exited={exited} />
			<SignInTerminalFooter
				setup={panel.setup}
				failed={panel.failed}
				onRetry={() => void retry()}
				onClose={close}
				variant="panel"
			/>
		</aside>
	);
}

/** The terminal itself, once it is there. */
export function SignInTerminal({
	attemptId,
	shell,
	exited,
	onFirstPaint,
}: Pick<WorkSignIn, "exited"> & Pick<NonNullable<WorkSignIn["panel"]>, "attemptId" | "shell"> & { onFirstPaint?: () => void }) {
	if (!shell) {
		return (
			<p role="status" className="flex-1 p-3 text-xs text-muted-foreground">
				{t("work.side.terminal.starting")}
			</p>
		);
	}
	return (
		<div className="relative flex min-h-0 flex-1 flex-col overflow-hidden">
			<TerminalView
				key={`${attemptId}:${shell.sessionId}`}
				kind="pty"
				sessionId={shell.sessionId}
				surfaceId={shell.ownerId}
				binding={shell.binding}
				plainClickLinks
				onHmuxSessionExit={({ exitCode }) => exited(exitCode, attemptId)}
				onFirstPaint={onFirstPaint}
			/>
		</div>
	);
}

/** Setup leaves the terminal at a prompt. Sign-ins and installers close on
 * success. A failed command stays available to retry or close. */
export function SignInTerminalFooter({
	setup,
	failed,
	onRetry,
	onClose,
	variant,
}: {
	setup?: boolean;
	failed: NonNullable<WorkSignIn["panel"]>["failed"];
	onRetry: () => void;
	onClose: () => void;
	variant: "dialog" | "panel";
}) {
	const secondaryVariant = variant === "dialog" ? "glass" : "outline";
	return (
		<div
			data-slot="sign-in-terminal-footer"
			className={cn(
				"flex flex-wrap items-center justify-between gap-x-3 gap-y-2",
				variant === "panel" && "border-t border-glass-hairline px-3 py-2",
			)}
		>
			{failed ? (
				failed.exitCode !== 0 && <ErrorText className="min-w-0 flex-1">
					{failed.exitCode !== null
						? t("agents.signIn.terminal.exitedWithCode", { code: failed.exitCode })
						: t("agents.signIn.terminal.exitedFailed")}
				</ErrorText>
			) : (
				<p className="min-w-0 flex-1 text-xs text-muted-foreground">
					{setup
						? t("agents.signIn.terminal.closeAfterSetup", { button: t("common.done") })
						: t("agents.signIn.terminal.closesWhenFinished")}
				</p>
			)}
			<div className="ml-auto flex shrink-0 items-center gap-2">
				{failed ? (
					<>
						<Button type="button" variant={secondaryVariant} size="sm" onClick={onClose}>
							{t("common.close")}
						</Button>
						<Button type="button" variant="default" size="sm" onClick={onRetry}>
							{t("common.retry")}
						</Button>
					</>
				) : (
					<Button type="button" variant={secondaryVariant} size="sm" onClick={onClose}>
						{t(setup ? "common.done" : "common.cancel")}
					</Button>
				)}
			</div>
		</div>
	);
}
