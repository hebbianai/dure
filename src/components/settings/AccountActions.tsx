import { EllipsisVertical, LogIn } from "lucide-react";
import { type ReactNode, useEffect, useMemo, useRef, useState } from "react";
import { ConfirmationButton } from "@/components/ui/button";
import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogFooter,
	DialogHeader,
	DialogTitle,
} from "@/components/ui/dialog";
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuItem,
	DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { t } from "@/lib/i18n";
import { type AccountLoginIdentity, codexSignInWarning } from "@/lib/ipc";
import { detectDesktopPlatform } from "@/lib/workspace/desktop/desktopPlatform";

type CodexWarning = Awaited<ReturnType<typeof codexSignInWarning>>;

// The previous answer sizes a placeholder only. The visible text and
// the sign-in action always use a fresh read. Null is the default login.
const lastWarnings = new Map<string | null, NonNullable<CodexWarning>>();

function useCodexSignInWarning(home: string | null | undefined) {
	const [read, setRead] = useState<{ home: string | null; mode: CodexWarning }>();
	useEffect(() => {
		if (home === undefined) return;
		let current = true;
		void codexSignInWarning(home).catch(() => null).then((mode) => {
			if (!current) return;
			if (mode) lastWarnings.set(home, mode);
			else lastWarnings.delete(home);
			setRead({ home, mode });
		});
		return () => { current = false; };
	}, [home]);
	if (home === undefined) return null;
	return read?.home === home ? read.mode : undefined;
}

function warningText(mode: NonNullable<CodexWarning>) {
	const platform = detectDesktopPlatform();
	const store = platform === "macos" ? t("agents.signIn.keychain")
		: platform === "windows" ? t("agents.signIn.credentialManager")
		: t("agents.signIn.systemKeyring");
	return t(mode === "auto" ? "agents.signIn.codexAuto" : "agents.signIn.codexKeyring", { store });
}

// Radix defers close autofocus, so another control may already have focus.
function returnFocusIfUnclaimed(button: HTMLButtonElement | null) {
	if (!button?.isConnected) return;
	const doc = button.ownerDocument;
	const active = doc.activeElement;
	if (active && active !== doc.body && active !== doc.documentElement) return;
	button.focus();
}

function ConfirmSignIn({ account, warning, onCancel, onConfirm, returnFocus }: {
	account: string;
	warning: string;
	returnFocus: () => void;
	onCancel: () => void;
	onConfirm: () => void;
}) {
	const cancel = useRef<HTMLButtonElement>(null);
	const confirmed = useRef(false);
	return (
		<Dialog open onOpenChange={(open) => !open && onCancel()}>
			<DialogContent
				role="alertdialog"
				className="sm:max-w-md"
				showCloseButton={false}
				onOpenAutoFocus={(event) => {
					event.preventDefault();
					cancel.current?.focus();
				}}
				onCloseAutoFocus={(event) => {
					event.preventDefault();
					if (!confirmed.current) returnFocus();
				}}
			>
				<DialogHeader>
					<DialogTitle className="break-words">
						{t("agents.signIn.againQuestion", { account })}
					</DialogTitle>
					<DialogDescription className="text-pretty">{warning}</DialogDescription>
				</DialogHeader>
				<DialogFooter>
					<ConfirmationButton ref={cancel} variant="glass" onClick={onCancel}>
						{t("common.cancel")}
					</ConfirmationButton>
					<ConfirmationButton
						onClick={() => {
							confirmed.current = true;
							onConfirm();
						}}
					>
						{t("agents.signIn.again")}
					</ConfirmationButton>
				</DialogFooter>
			</DialogContent>
		</Dialog>
	);
}

export type AccountMenuItems = (signIn: ReactNode) => ReactNode;

/** Keep a deliberate sign-in in the menu when the login may be working.
 * The default account has no other actions. A confirmed sign-out already
 * has its own button on the row. `canSignInWorking` offers "Sign in again"
 * even when the login is confirmed working (for providers whose canceled
 * sign-in keeps the working login, such as Claude). */
export function useAccountActions(
	home: string | null | undefined,
	name: string,
	onSignIn: (() => void) | undefined,
	identity: AccountLoginIdentity | null | undefined,
	items?: AccountMenuItems,
	canSignInWorking = false,
) {
	const trigger = useRef<HTMLButtonElement>(null);
	const [confirming, setConfirming] = useState(false);
	// Snapshot before this read can update the cache while identity is pending.
	const last = useMemo(() => home === undefined ? undefined : lastWarnings.get(home), [home]);
	const mode = useCodexSignInWarning(home);
	const pending = identity === undefined || mode === undefined;
	const previous = pending ? last : undefined;
	const warning = !pending && mode && warningText(mode);
	// Else the question would come back by itself after the next sign-in.
	if (confirming && !(warning && onSignIn)) setConfirming(false);
	const signInNote = (warning || previous) && (
		<p
			className="w-full text-meta font-normal tracking-tight whitespace-normal text-muted-foreground data-[reserve]:before:invisible data-[reserve]:before:content-[attr(data-reserve)]"
			data-reserve={previous && warningText(previous)}
			aria-hidden={!warning}
		>
			<span>{warning}</span>
		</p>
	);
	const signIn = onSignIn && !pending && (canSignInWorking || (home !== undefined && (warning || identity?.status === "unknown"))) && (
		<DropdownMenuItem onSelect={() => warning ? setConfirming(true) : onSignIn()}>
			<LogIn />
			{t("agents.signIn.again")}
		</DropdownMenuItem>
	);
	const menu = (items || signIn) && (
		<>
			<DropdownMenu>
				<DropdownMenuTrigger
					ref={trigger}
					className="text-muted-foreground hover:text-foreground"
					data-part="actions"
					title={t("settings.accounts.actionsMenu")}
				>
					<EllipsisVertical className="size-3.5" />
				</DropdownMenuTrigger>
				<DropdownMenuContent
					align="end"
					// Restoring focus to the trigger would blur the name editor.
					onCloseAutoFocus={(event) => event.preventDefault()}
					className="w-auto max-w-80 min-w-56"
				>
					{items ? items(signIn) : signIn}
				</DropdownMenuContent>
			</DropdownMenu>
			{confirming && warning && onSignIn && (
				<ConfirmSignIn
					account={name}
					warning={warning}
					returnFocus={() => returnFocusIfUnclaimed(trigger.current)}
					onCancel={() => setConfirming(false)}
					onConfirm={() => {
						setConfirming(false);
						onSignIn();
					}}
				/>
			)}
		</>
	);
	return { signInNote, menu, pending };
}
