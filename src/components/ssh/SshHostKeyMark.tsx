import { KeyRound } from "lucide-react";
import { Popover } from "radix-ui";
import { type ReactNode, useEffect, useId, useRef, useState } from "react";
import { Button, ConfirmationButton } from "@/components/ui/button";
import { ErrorText } from "@/components/ui/error-text";
import { Titled } from "@/components/ui/tooltip";
import { t } from "@/lib/i18n";
import {
	type SshAcceptedKey,
	type SshKeyAsk,
	sshHostKeyAskAgain,
	sshHostKeyWithdraw,
} from "@/lib/ipc";
import { errorMessage } from "@/lib/payloadGuards";
import { acceptedOn, acceptedViaKey } from "@/lib/ssh/dureAcceptedKeys";
import { bringSshKeyCardForward } from "@/lib/ssh/sshKeyCardState";
import { isMainWindow } from "@/lib/workspace/window/windows";
import type { SshHostKeyState } from "@/lib/ssh/sshKeyAsks";
import { MENU_SIDE_OFFSET } from "@/lib/ui/menuSurface";
import { closeWebViewMenu } from "@/lib/ui/webViewMenu";
import { cn } from "@/lib/utils";

const MARK =
	"flex shrink-0 items-center rounded-sm outline-none focus-visible:ring-1 focus-visible:ring-ring";

/** The one key mark on a Host's row, in the state its key is in: accepted in
 *  Dure (it opens the key and Stop trusting), waiting for the person (amber;
 *  in the main window, whose corner holds the card that answers it, it
 *  brings that card to the front), or declined (crossed out; it opens the
 *  key and Ask again, the only way a card comes back for it). */
export function SshHostKeyMark({ state }: { state: SshHostKeyState }) {
	if (state.kind === "waiting" && !isMainWindow()) {
		const title = t("ssh.keyAsk.waitingMark");
		return (
			<Titled title={title}>
				<span
					role="img"
					data-slot="ssh-key-mark"
					data-key-state="waiting"
					aria-label={title}
					className={cn(MARK, "text-status-warn")}
				>
					<KeyRound className="size-3" aria-hidden />
				</span>
			</Titled>
		);
	}
	if (state.kind === "waiting") {
		const { hostId, fingerprint } = state.ask;
		return (
			<Titled title={t("ssh.keyAsk.checkKey")}>
				<button
					type="button"
					data-slot="ssh-key-mark"
					data-key-state="waiting"
					aria-label={t("ssh.keyAsk.waitingMark")}
					className={cn(MARK, "text-status-warn")}
					// The row opens a terminal on click and Enter.
					onClick={(event) => {
						event.stopPropagation();
						bringSshKeyCardForward({ hostId, fingerprint });
					}}
					onKeyDown={(event) => {
						event.stopPropagation();
						if (event.key !== "Enter" && event.key !== " ") return;
						// In place of the click the key would make: one card forward.
						event.preventDefault();
						bringSshKeyCardForward({ hostId, fingerprint });
					}}
				>
					<KeyRound className="size-3" aria-hidden />
				</button>
			</Titled>
		);
	}
	if (state.kind === "accepted") {
		return (
			<KeyMarkPopover
				state="accepted"
				title={t("ssh.acceptedKey.title")}
				icon={<KeyRound className="size-3" aria-hidden />}
				contentSlot="ssh-accepted-key"
			>
				{(close) =>
					state.keys.map((key) => (
						<AcceptedKeyFacts
							key={`${key.name} ${key.fingerprint}`}
							accepted={key}
							onTakenBack={() => {
								if (state.keys.length === 1) close();
							}}
						/>
					))
				}
			</KeyMarkPopover>
		);
	}
	return (
		<KeyMarkPopover
			state="declined"
			title={t("ssh.keyAsk.declinedMark")}
			icon={<CrossedKey />}
			contentSlot="ssh-key-declined"
		>
			{(close) => <DeclinedKeyFacts ask={state.ask} onAskedAgain={close} />}
		</KeyMarkPopover>
	);
}

/** The key, crossed out: one symbol with the accepted and waiting marks. */
function CrossedKey() {
	return (
		<span className="relative flex size-3" aria-hidden>
			<KeyRound className="size-3" />
			<svg
				viewBox="0 0 12 12"
				className="absolute inset-0 size-3"
				fill="none"
				stroke="currentColor"
				strokeWidth="1.1"
				strokeLinecap="round"
			>
				<path d="M1.25 1.25 10.75 10.75" />
			</svg>
		</span>
	);
}

/** A mark that opens what the row knows about its key. */
function KeyMarkPopover({
	state,
	title,
	icon,
	contentSlot,
	children,
}: {
	state: "accepted" | "declined";
	title: string;
	icon: ReactNode;
	contentSlot: string;
	children: (close: () => void) => ReactNode;
}) {
	const [open, setOpen] = useState(false);
	const [trigger, setTrigger] = useState<HTMLButtonElement | null>(null);
	return (
		<Popover.Root open={open} onOpenChange={setOpen}>
			<Titled title={title}>
				<Popover.Trigger asChild>
					<button
						ref={setTrigger}
						type="button"
						data-slot="ssh-key-mark"
						data-key-state={state}
						aria-label={title}
						className={cn(MARK, "text-muted-foreground hover:text-sidebar-foreground")}
						// The row opens a terminal on click and Enter.
						onClick={(event) => event.stopPropagation()}
						onKeyDown={(event) => event.stopPropagation()}
					>
						{icon}
					</button>
				</Popover.Trigger>
			</Titled>
			<Popover.Portal container={trigger?.ownerDocument.body}>
				<Popover.Content
					data-slot={contentSlot}
					aria-label={title}
					side="bottom"
					align="start"
					sideOffset={MENU_SIDE_OFFSET}
					collisionPadding={8}
					// The popover renders inside the Host's row, which opens a
					// terminal on click and its menu on a right click.
					onClick={(event) => event.stopPropagation()}
					onContextMenu={(event) => {
						event.stopPropagation();
						closeWebViewMenu(event.nativeEvent);
					}}
					className="z-50 flex w-80 max-w-[calc(100vw-16px)] origin-(--radix-popover-content-transform-origin) flex-col gap-3 rounded-lg bg-popover p-3 text-popover-foreground shadow-menu inset-ring-1 inset-ring-border outline-none duration-150 data-open:animate-in data-open:fade-in-0 data-open:zoom-in-95 motion-reduce:animate-none motion-reduce:transform-none motion-reduce:duration-0"
				>
					<p className="text-xs font-medium">{title}</p>
					{children(() => setOpen(false))}
				</Popover.Content>
			</Popover.Portal>
		</Popover.Root>
	);
}

function KeyLine({ keyType, fingerprint }: { keyType: string; fingerprint: string }) {
	return (
		<p className="font-mono text-meta leading-4 break-all select-text">
			<span className="text-muted-foreground">{keyType}</span> {fingerprint}
		</p>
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
			<KeyLine keyType={accepted.keyType} fingerprint={accepted.fingerprint} />
			<p className="text-meta text-muted-foreground">
				{day ? t("ssh.acceptedKey.when", { via, date: day }) : via}
			</p>
			<p className="text-meta text-muted-foreground">
				{t("ssh.acceptedKey.scope")}
			</p>
			{accepted.pinnedByProfiles.length > 0 && (
				<p className="text-meta text-muted-foreground">
					{accepted.pinnedByProfiles.length === 1
						? t("ssh.acceptedKey.profiles.one", {
								profile: accepted.pinnedByProfiles[0],
							})
						: t("ssh.acceptedKey.profiles.other", {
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

function DeclinedKeyFacts({
	ask,
	onAskedAgain,
}: {
	ask: SshKeyAsk;
	onAskedAgain: () => void;
}) {
	const [busy, setBusy] = useState(false);
	const [failure, setFailure] = useState<string>();
	const day = acceptedOn(ask.since);
	const askAgain = async () => {
		setBusy(true);
		setFailure(undefined);
		try {
			await sshHostKeyAskAgain(ask.hostId, ask.name, ask.fingerprint);
			onAskedAgain();
		} catch (error) {
			setFailure(t("ssh.keyAsk.askAgainFailed", { error: errorMessage(error) }));
		} finally {
			setBusy(false);
		}
	};
	return (
		<div data-slot="ssh-key-declined-facts" className="flex flex-col gap-1.5">
			<KeyLine keyType={ask.keyType} fingerprint={ask.fingerprint} />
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
		</div>
	);
}
