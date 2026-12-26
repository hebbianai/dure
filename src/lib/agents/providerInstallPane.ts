import { refreshInstalledProviders } from "@/lib/agents/agentInstalls";
import {
	type ProviderInstallCommand,
	providerInstallExecutionCommand,
	SSH_HOST_PLATFORM,
} from "@/lib/agents/providerInstallCommand";
import type { ChatSignIn } from "@/lib/agents/chat/chatSignIn";
import { t } from "@/lib/i18n";
import { withDesktopDockview } from "@/lib/workspace/dock";
import {
	type OpenCommandTerminalOptions,
	openCommandTerminalPanel,
} from "@/lib/workspace/dock/openCommandTerminal";
import { openTerminal } from "@/lib/workspace/dock/terminalOpen";
import { PROVIDERS, type SshHostConfig } from "@/types";

const installTitle = (entry: ProviderInstallCommand) =>
	t("agents.install.running", { provider: PROVIDERS[entry.provider].label });

/** The one install action, as a command pane: the provider's official
 *  installer runs visibly and the pane closes once it succeeds; a failure stays
 *  open to read. When it ends, the app detects CLIs again, so the provider is
 *  offered everywhere without a restart. Onboarding, Add Agent and Settings
 *  each place this pane with the opener that fits where they are. */
export function providerInstallPane(
	entry: ProviderInstallCommand,
): OpenCommandTerminalOptions {
	return {
		title: installTitle(entry),
		command: providerInstallExecutionCommand(entry.provider, entry.command),
		closeOnSuccess: true,
		onExit: () => void refreshInstalledProviders(),
	};
}

type InstallHost = Pick<SshHostConfig, "id" | "name">;

/** Install beside where Work asks for it (#4173), as a sign-in opens there: on
 *  this computer, or in a terminal on `host`. */
export function providerInstallBeside(entry: ProviderInstallCommand, host?: SshHostConfig): { action: ChatSignIn; label: string } {
	const label = installTitle(entry);
	return host
		? { label, action: { kind: "host_terminal", host, commandLine: hostInstallCommand(entry) } }
		: { label, action: { kind: "command", command: providerInstallExecutionCommand(entry.provider, entry.command) } };
}

const hostInstallCommand = ({ provider, command }: ProviderInstallCommand) =>
	providerInstallExecutionCommand(provider, command, SSH_HOST_PLATFORM);

/** Install where a failed start ran: the command pane above in `spaceId`, or,
 *  for an SSH project, the same installer typed into a terminal on its Host
 *  (as the remote login is). That shell stays open to read, so nothing runs
 *  when the installer ends; the next start's Host check looks up the CLI again
 *  on the launch's own PATH. */
export function openProviderInstall(
	entry: ProviderInstallCommand,
	spaceId: string,
	host?: InstallHost,
): void {
	if (!host) {
		openCommandTerminalPanel(spaceId, providerInstallPane(entry));
		return;
	}
	withDesktopDockview(spaceId, (api) => {
		void openTerminal(api, {
			kind: "ssh",
			hostId: host.id,
			hostName: host.name,
			commandLine: hostInstallCommand(entry),
			title: installTitle(entry),
		});
	});
}
