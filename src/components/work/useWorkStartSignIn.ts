import { useEffect, useRef, useState } from "react";
import type { ChatSignIn } from "@/lib/agents/chat/chatSignIn";
import { t } from "@/lib/i18n";
import { errorMessage } from "@/lib/payloadGuards";
import { showErrorToast } from "@/lib/toast";
import { confirmStartLogin, type FailedStart } from "@/lib/work/failedStart";
import { openStartSignIn, startSignIn } from "@/lib/work/startSignIn";
import { useStore } from "@/store";

type Shell = Awaited<ReturnType<typeof openStartSignIn>>;

function end(shell?: Shell) {
	if (shell) void shell.close().catch(() => showErrorToast(t("terminal.failure.unavailable")));
}

/** One click owns one shell. An async open can outlive the row or a later click. */
export function useWorkStartSignIn(start: FailedStart, profile: string) {
	const accounts = useStore((s) => s.accounts);
	const hosts = useStore((s) => s.sshHosts);
	const target = startSignIn(start, profile, accounts, hosts);
	const current = useRef<{ shell?: Shell } | null>(null);
	const [panel, setPanel] = useState<{ label: string; shell?: Shell }>();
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
		const { label } = target;
		setPanel({ label });
		try {
			await confirmStartLogin(start);
			if (current.current !== attempt) return;
			const { accounts, sshHosts } = useStore.getState();
			const checked = startSignIn(start, profile, accounts, sshHosts);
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
	return { label: target?.label, open, close, panel };
}

function sameCommand(a: ChatSignIn, b: ChatSignIn) {
	return a.kind === "command"
		? b.kind === "command" && a.command === b.command
		: b.kind === "host_terminal" && a.host.id === b.host.id && a.commandLine === b.commandLine;
}
