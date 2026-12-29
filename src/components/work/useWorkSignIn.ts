import { createContext, useEffect, useRef, useState } from "react";
import type { BackendSignInDialogTarget } from "@/components/agents/BackendSignInDialog";
import { t } from "@/lib/i18n";
import { dureBackendReachFailure } from "@/lib/ipc/dureBackend";
import { errorMessage } from "@/lib/payloadGuards";
import { showErrorToast } from "@/lib/toast";
import { openStartSignIn, type SignInAction } from "@/lib/work/startSignIn";

type Shell = Awaited<ReturnType<typeof openStartSignIn>>;

/** Which login to sign in, the words on its button, and what its terminal is
 * called when that is not the same. */
interface WorkSignInTarget {
	readonly action: SignInAction;
	readonly label: string;
	readonly title?: string;
	/** Setup leaves the CLI running once the person has answered. */
	readonly setup?: boolean;
	/** Whose login a `backend` action signs in, as its dialog names it. */
	readonly login?: Pick<BackendSignInDialogTarget, "profileId" | "provider" | "server"> & { readonly account: string };
	/** Some installers also exit zero when the person declines. */
	readonly verify?: () => Promise<boolean>;
	/** Runs once that sign-in worked. */
	readonly onSignedIn?: () => void;
	/** A person can finish setup and close the terminal before the CLI exits. */
	readonly onTerminalClose?: () => void;
	/** Runs each time its command ends, however that went. */
	readonly onExit?: () => void;
	/** Its command ends without the person, as an installer's does: it goes on
	 * when the surface that holds it goes away. */
	readonly finishesAlone?: boolean;
}

export interface WorkSignIn {
	/** The sign-in under way; its terminal once that is there. */
	readonly panel?: {
		readonly attemptId: number;
		readonly title: string;
		readonly setup?: boolean;
		readonly shell?: Shell;
		/** Keep output for retry. Zero means the requested change could not be verified. */
		readonly failed?: { readonly exitCode: number | null };
	};
	/** A named login of a remote backend signs in here instead. */
	readonly dialog?: BackendSignInDialogTarget;
	/** Signs `target` in; true once its terminal is there, or runs on after its
	 * surface went away, or once its dialog closes signed in. The same login again shows the terminal that already
	 * runs, true too, and another one replaces it.
	 * `confirm` reads the login once more first: if it is another one by then,
	 * nothing is signed in. */
	open(
		target: WorkSignInTarget,
		confirm?: () => Promise<WorkSignInTarget | undefined>,
	): Promise<boolean>;
	/** Re-runs the current failed terminal attempt cleanly. */
	retry(): Promise<boolean>;
	/** The dialog's sign-in worked. What waits for it hears so once the dialog
	 * closes: a child's row goes with the answer, before the person read it. */
	signedIn(): void;
	/** Its terminal ended. One that failed stays to be read. */
	exited(exitCode: number | null | undefined, attemptId?: number): void;
	close(): void;
}

/** Opens a sign-in beside the conversation it is asked for in. The column
 * holds it, not what asked for it, which may go away meanwhile. */
export const WorkSignInPlace = createContext<WorkSignIn["open"] | null>(null);

interface Attempt {
	readonly id: number;
	readonly target: WorkSignInTarget;
	readonly confirm?: () => Promise<WorkSignInTarget | undefined>;
	shell?: Shell;
	verificationStarted?: boolean;
	failed?: boolean;
	signedIn?: boolean;
	/** Its surface went away while it goes on by itself. */
	left?: boolean;
	/** Answers `open` once the dialog closes. */
	dialogClosed?: (signedIn: boolean) => void;
}

function end(attempt: Attempt | null) {
	if (attempt?.signedIn) attempt.target.onSignedIn?.();
	attempt?.dialogClosed?.(attempt.signedIn ?? false);
	if (attempt?.shell) {
		void attempt.shell.close()
			.catch(() => showErrorToast(t("terminal.failure.unavailable")))
			.finally(attempt.target.onTerminalClose);
	}
}

/** The one sign-in of a surface, such as a conversation's column or a page's
 * dialog. One click owns one shell: an async open can outlive the surface or a
 * later click, and one asked for after the surface went away opens nothing.
 * `onShow` brings its terminal in view. With `replaces` off, another login
 * opens nothing while one is up. */
export function useWorkSignIn(
	onShow: () => void,
	{ replaces = true }: { replaces?: boolean } = {},
): WorkSignIn {
	const nextAttemptId = useRef(0);
	const current = useRef<Attempt | null>(null);
	const gone = useRef(false);
	const [panel, setPanel] = useState<WorkSignIn["panel"]>();
	const [dialog, setDialog] = useState<BackendSignInDialogTarget>();
	useEffect(() => {
		gone.current = false;
		const leave = () => {
			gone.current = true;
			const attempt = current.current;
			if (attempt?.target.finishesAlone) attempt.left = true;
			else end(attempt);
			current.current = null;
		};
		// A window that closes unmounts nothing.
		window.addEventListener("pagehide", leave);
		return () => {
			window.removeEventListener("pagehide", leave);
			leave();
		};
	}, []);
	const close = () => {
		const attempt = current.current;
		current.current = null;
		setPanel(undefined);
		setDialog(undefined);
		end(attempt);
	};
	const open: WorkSignIn["open"] = async (target, confirm) => {
		if (gone.current) return false;
		const running = current.current;
		const inTerminal = target.action.kind !== "backend";
		if (inTerminal) onShow();
		if (running && !running.failed && sameLogin(running.target.action, target.action)) {
			return running.shell !== undefined;
		}
		if (running && !replaces) return false;
		end(running);
		const attemptId = ++nextAttemptId.current;
		const attempt: Attempt = { id: attemptId, target, confirm };
		current.current = attempt;
		const { label, title = label } = target;
		const starting = { attemptId, title, setup: target.setup };
		setPanel(inTerminal ? starting : undefined);
		setDialog(undefined);
		try {
			const checked = confirm ? await confirm() : target;
			if (current.current !== attempt) return false;
			if (!checked || checked.label !== label || !sameLogin(target.action, checked.action)) {
				throw new Error(t("ipc.dureBackend.generationChanged"));
			}
			const { action, login } = checked;
			if (action.kind === "backend") {
				if (!login) throw new Error(t("ipc.dureBackend.generationChanged"));
				const { account, ...where } = login;
				setDialog({ ...where, account: { name: account, directory: action.directory }, accounts: [] });
				return await new Promise<boolean>((resolve) => {
					attempt.dialogClosed = resolve;
				});
			}
			const shell = await openStartSignIn(action);
			if (current.current !== attempt) {
				// One that finishes alone did start, which a removal goes by.
				if (attempt.left) return true;
				end({ id: attemptId, target, shell });
				return false;
			}
			attempt.shell = shell;
			setPanel({ ...starting, shell });
			return true;
		} catch (cause) {
			if (current.current !== attempt) return false;
			close();
			const detail = errorMessage(cause);
			showErrorToast(
				inTerminal
					? t("terminal.failure.create", { detail })
					: target.login && dureBackendReachFailure(cause) === "unreachable"
						? target.login.profileId === "local"
							? t("agents.signIn.local.failed.unreachable")
							: t("agents.signIn.failed.unreachable", {
									server: target.login.server ?? target.login.profileId,
								})
						: detail,
			);
			return false;
		}
	};
	const retry: WorkSignIn["retry"] = () => {
		const attempt = current.current;
		if (!attempt?.failed) return Promise.resolve(false);
		current.current = null;
		end(attempt);
		return open(attempt.target, attempt.confirm);
	};
	const exited: WorkSignIn["exited"] = (exitCode, attemptId) => {
		const attempt = current.current;
		if (!attempt || attempt.verificationStarted) return;
		if (attemptId !== undefined && attempt.id !== attemptId) return;
		attempt.target.onExit?.();
		const finish = (verified: boolean) => {
			if (current.current !== attempt) return;
			if (verified) {
				attempt.signedIn = true;
				close();
				return;
			}
			attempt.failed = true;
			const normalizedCode =
				typeof exitCode === "number" && Number.isFinite(exitCode)
					? exitCode
					: null;
			setPanel((prev) =>
				prev && prev.attemptId === attempt.id
					? { ...prev, failed: { exitCode: normalizedCode } }
					: prev,
			);
		};
		if (exitCode === 0 && attempt.target.verify && current.current === attempt) {
			attempt.verificationStarted = true;
			void attempt.target.verify().then(finish, () => finish(false));
		} else {
			finish(exitCode === 0);
		}
	};
	const signedIn = () => {
		if (current.current) current.current.signedIn = true;
	};
	return { panel, dialog, open, retry, signedIn, exited, close };
}

/** The rest of a host's record can change under it. */
function sameLogin(a: SignInAction, b: SignInAction) {
	const key = (action: SignInAction) =>
		JSON.stringify(action.kind === "host_terminal" ? [action.host.id, action.commandLine] : action);
	return key(a) === key(b);
}
