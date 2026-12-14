import { KeyRound } from "lucide-react";
import { Popover } from "radix-ui";
import { useEffect, useId, useRef, useState } from "react";
import { Button, ConfirmationButton } from "@/components/ui/button";
import { ErrorText } from "@/components/ui/error-text";
import { Titled } from "@/components/ui/tooltip";
import { t } from "@/lib/i18n";
import { type SshAcceptedKey, sshHostKeyWithdraw } from "@/lib/ipc";
import { errorMessage } from "@/lib/payloadGuards";
import { acceptedOn, acceptedViaKey } from "@/lib/ssh/dureAcceptedKeys";
import { MENU_SIDE_OFFSET } from "@/lib/ui/menuSurface";

/** The mark on a Host's row whose key was accepted in Dure, and what it
 *  opens: the key, how and when it was accepted, and Stop trusting. */
export function SshAcceptedKeyMark({
	keys,
}: {
	keys: readonly SshAcceptedKey[];
}) {
	const [open, setOpen] = useState(false);
	const [trigger, setTrigger] = useState<HTMLButtonElement | null>(null);
	const title = t("ssh.acceptedKey.title");
	return (
		<Popover.Root open={open} onOpenChange={setOpen}>
			<Titled title={title}>
				<Popover.Trigger asChild>
					<button
						ref={setTrigger}
						type="button"
						data-slot="ssh-accepted-key-mark"
						aria-label={title}
						className="flex shrink-0 items-center rounded-sm text-muted-foreground outline-none hover:text-sidebar-foreground focus-visible:ring-1 focus-visible:ring-ring"
						// The row opens a terminal on click and Enter.
						onClick={(event) => event.stopPropagation()}
						onKeyDown={(event) => event.stopPropagation()}
					>
						<KeyRound className="size-3" aria-hidden />
					</button>
				</Popover.Trigger>
			</Titled>
			<Popover.Portal container={trigger?.ownerDocument.body}>
				<Popover.Content
					data-slot="ssh-accepted-key"
					aria-label={title}
					side="bottom"
					align="start"
					sideOffset={MENU_SIDE_OFFSET}
					collisionPadding={8}
					// The popover renders inside the Host's row, which opens a
					// terminal on click and its menu on a right click.
					onClick={(event) => event.stopPropagation()}
					onContextMenu={(event) => event.stopPropagation()}
					className="z-50 flex w-80 max-w-[calc(100vw-16px)] origin-(--radix-popover-content-transform-origin) flex-col gap-3 rounded-lg bg-popover p-3 text-popover-foreground shadow-menu inset-ring-1 inset-ring-border outline-none duration-150 data-open:animate-in data-open:fade-in-0 data-open:zoom-in-95 motion-reduce:animate-none motion-reduce:transform-none motion-reduce:duration-0"
				>
					<p className="text-xs font-medium">{title}</p>
					{keys.map((key) => (
						<AcceptedKeyFacts
							key={`${key.name} ${key.fingerprint}`}
							accepted={key}
							onTakenBack={() => {
								if (keys.length === 1) setOpen(false);
							}}
						/>
					))}
				</Popover.Content>
			</Popover.Portal>
		</Popover.Root>
	);
}

function AcceptedKeyFacts({
	accepted,
	onTakenBack,
}: {
	accepted: SshAcceptedKey;
	onTakenBack: () => void;
}) {
	const [confirming, setConfirming] = useState(false);
	const [busy, setBusy] = useState(false);
	const [failure, setFailure] = useState<string>();
	const effectId = useId();
	const confirmRef = useRef<HTMLButtonElement>(null);
	// Armed, Enter answers Stop trusting and Tab reaches Cancel, as every
	// in-place confirm does.
	useEffect(() => {
		if (confirming) confirmRef.current?.focus();
	}, [confirming]);
	const day = acceptedOn(accepted.at);
	const via = t(acceptedViaKey(accepted.via));
	const stop = async () => {
		setBusy(true);
		setFailure(undefined);
		try {
			await sshHostKeyWithdraw(accepted.hostId, accepted.fingerprint);
			setConfirming(false);
			onTakenBack();
		} catch (error) {
			setFailure(t("ssh.acceptedKey.stopFailed", { error: errorMessage(error) }));
		} finally {
			setBusy(false);
		}
	};
	return (
		<div data-slot="ssh-accepted-key-facts" className="flex flex-col gap-1.5">
			<p className="font-mono text-meta leading-4 break-all select-text">
				<span className="text-muted-foreground">{accepted.keyType}</span>{" "}
				{accepted.fingerprint}
			</p>
			<p className="text-meta text-muted-foreground">
				{day ? t("ssh.acceptedKey.when", { via, date: day }) : via}
			</p>
			<p className="text-meta text-muted-foreground">
				{t("ssh.acceptedKey.scope")}
			</p>
			{accepted.pinnedByProfiles.length > 0 && (
				<p className="text-meta text-muted-foreground">
					{t("ssh.acceptedKey.profiles", {
						profiles: accepted.pinnedByProfiles.join(", "),
					})}
				</p>
			)}
			<ErrorText className="text-meta">{failure}</ErrorText>
			{confirming ? (
				// The sentence is the question; its answers stand where Stop
				// trusting stood. The question names the group for a reader.
				<div
					role="alertdialog"
					aria-label={t("ssh.acceptedKey.stopQuestion")}
					aria-describedby={effectId}
					className="flex flex-col gap-2"
				>
					<p id={effectId} className="text-meta text-muted-foreground">
						{t("ssh.acceptedKey.stopEffect")}
					</p>
					<div className="flex justify-end gap-2">
						<ConfirmationButton
							type="button"
							variant="glass"
							size="xs"
							className="text-meta"
							disabled={busy}
							onClick={() => setConfirming(false)}
						>
							{t("common.cancel")}
						</ConfirmationButton>
						<ConfirmationButton
							ref={confirmRef}
							type="button"
							variant="destructive"
							size="xs"
							className="text-meta"
							disabled={busy}
							onClick={() => void stop()}
						>
							{t("ssh.acceptedKey.stop")}
						</ConfirmationButton>
					</div>
				</div>
			) : (
				<Button
					type="button"
					variant="ghost"
					size="xs"
					className="self-end text-meta"
					onClick={() => setConfirming(true)}
				>
					{t("ssh.acceptedKey.stop")}
				</Button>
			)}
		</div>
	);
}
