import { EllipsisVertical, LogIn } from "lucide-react";
import { type ReactNode, useEffect, useRef, useState } from "react";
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
import { codexSignInWarning } from "@/lib/ipc";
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

function ConfirmSignIn({ warning, onCancel, onConfirm }: {
	warning: string;
	onCancel: () => void;
	onConfirm: () => void;
}) {
	const cancel = useRef<HTMLButtonElement>(null);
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
			>
				<DialogHeader>
					<DialogTitle>{t("agents.signIn.again")}</DialogTitle>
					<DialogDescription>{warning}</DialogDescription>
				</DialogHeader>
				<DialogFooter>
					<ConfirmationButton ref={cancel} variant="glass" onClick={onCancel}>
						{t("common.cancel")}
					</ConfirmationButton>
					<ConfirmationButton onClick={onConfirm}>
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
 * has its own button on the row. */
export function useAccountActions(
	home: string | null | undefined,
	onSignIn: (() => void) | undefined,
	unknown: boolean,
	items?: AccountMenuItems,
) {
	const [confirming, setConfirming] = useState(false);
	const mode = useCodexSignInWarning(home);
	const previous = home !== undefined && mode === undefined ? lastWarnings.get(home) : undefined;
	const warning = mode && warningText(mode);
	const signInNote = (warning || previous) && (
		<p
			className="w-full text-meta font-normal whitespace-normal text-muted-foreground data-[reserve]:before:invisible data-[reserve]:before:content-[attr(data-reserve)]"
			data-reserve={previous && warningText(previous)}
			aria-hidden={!warning}
		>
			<span>{warning}</span>
		</p>
	);
	const signIn = onSignIn && home !== undefined && mode !== undefined && (warning || unknown) && (
		<DropdownMenuItem onSelect={() => warning ? setConfirming(true) : onSignIn()}>
			<LogIn />
			{t("agents.signIn.again")}
		</DropdownMenuItem>
	);
	const menu = (items || signIn) && (
		<>
			<DropdownMenu>
				<DropdownMenuTrigger
					className="text-muted-foreground hover:text-foreground"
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
					warning={warning}
					onCancel={() => setConfirming(false)}
					onConfirm={() => {
						setConfirming(false);
						onSignIn();
					}}
				/>
			)}
		</>
	);
	return { signInNote, menu };
}
