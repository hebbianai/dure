import {
  ProviderInstallGuidance,
  type ProviderSetupFailure,
} from "@/components/agents/ProviderInstallCommandRow";
import { Button } from "@/components/ui/button";
import type { ProviderInstallCommand } from "@/lib/agents/providerInstallCommand";
import { openProviderInstall } from "@/lib/agents/providerInstallPane";
import {
  isRemoteCredentialUnavailable,
  prepareRemoteAccountLogin,
} from "@/lib/agents/remoteAccountOverlay";
import { t } from "@/lib/i18n";
import { withDesktopDockview } from "@/lib/workspace/dock";
import { openTerminal } from "@/lib/workspace/dock/terminalOpen";
import type { AccountProfile, Provider, SshHostConfig } from "@/types";

/** The SSH Host a submitted agent starts on, for what its start may ask of the
 *  person there. */
export interface HostLaunch {
  host: SshHostConfig;
  account?: AccountProfile;
  provider: Provider;
  cwd: string;
  desktopId: string;
}

/** What a failed start asks of the person: signing the chosen account in on
 *  a Host without a backend, where the app copied it (a Host's backend starts
 *  on its own logins and copies nothing, #1432), installing a missing CLI
 *  where the agent runs, or only why. The
 *  pane it opens must be usable, so it closes the dialog, except that
 *  installing for an agent already registered leaves it open for Try again. */
export function LaunchFailureHelp({
  failure,
  hostLaunch,
  agentRegistered,
  desktopId,
  busy,
  onBusyChange,
  onError,
  onClose,
  onInstall,
}: {
  failure: ProviderSetupFailure | null;
  hostLaunch: HostLaunch | null;
  agentRegistered: boolean;
  /** Where an install on this computer opens. */
  desktopId: string;
  busy: boolean;
  onBusyChange: (busy: boolean) => void;
  onError: (cause: unknown) => void;
  onClose: () => void;
  /** Installs where this is shown, instead of in a Space. */
  onInstall?: (entry: ProviderInstallCommand) => void;
}) {
  const account = isRemoteCredentialUnavailable(failure?.cause)
    ? hostLaunch?.account
    : undefined;
  if (hostLaunch && account) {
    const { host, cwd } = hostLaunch;
    const openLogin = async () => {
      if (busy) return;
      onBusyChange(true);
      try {
        const commandLine = await prepareRemoteAccountLogin(host, cwd, account);
        withDesktopDockview(hostLaunch.desktopId, (api) => {
          void openTerminal(api, {
            kind: "ssh",
            hostId: host.id,
            hostName: host.name,
            cwd,
            commandLine,
            title: t("common.loginWithName", { name: account.name }),
          });
          onClose();
        });
      } catch (cause) {
        onError(cause);
      } finally {
        onBusyChange(false);
      }
    };
    return (
      <div className="flex flex-col items-start gap-2" role="status">
        <p className="text-meta text-muted-foreground">
          {t("agents.add.remoteLoginRequired", {
            account: account.name,
            host: host.name,
          })}
        </p>
        <Button type="button" disabled={busy} onClick={() => void openLogin()}>
          {t("agents.account.loginOnHost")}
        </Button>
      </div>
    );
  }
  const install = (entry: ProviderInstallCommand) => {
    openProviderInstall(
      entry,
      hostLaunch?.desktopId ?? desktopId,
      hostLaunch?.host,
    );
    if (!agentRegistered) onClose();
  };
  return (
    <ProviderInstallGuidance
      failure={failure}
      hostName={hostLaunch?.host.name}
      hostId={hostLaunch?.host.id}
      onInstall={onInstall ?? install}
    />
  );
}
