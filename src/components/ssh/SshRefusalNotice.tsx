import { SquareTerminal } from "lucide-react";
import type { ReactNode } from "react";
import { CopyableCommand } from "@/components/common/CopyableCommand";
import { useSshRefusal } from "@/components/ssh/useSshRefusal";
import { Button } from "@/components/ui/button";
import { useInDialog } from "@/components/ui/dialog";
import { Titled } from "@/components/ui/tooltip";
import { t } from "@/lib/i18n";
import { noteSshRetry, type SshRefusalView } from "@/lib/ssh/sshHostRefusal";
import { cn } from "@/lib/utils";
import { typedCommandTerminal } from "@/lib/workspace/dock/typedCommandTerminal";

/** Why Dure did not log in to a Host and what to do about it: the sentence,
 *  then each step with its command on a line of its own. */
export function SshRefusalNotice({
	refusal,
	titled = false,
	onRetry,
	busy = false,
	leaveDialog,
	className,
}: {
	refusal: SshRefusalView;
	/** Whether the sentence stands above it already, as a dialog's title. */
	titled?: boolean;
	onRetry?: () => void;
	busy?: boolean;
	leaveDialog?: () => void;
	className?: string;
}) {
	// A dialog would stay in front of the terminal.
	const reachable = !useInDialog() || leaveDialog;
	return (
		<div
			role={titled ? undefined : "alert"}
			className={cn("w-full max-w-md space-y-2 text-left text-xs", className)}
		>
			{!titled && (
				<p className="break-words text-foreground">{refusal.message}</p>
			)}
			{refusal.steps.map(({ text, command }, index) => {
				const open =
					command && reachable ? typedCommandTerminal(command) : undefined;
				const retry = index === refusal.steps.length - 1 ? onRetry : undefined;
				return (
					<div key={text} className="space-y-1.5">
						<p className="break-words text-muted-foreground" data-selectable>
							{text}
						</p>
						{command && (
							<CopyableCommand command={command} wrap className="w-full" />
						)}
						{(open || retry) && (
							<div className="flex flex-wrap gap-1.5">
								{open && (
									<Titled title={t("ssh.refusal.openInTerminalHint")}>
										<Button
											type="button"
											size="xs"
											variant="outline"
											onClick={() => {
												leaveDialog?.();
												open();
											}}
										>
											<SquareTerminal />
											{t("ssh.refusal.openInTerminal")}
										</Button>
									</Titled>
								)}
								{retry && (
									<Button
										type="button"
										size="xs"
										variant="outline"
										onClick={retry}
										disabled={busy}
									>
										{t("common.retry")}
									</Button>
								)}
							</div>
						)}
					</div>
				);
			})}
			{refusal.notes?.map((note) => (
				<p key={note} className="break-words text-muted-foreground" data-selectable>
					{note}
				</p>
			))}
		</div>
	);
}

/** A failure from a Host: the notice for a refused host key, `children` (the
 *  screen's own way to show `error`) for any other. `busy` holds Try again
 *  while the screen is already trying. */
export function SshFailure({
	error,
	onRetry,
	busy,
	leaveDialog,
	className,
	children,
}: {
	error: string | null | undefined;
	onRetry?: () => void;
	busy?: boolean;
	/** Closes what is in front of the Spaces, for a screen in a dialog. Without
	 *  it, a dialog keeps what the person filled in and offers no terminal. */
	leaveDialog?: () => void;
	className?: string;
	children: ReactNode;
}) {
	const { refusal, pending } = useSshRefusal(error);
	if (pending) return null;
	if (!refusal) return children;
	return (
		<SshRefusalNotice
			refusal={refusal}
			onRetry={
				onRetry &&
				(() => {
					noteSshRetry(error);
					onRetry();
				})
			}
			busy={busy}
			leaveDialog={leaveDialog}
			className={className}
		/>
	);
}
