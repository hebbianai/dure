import { KeyRound, ShieldX } from "lucide-react";
import { Popover } from "radix-ui";
import { useState } from "react";
import { Button } from "@/components/ui/button";
import { ErrorText } from "@/components/ui/error-text";
import { Titled } from "@/components/ui/tooltip";
import { t } from "@/lib/i18n";
import { type SshKeyAsk, sshHostKeyAskAgain } from "@/lib/ipc";
import { errorMessage } from "@/lib/payloadGuards";
import { acceptedOn } from "@/lib/ssh/dureAcceptedKeys";
import { MENU_SIDE_OFFSET } from "@/lib/ui/menuSurface";

const MARK =
	"flex shrink-0 items-center rounded-sm outline-none focus-visible:ring-1 focus-visible:ring-ring";

/** The mark on a Host's row whose key waits for the person, or that they
 *  declined. A waiting key is answered on the corner's card. A declined one
 *  opens the key and Ask again, the only way a card comes back for it. */
export function SshKeyAskMark({ ask }: { ask: SshKeyAsk }) {
	if (ask.state === "waiting") {
		const title = t("ssh.keyAsk.waitingMark");
		return (
			<Titled title={title}>
				<span
					role="img"
					data-slot="ssh-key-ask-mark"
					aria-label={title}
					className={`${MARK} text-status-warn`}
				>
					<KeyRound className="size-3" aria-hidden />
				</span>
			</Titled>
		);
	}
	return <DeclinedKeyMark ask={ask} />;
}

function DeclinedKeyMark({ ask }: { ask: SshKeyAsk }) {
	const [open, setOpen] = useState(false);
	const [trigger, setTrigger] = useState<HTMLButtonElement | null>(null);
	const [busy, setBusy] = useState(false);
	const [failure, setFailure] = useState<string>();
	const title = t("ssh.keyAsk.declinedMark");
	const day = acceptedOn(ask.since);
	const askAgain = async () => {
		setBusy(true);
		setFailure(undefined);
		try {
			await sshHostKeyAskAgain(ask.hostId, ask.name, ask.fingerprint);
			setOpen(false);
		} catch (error) {
			setFailure(t("ssh.keyAsk.askAgainFailed", { error: errorMessage(error) }));
		} finally {
			setBusy(false);
		}
	};
	return (
		<Popover.Root open={open} onOpenChange={setOpen}>
			<Titled title={title}>
				<Popover.Trigger asChild>
					<button
						ref={setTrigger}
						type="button"
						data-slot="ssh-key-ask-mark"
						aria-label={title}
						className={`${MARK} text-muted-foreground hover:text-sidebar-foreground`}
						// The row opens a terminal on click and Enter.
						onClick={(event) => event.stopPropagation()}
						onKeyDown={(event) => event.stopPropagation()}
					>
						{/* Not the key of a key Dure trusts: a declined one is refused. */}
						<ShieldX className="size-3" aria-hidden />
					</button>
				</Popover.Trigger>
			</Titled>
			<Popover.Portal container={trigger?.ownerDocument.body}>
				<Popover.Content
					data-slot="ssh-key-declined"
					aria-label={title}
					side="bottom"
					align="start"
					sideOffset={MENU_SIDE_OFFSET}
					collisionPadding={8}
					// Inside the Host's row, which opens a terminal on click and
					// its menu on a right click.
					onClick={(event) => event.stopPropagation()}
					onContextMenu={(event) => event.stopPropagation()}
					className="z-50 flex w-80 max-w-[calc(100vw-16px)] origin-(--radix-popover-content-transform-origin) flex-col gap-1.5 rounded-lg bg-popover p-3 text-popover-foreground shadow-menu inset-ring-1 inset-ring-border outline-none duration-150 data-open:animate-in data-open:fade-in-0 data-open:zoom-in-95 motion-reduce:animate-none motion-reduce:transform-none motion-reduce:duration-0"
				>
					<p className="mb-1.5 text-xs font-medium">{title}</p>
					<p className="font-mono text-meta leading-4 break-all select-text">
						<span className="text-muted-foreground">{ask.keyType}</span>{" "}
						{ask.fingerprint}
					</p>
					{day && (
						<p className="text-meta text-muted-foreground">
							{t("ssh.keyAsk.declinedOn", { date: day })}
						</p>
					)}
					<p className="text-meta text-muted-foreground">
						{t("ssh.keyAsk.declinedEffect")}
					</p>
					<ErrorText className="text-meta">{failure}</ErrorText>
					<Button
						type="button"
						variant="ghost"
						size="xs"
						className="self-end text-meta"
						disabled={busy}
						onClick={() => void askAgain()}
					>
						{t("ssh.keyAsk.askAgain")}
					</Button>
				</Popover.Content>
			</Popover.Portal>
		</Popover.Root>
	);
}
