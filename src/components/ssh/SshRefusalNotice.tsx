import { KeyRound, SquareTerminal } from "lucide-react";
import { type ReactNode, useState } from "react";
import { CopyableCommand } from "@/components/common/CopyableCommand";
import { useSshHostFiledUnder } from "@/components/ssh/useSshKeyAskState";
import { useSshRefusal } from "@/components/ssh/useSshRefusal";
import { Button } from "@/components/ui/button";
import { useInDialog } from "@/components/ui/dialog";
import { Titled } from "@/components/ui/tooltip";
import { t } from "@/lib/i18n";
import { noteSshRetry, type SshRefusalView } from "@/lib/ssh/sshHostRefusal";
import { askOnSshKeyCard, type SshKeyCardOffer } from "@/lib/ssh/sshHostTrust";
import { showErrorToast, showToast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { typedCommandTerminal } from "@/lib/workspace/dock/typedCommandTerminal";
import { isMainWindow } from "@/lib/workspace/window/windows";
import type { SshHostConfig } from "@/types";

/** Why Dure did not log in to a Host and what to do about it: the sentence,
 *  then each step with its command on a line of its own. */
export function SshRefusalNotice({
	refusal,
	hostId,
	titled = false,
	onRetry,
	busy = false,
	leaveDialog,
	className,
}: {
	refusal: SshRefusalView;
	/** The Host the screen is opening, when known, so two Hosts at one address
	 *  still offer Check in Dure for the right Host. */
	hostId?: string | null;
	/** Whether the sentence stands above it already, as a dialog's title. */
	titled?: boolean;
	onRetry?: () => void;
	busy?: boolean;
	leaveDialog?: () => void;
	className?: string;
}) {
	// A dialog would stay in front of the terminal, and of the corner's card.
	const reachable = !useInDialog() || leaveDialog;
	// An unknown key of a Host the app lists can wait on the main window's
	// card instead.
	const filed = useSshHostFiledUnder(refusal.askName, hostId);
	const cardHost = filed && reachable && isMainWindow() ? filed : undefined;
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
				const card = index === 0 ? cardHost : undefined;
				// The sentence leads with the button that comes first.
				const said = card ? t("ssh.refusal.acceptInDure") : text;
				return (
					<div key={text} className="space-y-1.5">
						<p className="break-words text-muted-foreground" data-selectable>
							{said}
						</p>
						{command && (
							<CopyableCommand command={command} wrap className="w-full" />
						)}
						{(open || retry || card) && (
							<div className="flex flex-wrap gap-1.5">
								{card && <KeyCardButton host={card} leaveDialog={leaveDialog} />}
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

/** What the person is told where checking the key raised no card. */
const NO_CARD: Record<Exclude<SshKeyCardOffer["state"], "waiting">, string> = {
	trusted: "ssh.keyAsk.alreadyTrusted",
	declined: "ssh.refusal.cardDeclined",
	otherwise: "ssh.refusal.cardOtherwise",
	unread: "ssh.refusal.cardUnread",
};

/** Checks the refused Host's key so it waits on the corner's card, beside
 *  the command that accepts it in a terminal. */
function KeyCardButton({
	host,
	leaveDialog,
}: {
	host: SshHostConfig;
	leaveDialog?: () => void;
}) {
	const [busy, setBusy] = useState(false);
	const check = async () => {
		setBusy(true);
		try {
			const card = await askOnSshKeyCard(host);
			// The card stands in the corner, behind any dialog.
			if (card.state === "waiting") leaveDialog?.();
			else showToast(t(NO_CARD[card.state]));
		} catch (error) {
			console.warn("[ssh key card]", error);
			showErrorToast(t("ssh.refusal.cardUnread"));
		} finally {
			setBusy(false);
		}
	};
	return (
		<Titled title={t("ssh.refusal.checkInDureHint")}>
			<Button type="button" size="xs" variant="outline" onClick={check} disabled={busy}>
				<KeyRound />
				{t("ssh.refusal.checkInDure")}
			</Button>
		</Titled>
	);
}

/** A failure from a Host: the notice for a refused host key, `children` (the
 *  screen's own way to show `error`) for any other. `busy` holds Try again
 *  while the screen is already trying. */
export function SshFailure({
	error,
	hostId,
	onRetry,
	busy,
	leaveDialog,
	className,
	children,
}: {
	error: string | null | undefined;
	/** The Host the screen is opening, when known. */
	hostId?: string | null;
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
			hostId={hostId}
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
