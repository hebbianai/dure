import { message as messageDialog } from "@tauri-apps/plugin-dialog";
import { useCallback } from "react";
import { useRuntimeOwnedValue } from "@/components/agents/useRuntimeOwnedValue";
import type { AgentPanelDockProps } from "@/components/panels/agentPanelContract";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import { signInTitle } from "@/lib/agents/chat/chatSignIn";
import { remoteAccountDir } from "@/lib/agents/providers";
import {
	preflightRemoteAccountLaunch,
	prepareRemoteAccountLogin,
} from "@/lib/agents/remoteAccountOverlay";
import { t } from "@/lib/i18n";
import { hostToOpts, sshCopyAccount } from "@/lib/ipc";
import { openTerminal } from "@/lib/workspace/dock/terminalOpen";
import type { AccountProfile, Agent, SshHostConfig } from "@/types";

export function useRemoteAgentCredentialActions({
	agent,
	host,
	containerApi,
}: {
	agent: Agent;
	host?: SshHostConfig;
	containerApi: AgentPanelDockProps["containerApi"];
}) {
	const runtimeOwnerKey = agentRuntimePresentationOwnerKey(agent);
	const [ownedBusy, setBusy] =
		useRuntimeOwnedValue<boolean>(runtimeOwnerKey);
	const busy = ownedBusy ?? false;

	const openRemoteLogin = useCallback(
		async (account: AccountProfile) => {
			if (!host) return;
			try {
				const { commandLine } = await prepareRemoteAccountLogin({
					host,
					account,
					cwd: agent.worktreePath,
				});
				void openTerminal(containerApi, {
					kind: "ssh",
					hostId: host.id,
					hostName: host.name,
					commandLine,
					title: signInTitle(account.provider, account.name, host.name),
				});
			} catch (error) {
				await messageDialog(String(error), {
					title: t("panels.agent.account.loginFailed"),
					kind: "error",
				});
			}
		},
		[agent.worktreePath, containerApi, host],
	);

	const copyAccountToHost = useCallback(
		async (account: AccountProfile) => {
			if (!host || busy) return;
			setBusy(true);
			try {
				await preflightRemoteAccountLaunch(
					host,
					account.provider,
					agent.worktreePath,
					account,
					{ requireCredential: false },
				);
				const copied = await sshCopyAccount(
					hostToOpts(host),
					account.provider,
					account.dir,
					remoteAccountDir(account),
					// The menu says what sharing one means.
					true,
				);
				await messageDialog(
					t("panels.agent.account.copied", {
						name: account.name,
						host: host.name,
						files: copied.join(", "),
					}),
				);
			} catch (error) {
				await messageDialog(String(error), {
					title: t("panels.agent.account.copyFailed"),
					kind: "error",
				});
			} finally {
				setBusy(false);
			}
		},
		[agent.worktreePath, busy, host, setBusy],
	);

	return { busy, openRemoteLogin, copyAccountToHost };
}
