import { statSync } from "node:fs";
import { homedir } from "node:os";
import { APP_BACKEND_ID } from "./app-control-location.mjs";
import { loadBackendProfiles, resolveBackendProfilesPath } from "./backend-profiles.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { CONTROL_PLANE_CAPABILITIES } from "./control-plane-contract.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { isOlderReader, olderReaderNotices } from "./older-readers.mjs";
import { onThisComputer, readRegisteredAccounts } from "./recovery-accounts.mjs";
import { registeredAccountLabel } from "./registered-account-profiles.mjs";
import {
  approvedOrchestrationIntegrationRefreshProviders,
  inspectOrchestrationIntegrations,
  runOrchestrationIntegrationAction,
} from "./orchestration-integration.mjs";

// The app's settings page runs these commands only when they match its own
// copies verbatim (src/lib/agents/agentEnvironment.ts), so never reword them.
function integrationCommand(action, provider) {
  return `dure integration ${action} --global${provider ? ` --provider ${provider}` : ""}` +
    (action === "refresh" ? "" : " --approve-global-config");
}

/** This computer's profile catalog size: 0 without one, null when unreadable. */
function profileCatalogBytes(environment, homeDirectory) {
  try {
    return statSync(resolveBackendProfilesPath({ environment, homeDirectory })).size;
  } catch (error) {
    return error?.code === "ENOENT" ? 0 : null;
  }
}

// Ask only the recorded local backend. Do not start it, inspect account
// directories or ask Codex to observe logins. Aliases share one home.
async function codexAccounts(environment, homeDirectory) {
  try {
    const { profiles } = loadBackendProfiles({ environment, homeDirectory });
    const profile = profiles.find((entry) => entry.id === APP_BACKEND_ID && onThisComputer(entry));
    if (!profile?.expected.capabilities.includes("account_recovery.v1")) return null;
    const { accounts } = await readRegisteredAccounts({
      providerId: "codex",
      backend: { profile, transportOptions: { deadlineMs: 2500 } },
      requestBackend: performBackendProfileRequest,
      observation: {},
      includeProfileNames: false,
    });
    return accounts;
  } catch {
    return null;
  }
}

// Neither an earlier Run nor the absence of a review prompt proves that
// Codex ran this SessionStart hook. Only a person can review it in Codex.
async function codexHookTrust(environment, homeDirectory) {
  const registered = await codexAccounts(environment, homeDirectory);
  const accounts = ["default"];
  for (const account of registered ?? []) {
    const label = registeredAccountLabel(registered, account);
    // A free-form name may be an email address or a path. The ID is a validated token.
    accounts.push(/^[\p{L}\p{N}][\p{L}\p{M}\p{N} ._-]{0,127}$/u.test(label) && label !== "default"
      ? label : account.referenceId);
  }
  return {
    state: "not_verified",
    accounts,
    accountListAvailable: registered !== null,
    command: dureCommandLine(["run", "--provider", "codex", "--runtime", "terminal", "--backend", APP_BACKEND_ID,
      "--account", accounts.length === 1 ? "default" : "ACCOUNT", "hello"]),
  };
}

/**
 * `dure doctor`'s durable orchestration integration: each provider's installed
 * integration and the commands that change it. An integration older than
 * 0.2.94 also carries the notices for what it can no longer read here: the
 * agent sessions started from it stop until they are restarted or updated.
 */
export async function orchestrationIntegrationDependency({
  cliScriptPath,
  channel,
  homeDirectory = homedir(),
  environment = process.env,
  advertisedCapabilities = CONTROL_PLANE_CAPABILITIES.length,
}) {
  const options = { cliScriptPath, channel, homeDirectory, global: true };
  const integrations = inspectOrchestrationIntegrations(options);
  const hookTrust = integrations.some(({ provider, status }) => provider === "codex" && status === "current")
    ? await codexHookTrust(environment, homeDirectory) : null;
  const refreshable = new Set(approvedOrchestrationIntegrationRefreshProviders(options));
  const notices = olderReaderNotices({
    advertisedCapabilities,
    profileCatalogBytes: profileCatalogBytes(environment, homeDirectory),
  });
  return {
    id: "orchestration-integration",
    label: "durable orchestration integration",
    ok: integrations.every((integration) => integration.status === "current"),
    fixCommand: integrationCommand("install"),
    updateCommand: integrationCommand("update"),
    uninstallCommand: integrationCommand("uninstall"),
    details: integrations.map((integration) => ({
      provider: integration.provider,
      status: integration.status,
      installRoot: integration.installRoot,
      installRootRef: integration.installRootRef,
      version: integration.version,
      digest: integration.digest,
      channel: integration.channel,
      transportRef: integration.transportRef,
      capabilities: integration.capabilities,
      fixCommand: integrationCommand("install", integration.provider),
      updateCommand: integrationCommand("update", integration.provider),
      uninstallCommand: integrationCommand("uninstall", integration.provider),
      refreshCommand:
        integration.status === "outdated" && refreshable.has(integration.provider)
          ? integrationCommand("refresh", integration.provider)
          : null,
      notices: isOlderReader(integration.version) ? notices : [],
      ...(integration.provider === "codex" && hookTrust ? { hookTrust } : {}),
    })),
  };
}

/**
 * Moves each provider's global integration to this CLI's release where a
 * person's earlier approval covers it, as the desktop app does after its own
 * update. It approves nothing: one that was changed, that this release asks
 * more for, or that cannot be read is left as it is, with the command that
 * asks. Returns an entry for each provider it moved or could not.
 */
export function refreshApprovedIntegrations({ cliScriptPath, channel, homeDirectory, dureHome }) {
  const options = { cliScriptPath, channel, homeDirectory, dureHome, global: true };
  const approved = new Set(approvedOrchestrationIntegrationRefreshProviders(options));
  return inspectOrchestrationIntegrations(options)
    .filter(({ status }) => status !== "current" && status !== "missing")
    .map(({ provider, status }) => {
      const command = integrationCommand("update", provider);
      if (!approved.has(provider)) {
        return { provider, state: status === "invalid" ? "unreadable" : "needs_approval", command };
      }
      try {
        runOrchestrationIntegrationAction("refresh", { ...options, provider });
        return { provider, state: "refreshed" };
      } catch (error) {
        return { provider, state: "failed", reason: error?.message ?? String(error), command };
      }
    });
}
