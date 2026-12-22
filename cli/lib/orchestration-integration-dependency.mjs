import { statSync } from "node:fs";
import { homedir } from "node:os";
import { resolveBackendProfilesPath } from "./backend-profiles.mjs";
import { CONTROL_PLANE_CAPABILITIES } from "./control-plane-contract.mjs";
import { isOlderReader, olderReaderNotices } from "./older-readers.mjs";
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

const CODEX_HOOK_TRUST_NOTE =
  'Codex hook trust is not verified until Codex runs once in this home (for example: codex exec "Reply ok" or dure schedule run-once <schedule-id>).';

/**
 * `dure doctor`'s durable orchestration integration: each provider's installed
 * integration and the commands that change it. An integration older than
 * 0.2.94 also carries the notices for what it can no longer read here: the
 * agent sessions started from it stop until they are restarted or updated.
 */
export function orchestrationIntegrationDependency({
  cliScriptPath,
  channel,
  homeDirectory = homedir(),
  environment = process.env,
  advertisedCapabilities = CONTROL_PLANE_CAPABILITIES.length,
}) {
  const options = { cliScriptPath, channel, homeDirectory, global: true };
  const integrations = inspectOrchestrationIntegrations(options);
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
      ...(integration.provider === "codex" && integration.status === "current"
        ? { hookTrust: "not_verified", hookTrustNote: CODEX_HOOK_TRUST_NOTE }
        : {}),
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
