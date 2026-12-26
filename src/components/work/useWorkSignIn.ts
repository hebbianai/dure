import { useEffect, useRef, useState } from "react";
import type { ChatSignIn } from "@/lib/agents/chat/chatSignIn";
import { t } from "@/lib/i18n";
import { errorMessage } from "@/lib/payloadGuards";
import { showErrorToast } from "@/lib/toast";
import { openStartSignIn } from "@/lib/work/startSignIn";

type Shell = Awaited<ReturnType<typeof openStartSignIn>>;

/** Which login to sign in, and the words on its button. */
export interface WorkSignInTarget {
	readonly action: ChatSignIn;
	readonly label: string;
}

export interface WorkSignIn {
	/** The sign-in under way; its terminal once that is there. */
	readonly panel?: { readonly label: string; readonly shell?: Shell };
	/** Signs `target` in. `confirm` reads that login once more first: if it is
	 * another one by then, nothing is signed in. */
	open(
		target: WorkSignInTarget,
		confirm?: () => Promise<WorkSignInTarget | undefined>,
	): Promise<void>;
	close(): void;
}

function end(shell?: Shell) {
	if (shell) void shell.close().catch(() => showErrorToast(t("terminal.failure.unavailable")));
}

/** A sign-in in Work, beside the conversation it was asked for in. One click
 * owns one shell: an async open can outlive what asked for it or a later
 * click. */
export function useWorkSignIn(): WorkSignIn {
	const current = useRef<{ shell?: Shell } | null>(null);
	const [panel, setPanel] = useState<WorkSignIn["panel"]>();
	useEffect(() => () => {
		end(current.current?.shell);
		current.current = null;
	}, []);
	const close = () => {
		end(current.current?.shell);
		current.current = null;
		setPanel(undefined);
	};
	const open: WorkSignIn["open"] = async (target, confirm) => {
		if (current.current) return;
		const attempt: { shell?: Shell } = {};
		current.current = attempt;
		const { label } = target;
		setPanel({ label });
		try {
			const checked = confirm ? await confirm() : target;
			if (current.current !== attempt) return;
			if (!checked || checked.label !== label || !sameCommand(target.action, checked.action)) {
				throw new Error(t("ipc.dureBackend.generationChanged"));
			}
			const shell = await openStartSignIn(checked.action);
			if (current.current !== attempt) return end(shell);
			attempt.shell = shell;
			setPanel({ label, shell });
		} catch (cause) {
			if (current.current !== attempt) return;
			close();
			showErrorToast(t("terminal.failure.create", { detail: errorMessage(cause) }));
		}
	};
	return { panel, open, close };
}

function sameCommand(a: ChatSignIn, b: ChatSignIn) {
	return a.kind === "command"
		? b.kind === "command" && a.command === b.command
		: b.kind === "host_terminal" && a.host.id === b.host.id && a.commandLine === b.commandLine;
}
