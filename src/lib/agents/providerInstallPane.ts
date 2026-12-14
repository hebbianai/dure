import { refreshInstalledProviders } from "@/lib/agents/agentInstalls";
import {
	type ProviderInstallCommand,
	providerInstallExecutionCommand,
} from "@/lib/agents/providerInstallCommand";
import { t } from "@/lib/i18n";
import type { OpenCommandTerminalOptions } from "@/lib/workspace/dock/openCommandTerminal";
import { PROVIDERS } from "@/types";

/** The one install action, as a command pane: the provider's official
 *  installer runs visibly and the pane closes once it succeeds; a failure stays
 *  open to read. When it ends, the app detects CLIs again, so the provider is
 *  offered everywhere without a restart. Onboarding, Add Agent and Settings
 *  each place this pane with the opener that fits where they are. */
export function providerInstallPane(
	entry: ProviderInstallCommand,
): OpenCommandTerminalOptions {
	return {
		title: `${PROVIDERS[entry.provider].label} ${t("common.install")}`,
		command: providerInstallExecutionCommand(entry.provider, entry.command),
		closeOnSuccess: true,
		onExit: () => void refreshInstalledProviders(),
	};
}
