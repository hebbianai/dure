import { createContext, useEffect, useRef, useState } from "react";
import type { ChatSignIn } from "@/lib/agents/chat/chatSignIn";
import { t } from "@/lib/i18n";
import { errorMessage } from "@/lib/payloadGuards";
import { showErrorToast } from "@/lib/toast";
import { openStartSignIn } from "@/lib/work/startSignIn";

type Shell = Awaited<ReturnType<typeof openStartSignIn>>;

/** Which login to sign in, and the words on its button. */
interface WorkSignInTarget {
	readonly action: ChatSignIn;
	readonly label: string;
	/** Runs once that sign-in worked. */
	readonly onSignedIn?: () => void;
	/** Its command ends without the person, as an installer's does: it goes on
	 * when the column goes away. */
	readonly finishesAlone?: boolean;
}

export interface WorkSignIn {
	/** The sign-in under way; its terminal once that is there. */
	readonly panel?: { readonly label: string; readonly shell?: Shell };
	/** Signs `target` in; true once its terminal is there. The same login
	 * again shows the terminal that already runs, true too, and another one
	 * replaces it.
	 * `confirm` reads the login once more first: if it is another one by then,
	 * nothing is signed in. */
	open(
		target: WorkSignInTarget,
		confirm?: () => Promise<WorkSignInTarget | undefined>,
	): Promise<boolean>;
	/** Its terminal ended. One that failed stays to be read. */
	exited(exitCode: number | null | undefined): void;
	close(): void;
}

/** Opens a sign-in beside the conversation it is asked for in. The column
 * holds it, not what asked for it, which may go away meanwhile. */
export const WorkSignInPlace = createContext<WorkSignIn["open"] | null>(null);

interface Attempt {
	readonly target: WorkSignInTarget;
	shell?: Shell;
	failed?: boolean;
}

function end(attempt: Attempt | null) {
	if (attempt?.shell) void attempt.shell.close().catch(() => showErrorToast(t("terminal.failure.unavailable")));
}

/** The one sign-in of a column. One click owns one shell: an async open can
 * outlive the column or a later click. `onShow` brings its terminal in view. */
export function useWorkSignIn(onShow: () => void): WorkSignIn {
	const current = useRef<Attempt | null>(null);
	const [panel, setPanel] = useState<WorkSignIn["panel"]>();
	useEffect(() => () => {
		if (!current.current?.target.finishesAlone) end(current.current);
		current.current = null;
	}, []);
	const close = () => {
		end(current.current);
		current.current = null;
		setPanel(undefined);
	};
	const open: WorkSignIn["open"] = async (target, confirm) => {
		const running = current.current;
		onShow();
		if (running && !running.failed && sameLogin(running.target.action, target.action)) {
			return running.shell !== undefined;
		}
		end(running);
		const attempt: Attempt = { target };
		current.current = attempt;
		const { label } = target;
		setPanel({ label });
		try {
			const checked = confirm ? await confirm() : target;
			if (current.current !== attempt) return false;
			if (!checked || checked.label !== label || !sameLogin(target.action, checked.action)) {
				throw new Error(t("ipc.dureBackend.generationChanged"));
			}
			const shell = await openStartSignIn(checked.action);
			if (current.current !== attempt) {
				end({ target, shell });
				return false;
			}
			attempt.shell = shell;
			setPanel({ label, shell });
			return true;
		} catch (cause) {
			if (current.current !== attempt) return false;
			close();
			showErrorToast(t("terminal.failure.create", { detail: errorMessage(cause) }));
			return false;
		}
	};
	const exited: WorkSignIn["exited"] = (exitCode) => {
		const attempt = current.current;
		if (!attempt) return;
		if (exitCode !== 0) {
			attempt.failed = true;
			return;
		}
		close();
		attempt.target.onSignedIn?.();
	};
	return { panel, open, exited, close };
}

function sameLogin(a: ChatSignIn, b: ChatSignIn) {
	return a.kind === "command"
		? b.kind === "command" && a.command === b.command
		: b.kind === "host_terminal" && a.host.id === b.host.id && a.commandLine === b.commandLine;
}
