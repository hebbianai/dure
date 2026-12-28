import { type ReactNode, useCallback, useRef } from "react";
import { BackendSignInDialog } from "@/components/agents/BackendSignInDialog";
import {
	Dialog,
	DialogContent,
	DialogHeader,
	DialogTitle,
} from "@/components/ui/dialog";
import { useWorkSignIn, type WorkSignIn } from "@/components/work/useWorkSignIn";
import { SignInTerminal, SignInTerminalFooter } from "@/components/work/WorkSignInPanel";
import { TERMINAL_INPUT_ATTRIBUTE } from "@/lib/terminal/interaction/terminalInputMarker";

/** Runs a provider's own sign-in, account removal or installer over the page
 * that asks for it (#4173), such as Settings, which stays as it was. The
 * terminal closes once its command succeeds; one that failed stays to be read,
 * and closing it ends the command. While it is up, a command asked for earlier
 * that is only ready now opens nothing. The surface renders `dialog`, which
 * outlives the menu or row that opened it. */
export function useSignInDialog(): {
	readonly open: WorkSignIn["open"];
	readonly dialog: ReactNode;
} {
	const {
		panel,
		dialog: backendDialog,
		open,
		retry,
		signedIn,
		exited,
		close,
	} = useWorkSignIn(() => {}, { replaces: false });
	const opener = useRef<HTMLElement | null>(null);
	const terminal = useRef<HTMLDivElement>(null);
	// Some sign-ins ask for a code the person pastes there.
	const giveKeyboard = useCallback(() => {
		terminal.current
			?.querySelector<HTMLElement>(`[${TERMINAL_INPUT_ATTRIBUTE}]:not([disabled])`)
			?.focus({ preventScroll: true });
	}, []);
	const restoreFocus = useCallback((event: Event) => {
		event.preventDefault();
		returnFocus(opener.current);
	}, []);
	return {
		open: (target, confirm) => {
			if (!panel && !backendDialog) opener.current = openerInFocus();
			return open(target, confirm);
		},
		dialog: backendDialog ? (
			<BackendSignInDialog
				target={backendDialog}
				onSignedIn={signedIn}
				onClose={close}
				onCloseAutoFocus={restoreFocus}
			/>
		) : (
			panel && (
				<Dialog open onOpenChange={(next) => !next && close()}>
					{/* Escape is the terminal's while running, and a click beside it would
					    end the command; once the command exits with a failure, Escape closes. */}
					<DialogContent
						dismiss={panel.failed ? "escape-only" : "none"}
						aria-describedby={undefined}
						className="sm:max-w-2xl"
						onCloseAutoFocus={restoreFocus}
					>
						<DialogHeader>
							<DialogTitle className="pr-6 leading-snug wrap-anywhere">{panel.title}</DialogTitle>
						</DialogHeader>
						<div ref={terminal} className="flex h-[min(24rem,60vh)] flex-col overflow-hidden rounded-md">
							<SignInTerminal
								attemptId={panel.attemptId}
								shell={panel.shell}
								exited={exited}
								onFirstPaint={giveKeyboard}
							/>
						</div>
						<SignInTerminalFooter
							setup={panel.setup}
							failed={panel.failed}
							onRetry={() => void retry()}
							onClose={close}
							variant="dialog"
						/>
					</DialogContent>
				</Dialog>
			)
		),
	};
}

/** What has the keyboard; for a menu's item, which goes with the menu, the
 * button that opened the menu. */
function openerInFocus(): HTMLElement | null {
	const focused = document.activeElement;
	const trigger = focused?.closest("[role=menu]")?.getAttribute("aria-labelledby");
	const opener = trigger ? document.getElementById(trigger) : focused;
	return opener instanceof HTMLElement && opener !== document.body ? opener : null;
}

/** To the opener, or to the dialog around it when the command's success took
 * the opener away, as a signed-in account's button. */
function returnFocus(opener: HTMLElement | null) {
	opener?.focus();
	if (opener && document.activeElement === opener) return;
	const dialogs = document.querySelectorAll<HTMLElement>("[role=dialog]");
	dialogs[dialogs.length - 1]?.focus();
}
