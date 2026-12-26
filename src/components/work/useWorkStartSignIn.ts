import { useEffect, useRef, useState } from "react";
import type { BackendSignInDialogTarget } from "@/components/agents/BackendSignInDialog";
import type { ChatSignIn } from "@/lib/agents/chat/chatSignIn";
import { t } from "@/lib/i18n";
import { dureBackendReachFailure } from "@/lib/ipc/dureBackend";
import { errorMessage } from "@/lib/payloadGuards";
import { showErrorToast } from "@/lib/toast";
import { confirmStartLogin, type FailedStart } from "@/lib/work/failedStart";
import { openStartSignIn, startSignIn } from "@/lib/work/startSignIn";
import { useStore } from "@/store";

type Shell = Awaited<ReturnType<typeof openStartSignIn>>;

function end(shell?: Shell) {
	if (shell) void shell.close().catch(() => showErrorToast(t("terminal.failure.unavailable")));
}

/** One click owns one shell, or the sign-in dialog for a named login of a
 * remote backend, which owns its own sign-in. An async open can outlive the
 * row or a later click. */
export function useWorkStartSignIn(start: FailedStart, profile: string) {
	const accounts = useStore((s) => s.accounts);
	const hosts = useStore((s) => s.sshHosts);
	const target = startSignIn(start, profile, accounts, hosts);
	const current = useRef<{ shell?: Shell } | null>(null);
	const [panel, setPanel] = useState<{ label: string; terminal: boolean; shell?: Shell; dialog?: BackendSignInDialogTarget }>();
	useEffect(() => () => {
		end(current.current?.shell);
		current.current = null;
	}, []);
	const close = () => {
		end(current.current?.shell);
		current.current = null;
		setPanel(undefined);
	};
	const open = async () => {
		if (current.current || !target) return;
		const attempt: { shell?: Shell } = {};
		current.current = attempt;
		const { label, action } = target;
		const terminal = action.kind !== "backend";
		setPanel({ label, terminal });
		try {
			await confirmStartLogin(start);
			if (current.current !== attempt) return;
			const { accounts, sshHosts } = useStore.getState();
			const checked = startSignIn(start, profile, accounts, sshHosts);
			if (!checked || checked.label !== label || signInKey(checked.action) !== signInKey(action)) {
				throw new Error(t("ipc.dureBackend.generationChanged"));
			}
			if (checked.action.kind === "backend") {
				const { provider, server, account: name, action: { directory } } = checked;
				setPanel({ label, terminal, dialog: { profileId: profile, server, provider, account: { name, directory }, accounts: [] } });
				return;
			}
			const shell = await openStartSignIn(checked.action);
			if (current.current !== attempt) return end(shell);
			attempt.shell = shell;
			setPanel({ label, terminal, shell });
		} catch (cause) {
			if (current.current !== attempt) return;
			close();
			showErrorToast(
				terminal
					? t("terminal.failure.create", { detail: errorMessage(cause) })
					: dureBackendReachFailure(cause) === "unreachable"
						? t("agents.signIn.failed.unreachable", { server: target.server })
						: errorMessage(cause),
			);
		}
	};
	return { label: target?.label, open, close, panel };
}

/** What a sign-in runs; the rest of a host's record can change under it. */
function signInKey(action: ChatSignIn) {
	return JSON.stringify(action.kind === "host_terminal" ? [action.host.id, action.commandLine] : action);
}
