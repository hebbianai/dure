import type { DockviewApi } from "dockview-react";
import { t } from "@/lib/i18n";
import type { HmuxSessionExitReceipt } from "@/lib/terminal/structuredTerminalRecord";
import { showErrorToast } from "@/lib/toast";
import { withDesktopDockview } from "@/lib/workspace/dock";
import { createHmuxStandaloneTerminalOn } from "@/lib/workspace/dock/standaloneShellTerminal";

export interface OpenCommandTerminalOptions {
	title: string;
	command: string;
	cwd?: string;
	closeOnSuccess?: boolean;
	/** What follows the command: runs once, when the pane receives the Host's
	 * exit receipt for it, whatever its exit code. */
	onExit?: (receipt: HmuxSessionExitReceipt) => void;
}

/** Follow-ups by command session, run from the exit receipt its pane reads.
 * In memory only, and only while a pane shows the command: after a reload, or
 * when the pane is closed before the command ends, none runs. Callers keep
 * their surfaces right without it (installed CLIs are re-detected at startup
 * and whenever onboarding or Settings › Agent CLI opens). */
const exitFollowUps = new Map<string, (receipt: HmuxSessionExitReceipt) => void>();

/** A pane reports the exit receipt it already reads for `closeOnSuccess`.
 * The follow-up runs once; a receipt replayed on reattach finds none. */
export function reportCommandPaneExit(
	sessionId: string,
	receipt: HmuxSessionExitReceipt,
): void {
	const followUp = exitFollowUps.get(sessionId);
	if (!followUp) return;
	exitFollowUps.delete(sessionId);
	followUp(receipt);
}

/**
 * Open a one-shot command (login, setup, install, usage CLI) as its own pane.
 *
 * The command runs as a standalone hmux session through the user's login
 * shell — it survives reloads, shows on the phone, and its Host exit receipt
 * drives `closeOnSuccess` (exit 0 closes the pane; any failure leaves the
 * output inspectable) and `onExit`. Creation failures surface as a toast
 * rather than a silently missing pane.
 */
export function openCommandTerminalOn(
	api: DockviewApi,
	options: OpenCommandTerminalOptions,
): void {
	void createHmuxStandaloneTerminalOn(api, options.cwd, undefined, undefined, undefined, {
		commandLine: options.command,
		title: options.title,
		closeOnSuccess: options.closeOnSuccess,
	})
		.then((created) => {
			// The pane attaches after this resolves, so its receipt comes later.
			if (options.onExit) exitFollowUps.set(created.sessionId, options.onExit);
		})
		.catch((error: unknown) => {
			const detail = error instanceof Error ? error.message : String(error);
			showErrorToast(
				t("terminal.commandPane.openFailed", { detail }),
			);
		});
}

/** Same one-shot command pane for a caller that holds a desktop id rather than
 * a live Dockview — a sidebar surface, for instance. Activates that desktop
 * and opens the pane there, so the command runs where the user is looking. */
export function openCommandTerminalPanel(
	desktopId: string,
	options: OpenCommandTerminalOptions,
): void {
	withDesktopDockview(desktopId, (api) => {
		openCommandTerminalOn(api, options);
	});
}
