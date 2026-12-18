import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { isDeepStrictEqual } from "node:util";
import { holdingClaudeSharedState } from "./account-overlay-lock.mjs";
import { hasCodexBlock, renderCodexBlock, withCodexBlock } from "./codex-dure-server.mjs";
import { keepSettingsCopy } from "./kept-settings-copy.mjs";
import {
  LIFECYCLE_SCRIPT,
  lifecycleHookCommand,
  MCP_NAME,
  MCP_SERVER_SCRIPT,
  RECEIPT,
  relayEntryLayout,
  removeHooks,
} from "./orchestration-integration-entries.mjs";
import { prepareIntegrationRemoval } from "./orchestration-integration-removal.mjs";
import {
  ORCHESTRATION_API_VERSION,
  ORCHESTRATION_CLIENT_CAPABILITIES,
  orchestrationIntegrationInstallRootRef,
} from "./orchestration-client.mjs";
import {
  loadBundledOrchestrationPayload,
  immutableOrchestrationIdleWorker,
  ORCHESTRATION_PAYLOAD_NAMES,
  readDureCliIdentity,
} from "./orchestration-integration-bundle.mjs";
import { PROVIDERS, targetFor } from "./orchestration-integration-target.mjs";
import { LAUNCH_ORCHESTRATION_PROVIDERS, integrationReceiptOf, mcpRelay } from "./orchestration-launch-integration.mjs";
export {
  orchestrationPayloadIdentity,
  validateOrchestrationPayloadIdentity,
} from "./orchestration-integration-bundle.mjs";

/** The providers with Dure's durable inbox, installed or launch-delivered. */
export const ORCHESTRATION_INTEGRATION_PROVIDERS = Object.freeze([...Object.keys(PROVIDERS), ...LAUNCH_ORCHESTRATION_PROVIDERS]);
const SAFE_REFERENCE = /^[A-Za-z0-9][A-Za-z0-9._:+/@-]{0,255}$/;
const SHA256 = /^[a-f0-9]{64}$/;
const PUBLIC_RECEIPT_KEYS = new Set([
  "provider",
  "status",
  "scope",
  "installRoot",
  "installRootRef",
  "skillRoot",
  "nativeConfigPath",
  "lifecycleHookPath",
  "version",
  "cliDigest",
  "digest",
  "apiVersion",
  "channel",
  "transportRef",
  "capabilities",
  "globalConfigurationApproved",
]);

function selectedProviders(provider) {
  if (provider === undefined) return Object.entries(PROVIDERS);
  if (LAUNCH_ORCHESTRATION_PROVIDERS.includes(provider)) {
    throw new Error(`${provider} gets its orchestration integration with each launch Dure makes; there is nothing to install`);
  }
  if (!Object.hasOwn(PROVIDERS, provider)) throw new Error(`unsupported provider: ${provider}`);
  return [[provider, PROVIDERS[provider]]];
}

/** Install receipts that can configure `provider` for a shell in
 * `workspaceRoot`: the workspace-scoped install first, then the global one. */
export function orchestrationIntegrationReceiptPaths({ provider, homeDirectory, workspaceRoot }) {
  if (provider === undefined) throw new Error("provider is required");
  const [[name, adapter]] = selectedProviders(provider);
  return [false, true].map((global) =>
    path.join(
      targetFor({ provider: name, adapter, homeDirectory, global, workspaceRoot }).installRoot,
      RECEIPT,
    ));
}

function readReceipt(target, expected, payload) {
  const receiptPath = path.join(target.installRoot, RECEIPT);
  if (!fs.existsSync(receiptPath)) {
    return publicStatus(target, {
      status: "missing",
      version: null,
      digest: null,
      transportRef: null,
      capabilities: [],
    });
  }
  try {
    const receipt = JSON.parse(fs.readFileSync(receiptPath, "utf8"));
    const sharedDevelopmentGlobal =
      expected.scope === "global" && expected.channel !== "stable";
    const checks = {
      schema: receipt.schemaVersion === 1,
      provider: receipt.provider === target.provider,
      installRoot: receipt.installRoot === fs.realpathSync(target.installRoot),
      version: sharedDevelopmentGlobal || receipt.version === expected.version,
      cliDigest: sharedDevelopmentGlobal || receipt.cliDigest === expected.cliDigest,
      digest:
        SHA256.test(receipt.digest) &&
        (sharedDevelopmentGlobal || receipt.digest === expected.digest),
      apiVersion: receipt.apiVersion === ORCHESTRATION_API_VERSION,
      channel: sharedDevelopmentGlobal || receipt.channel === expected.channel,
      transport:
        expected.transportRef === undefined ||
        receipt.transportRef === expected.transportRef,
      scope: receipt.scope === expected.scope,
      approval:
        receipt.globalConfigurationApproved ===
        expected.globalConfigurationApproved,
      capabilities: isDeepStrictEqual(
        receipt.capabilities,
        ORCHESTRATION_CLIENT_CAPABILITIES,
      ),
      idleWorker:
        !expected.mcpIdleWorkerAvailable || receipt.mcpIdleWorker?.schemaVersion === 1,
      payload:
        payloadDigest(target.installRoot) ===
        (sharedDevelopmentGlobal ? receipt.digest : expected.digest),
      skill:
        fs.existsSync(path.join(target.skillRoot, "SKILL.md")) &&
        fs.readFileSync(path.join(target.skillRoot, "SKILL.md")).equals(
          fs.readFileSync(
            payload.files.find(([name]) => name === "SKILL.md")[1],
          ),
        ),
      providerAdapter: providerAdapterCurrent(target, receipt),
    };
    const current = Object.values(checks).every(Boolean);
    return publicStatus(target, { ...receipt, status: current ? "current" : "outdated" });
  } catch {
    return publicStatus(target, {
      status: "invalid",
      version: null,
      digest: null,
      transportRef: null,
      capabilities: [],
    });
  }
}

function publicStatus(target, receipt) {
  const installRootRef = orchestrationIntegrationInstallRootRef(
    target.provider,
    receipt.digest,
  );
  const status = {
    provider: target.provider,
    status: receipt.status,
    scope: receipt.scope ?? null,
    installRoot: receipt.installRoot ?? target.installRoot,
    installRootRef,
    skillRoot: receipt.skillRoot ?? target.skillRoot,
    nativeConfigPath: receipt.nativeConfigPath ?? target.nativeConfigPath,
    lifecycleHookPath: receipt.lifecycleHookPath ?? target.hookPath,
    version: receipt.version ?? null,
    cliDigest: receipt.cliDigest ?? null,
    digest: receipt.digest ?? null,
    apiVersion: receipt.apiVersion ?? ORCHESTRATION_API_VERSION,
    channel: receipt.channel ?? null,
    transportRef: receipt.transportRef ?? null,
    capabilities: receipt.capabilities ?? [],
    globalConfigurationApproved: receipt.globalConfigurationApproved ?? false,
  };
  if (!isOrchestrationIntegrationReceipt(status)) {
    throw new Error("orchestration integration receipt is invalid");
  }
  return status;
}

export function isOrchestrationIntegrationReceipt(receipt) {
  return (
    receipt !== null &&
    typeof receipt === "object" &&
    !Array.isArray(receipt) &&
    Object.keys(receipt).length === PUBLIC_RECEIPT_KEYS.size &&
    Object.keys(receipt).every((key) => PUBLIC_RECEIPT_KEYS.has(key)) &&
    Object.keys(PROVIDERS).includes(receipt.provider) &&
    new Set(["current", "outdated", "missing", "invalid", "removed"]).has(
      receipt.status,
    ) &&
    (receipt.scope === null || receipt.scope === "global" || receipt.scope === "workspace") &&
    [
      receipt.installRoot,
      receipt.skillRoot,
      receipt.nativeConfigPath,
      receipt.lifecycleHookPath,
    ].every(
      (value) =>
        typeof value === "string" &&
        value.length <= 4_096 &&
        !/[\u0000-\u001f\u007f]/u.test(value) &&
        path.isAbsolute(value),
    ) &&
    receipt.installRootRef ===
      orchestrationIntegrationInstallRootRef(
        receipt.provider,
        receipt.digest,
      ) &&
    (receipt.version === null ||
      (typeof receipt.version === "string" &&
        SAFE_REFERENCE.test(receipt.version))) &&
    (receipt.cliDigest === null || SHA256.test(receipt.cliDigest)) &&
    (receipt.digest === null || SHA256.test(receipt.digest)) &&
    receipt.apiVersion === ORCHESTRATION_API_VERSION &&
    (receipt.channel === null ||
      (typeof receipt.channel === "string" &&
        SAFE_REFERENCE.test(receipt.channel))) &&
    (receipt.transportRef === null ||
      (typeof receipt.transportRef === "string" &&
        SAFE_REFERENCE.test(receipt.transportRef))) &&
    Array.isArray(receipt.capabilities) &&
    receipt.capabilities.length <= 64 &&
    receipt.capabilities.every(
      (capability) =>
        typeof capability === "string" &&
        SAFE_REFERENCE.test(capability),
    ) &&
    new Set(receipt.capabilities).size === receipt.capabilities.length &&
    typeof receipt.globalConfigurationApproved === "boolean"
  );
}

function payloadDigest(root) {
  const digest = crypto.createHash("sha256");
  for (const name of ORCHESTRATION_PAYLOAD_NAMES) {
    let content;
    try {
      content = fs.readFileSync(path.join(root, name));
    } catch (error) {
      // An intact older bundle may predate an added module. Its receipt still
      // binds the exact retained names and bytes; losing a file that was in
      // that receipt changes the digest and cannot authorize an auto-refresh.
      if (error.code === "ENOENT") continue;
      throw error;
    }
    digest.update(`${name}\0`);
    digest.update(content);
    digest.update("\0");
  }
  return digest.digest("hex");
}

export function inspectOrchestrationIntegrations(options) {
  const payload = loadBundledOrchestrationPayload(options.cliScriptPath);
  const identity = readDureCliIdentity(options.cliScriptPath);
  return selectedProviders(options.provider).map(([provider, adapter]) => {
    const target = targetFor({ ...options, provider, adapter });
    return readReceipt(
      target,
      {
        ...identity,
        channel: options.channel,
        digest: payload.digest,
        transportRef: options.transportRef,
        scope: options.global ? "global" : "workspace",
        globalConfigurationApproved: Boolean(options.global),
      },
      payload,
    );
  });
}

function previouslyApprovedRefreshIsSafe(target, expected, payload) {
  try {
    const receipt = readOwnedReceipt(target);
    if (
      !receipt ||
      receipt.scope !== "global" ||
      receipt.globalConfigurationApproved !== true ||
      receipt.channel !== expected.channel ||
      receipt.transportRef !== expected.transportRef ||
      receipt.apiVersion !== ORCHESTRATION_API_VERSION ||
      !isDeepStrictEqual(
        receipt.capabilities,
        ORCHESTRATION_CLIENT_CAPABILITIES,
      ) ||
      payloadDigest(target.installRoot) !== receipt.digest ||
      !providerAdapterCurrent(target, receipt, { acceptInstalledRelay: true })
    ) {
      return false;
    }
    publicStatus(target, { ...receipt, status: "outdated" });
    preflightSkill(target, payload, receipt);
    return true;
  } catch {
    return false;
  }
}

/** Providers whose existing global approval can authorize an exact refresh. */
export function approvedOrchestrationIntegrationRefreshProviders(options) {
  if (!options.global) return [];
  const payload = loadBundledOrchestrationPayload(options.cliScriptPath);
  const identity = readDureCliIdentity(options.cliScriptPath);
  return selectedProviders(options.provider).flatMap(([provider, adapter]) => {
    const target = targetFor({ ...options, provider, adapter });
    const expected = {
      ...identity,
      channel: options.channel,
      digest: payload.digest,
      transportRef: options.transportRef ?? "direct-outbound",
      scope: "global",
      globalConfigurationApproved: true,
    };
    return previouslyApprovedRefreshIsSafe(target, expected, payload)
      ? [provider]
      : [];
  });
}

export function mutateOrchestrationIntegrations(options) {
  if (options.global && !options.approval && options.action !== "refresh") {
    throw new Error("global provider configuration requires --approve-global-config");
  }
  const payload = loadBundledOrchestrationPayload(options.cliScriptPath);
  const identity = readDureCliIdentity(options.cliScriptPath);
  const providers = selectedProviders(options.provider);
  if (options.action === "refresh") {
    if (!options.global || options.provider === undefined) {
      throw new Error("approved integration refresh requires one global provider");
    }
    const approved = new Set(
      approvedOrchestrationIntegrationRefreshProviders(options),
    );
    if (!approved.has(options.provider)) {
      throw new Error(
        "previously approved integration is not safe to refresh automatically",
      );
    }
  }
  if (options.action === "uninstall") {
    // Every provider is checked before the first one changes.
    const removals = providers.map(([provider, adapter]) => {
      const target = targetFor({ ...options, provider, adapter });
      assertSafeTarget(target.installRoot, target.providerRoot, options.installRoot !== undefined);
      const remove = prepareIntegrationRemoval({
        target,
        global: Boolean(options.global),
        dureHome: dureHomeOf(options),
        timeoutMs: options.sharedStateLockTimeoutMs,
      });
      return { target, remove };
    });
    const failed = [];
    for (const { remove } of removals) {
      try {
        remove();
      } catch (error) {
        failed.push(error.message);
      }
    }
    if (failed.length > 0) throw new Error(failed.join(". "));
    return removals.map(({ target }) => {
      return publicStatus(target, {
        status: "removed",
        scope: options.global ? "global" : "workspace",
        version: identity.version,
        digest: payload.digest,
        channel: options.channel,
        transportRef: options.transportRef ?? null,
        capabilities: [],
        globalConfigurationApproved: Boolean(
          options.global && options.approval,
        ),
      });
    });
  }
  return providers.map(([provider, adapter]) => {
    const target = targetFor({ ...options, provider, adapter });
    if (
      options.action !== "install" &&
      options.action !== "update" &&
      options.action !== "refresh"
    ) {
      throw new Error(`unsupported integration action: ${options.action}`);
    }
    assertReference("channel", options.channel);
    if (options.transportRef !== undefined) assertReference("transportRef", options.transportRef);
    return installPayload(target, payload, identity, {
      ...options,
      approval: options.approval || options.action === "refresh",
    });
  });
}

export function runOrchestrationIntegrationAction(action, options) {
  if (action === "status") return inspectOrchestrationIntegrations(options);
  return mutateOrchestrationIntegrations({ ...options, action });
}

function installPayload(target, payload, identity, options) {
  assertSafeTarget(target.installRoot, target.providerRoot, options.installRoot !== undefined);
  fs.mkdirSync(path.dirname(target.installRoot), { recursive: true });
  const canonicalRoot = path.join(
    fs.realpathSync(path.dirname(target.installRoot)),
    path.basename(target.installRoot),
  );
  const canonicalTarget = {
    ...target,
    installRoot: canonicalRoot,
    skillRoot: path.resolve(target.skillRoot),
    nativeConfigPath: path.resolve(target.nativeConfigPath),
    hookPath: path.resolve(target.hookPath),
  };
  const previousReceipt = readOwnedReceipt(canonicalTarget);
  preflightSkill(canonicalTarget, payload, previousReceipt);

  const runtimeExecutable = fs.realpathSync(process.execPath);
  const lifecycleCommand = lifecycleHookCommand(
    lifecycleRuntimeExecutable(runtimeExecutable),
    path.join(canonicalRoot, LIFECYCLE_SCRIPT),
  );
  const receipt = {
    schemaVersion: 1,
    provider: target.provider,
    scope: options.global ? "global" : "workspace",
    transportRef: options.transportRef ?? "direct-outbound",
    channel: options.channel,
    installRoot: canonicalRoot,
    skillRoot: canonicalTarget.skillRoot,
    nativeConfigPath: canonicalTarget.nativeConfigPath,
    lifecycleHookPath: canonicalTarget.hookPath,
    lifecycleCommand,
    runtimeExecutable,
    version: identity.version,
    cliDigest: identity.cliDigest,
    digest: payload.digest,
    apiVersion: ORCHESTRATION_API_VERSION,
    capabilities: ORCHESTRATION_CLIENT_CAPABILITIES,
    globalConfigurationApproved: Boolean(options.global && options.approval),
  };
  const mcpIdleWorker = immutableOrchestrationIdleWorker(options.cliScriptPath);
  if (mcpIdleWorker) receipt.mcpIdleWorker = mcpIdleWorker;
  const providerFiles = prepareProviderInstall(canonicalTarget, receipt, previousReceipt);
  const snapshots = snapshotFiles([
    canonicalTarget.hookPath,
    path.join(canonicalTarget.skillRoot, "SKILL.md"),
  ]);
  const stage = fs.mkdtempSync(path.join(path.dirname(canonicalRoot), ".dure-orchestration-stage-"));
  const backup = `${canonicalRoot}.previous-${process.pid}-${crypto.randomUUID()}`;
  let hadPreviousRoot = false;
  try {
    for (const [name, source] of payload.files) {
      const destination = path.join(stage, name);
      fs.mkdirSync(path.dirname(destination), { recursive: true });
      fs.copyFileSync(source, destination);
    }
    fs.writeFileSync(
      path.join(stage, "provider-adapter.json"),
      `${JSON.stringify(
        {
          schemaVersion: 1,
          provider: target.provider,
          mcp: path.join(canonicalRoot, "mcp.json"),
          lifecycle: path.join(canonicalRoot, "lifecycle.json"),
          client: path.join(canonicalRoot, "orchestration-client.mjs"),
          mcpServer: path.join(canonicalRoot, "orchestration-mcp-server.mjs"),
          nativeConfig: canonicalTarget.nativeConfigPath,
          lifecycleHook: canonicalTarget.hookPath,
        },
        null,
        2,
      )}\n`,
      { mode: 0o600 },
    );
    fs.writeFileSync(path.join(stage, RECEIPT), `${JSON.stringify(receipt, null, 2)}\n`, {
      mode: 0o600,
    });
    if (fs.existsSync(canonicalRoot)) {
      fs.renameSync(canonicalRoot, backup);
      hadPreviousRoot = true;
    }
    fs.renameSync(stage, canonicalRoot);
    writeFileAtomic(
      path.join(canonicalTarget.skillRoot, "SKILL.md"),
      fs.readFileSync(path.join(canonicalRoot, "SKILL.md")),
    );
    commitNativeConfig(
      canonicalTarget,
      options,
      () => prepareNativeConfig(canonicalTarget, receipt, previousReceipt),
      () => {
        writeFileAtomic(canonicalTarget.hookPath, providerFiles.hooks);
        if (hadPreviousRoot) fs.rmSync(backup, { recursive: true });
      },
    );
    return publicStatus(canonicalTarget, { ...receipt, status: "current" });
  } catch (error) {
    restoreFiles(snapshots);
    if (fs.existsSync(canonicalRoot)) fs.rmSync(canonicalRoot, { recursive: true });
    if (hadPreviousRoot && fs.existsSync(backup)) fs.renameSync(backup, canonicalRoot);
    if (fs.existsSync(stage)) fs.rmSync(stage, { recursive: true });
    throw error;
  }
}

function readOwnedReceipt(target) {
  if (!fs.existsSync(target.installRoot)) return null;
  if (fs.lstatSync(target.installRoot).isSymbolicLink()) {
    throw new Error(`refusing orchestration payload symlink: ${target.installRoot}`);
  }
  const canonicalRoot = fs.realpathSync(target.installRoot);
  const receiptPath = path.join(target.installRoot, RECEIPT);
  if (!fs.existsSync(receiptPath)) {
    if (fs.readdirSync(target.installRoot).length === 0) return null;
    throw new Error(`refusing to replace unowned integration root: ${target.installRoot}`);
  }
  const receipt = JSON.parse(fs.readFileSync(receiptPath, "utf8"));
  if (
    receipt.schemaVersion !== 1 ||
    receipt.provider !== target.provider ||
    receipt.installRoot !== canonicalRoot
  ) {
    throw new Error(`refusing to replace unowned integration root: ${target.installRoot}`);
  }
  return receipt;
}

function preflightSkill(target, payload, previousReceipt) {
  const skillRoot = target.skillRoot;
  if (!fs.existsSync(skillRoot)) return;
  if (fs.lstatSync(skillRoot).isSymbolicLink()) {
    throw new Error(`refusing orchestration skill symlink: ${skillRoot}`);
  }
  const entries = fs.readdirSync(skillRoot);
  if (entries.some((entry) => entry !== "SKILL.md")) {
    throw new Error(`refusing to replace unowned orchestration skill: ${skillRoot}`);
  }
  const skillPath = path.join(skillRoot, "SKILL.md");
  if (!fs.existsSync(skillPath)) return;
  const installed = fs.readFileSync(skillPath);
  const bundled = fs.readFileSync(payload.files.find(([name]) => name === "SKILL.md")[1]);
  const previous = previousReceipt
    ? path.join(previousReceipt.installRoot, "SKILL.md")
    : null;
  if (
    !installed.equals(bundled) &&
    (!previous || !fs.existsSync(previous) || !installed.equals(fs.readFileSync(previous)))
  ) {
    throw new Error(`refusing to replace unowned orchestration skill: ${skillPath}`);
  }
}

function prepareProviderInstall(target, receipt, previousReceipt) {
  const nativeConfig = prepareNativeConfig(target, receipt, previousReceipt);
  if (target.staged) {
    return {
      nativeConfig,
      hooks: `${JSON.stringify(
        {
          schemaVersion: 1,
          hooks: {
            SessionStart: [
              {
                hooks: [{ type: "command", command: receipt.lifecycleCommand }],
              },
            ],
          },
        },
        null,
        2,
      )}\n`,
    };
  }
  return { nativeConfig, hooks: prepareLifecycleHook(target, receipt, previousReceipt) };
}

function prepareNativeConfig(target, receipt, previousReceipt) {
  if (target.staged) {
    return `${JSON.stringify(
      {
        schemaVersion: 1,
        servers: {
          [MCP_NAME]: claudeMcpEntry(receipt),
        },
      },
      null,
      2,
    )}\n`;
  }
  return target.adapter.nativeConfig === "claude-json"
    ? prepareClaudeMcp(target.nativeConfigPath, receipt, previousReceipt)
    : prepareCodexMcp(target.nativeConfigPath, receipt);
}

function prepareClaudeMcp(configPath, receipt, previousReceipt) {
  const settings = readJsonObject(configPath, "provider MCP config");
  settings.mcpServers = settings.mcpServers ?? {};
  if (typeof settings.mcpServers !== "object" || Array.isArray(settings.mcpServers)) {
    throw new Error(`provider MCP config is invalid: ${configPath}`);
  }
  const current = settings.mcpServers[MCP_NAME];
  const expected = claudeMcpEntry(receipt);
  const previous = previousReceipt ? claudeMcpEntry(previousReceipt) : null;
  if (
    current &&
    !mcpEntryMatches(current, expected) &&
    !(previous && mcpEntryMatches(current, previous)) &&
    !installedRelayOfOtherVersion(current, expected, receipt.provider)
  ) {
    throw new Error(`provider MCP name is already owned: ${configPath}`);
  }
  settings.mcpServers[MCP_NAME] = { ...(current ?? {}), ...expected };
  return `${JSON.stringify(settings, null, 2)}\n`;
}

// Claude's shared-state sync can restore an older copy of this entry after an
// update has already moved the receipt on, so the entry matches neither
// receipt. It is still Dure's when it is this provider's relay from the same
// installed version tree as the expected relay, differing only by version.
function installedRelayOfOtherVersion(candidate, expected, provider) {
  const relay = relayEntryLayout(candidate);
  const current = relayEntryLayout(expected);
  return Boolean(
    relay &&
      current &&
      relay.provider === provider &&
      relay.versionsRoot === current.versionsRoot &&
      relay.binaryDirectory === current.binaryDirectory &&
      relay.command === current.command,
  );
}

function claudeMcpEntry(receipt) {
  if (receipt.mcpIdleWorker !== undefined) {
    const worker = receipt.mcpIdleWorker;
    if (
      worker?.schemaVersion !== 1 ||
      ![worker.executable, worker.worker, worker.catalogue].every(
        (pathname) => typeof pathname === "string" && path.isAbsolute(pathname),
      )
    ) {
      throw new Error("MCP idle worker receipt is invalid");
    }
    return {
      type: "stdio",
      ...mcpRelay(worker, receipt.runtimeExecutable, integrationReceiptOf(receipt)),
    };
  }
  return {
    type: "stdio",
    command: receipt.runtimeExecutable,
    args: [path.join(receipt.installRoot, MCP_SERVER_SCRIPT)],
  };
}

function mcpEntryMatches(candidate, expected) {
  return (
    candidate?.type === expected.type &&
    candidate?.command === expected.command &&
    isDeepStrictEqual(candidate?.args, expected.args)
  );
}

function prepareCodexMcp(configPath, receipt) {
  const next = editCodexConfig(configPath, (content) =>
    withCodexBlock(content, codexBlockOf(receipt), isDureCodexEntry(receipt)));
  if (next === null) throw new Error(`provider MCP name is already owned: ${configPath}`);
  return next;
}

const isDureCodexEntry = (receipt) => (entry) =>
  mcpEntryMatches(entry, claudeMcpEntry(receipt)) ||
  relayEntryLayout(entry)?.provider === "codex" ||
  entry.args?.[0] === path.join(receipt.installRoot, MCP_SERVER_SCRIPT);

/** What `edit` makes of the config. One that can't be read stays as it is. */
function editCodexConfig(configPath, edit) {
  const content = readTextFile(configPath);
  try {
    // Any other text would come back with its odd characters replaced.
    if (content.includes("\ufffd") && !fs.readFileSync(configPath).equals(Buffer.from(content))) {
      throw new Error("it is not UTF-8 text");
    }
    return edit(content);
  } catch (error) {
    throw new Error(`${configPath} can't be changed: ${error.message}`);
  }
}

const codexBlockOf = (receipt) => renderCodexBlock({ ...claudeMcpEntry(receipt), digest: receipt.digest });

function prepareLifecycleHook(target, receipt, previousReceipt) {
  const settings = readJsonObject(target.hookPath, "provider lifecycle hook config");
  // Codex keys hook trust by group position, so a changed command keeps the
  // owned hook's place: moving it to the end would re-key every later hook.
  // Removing the last owned hook can remove SessionStart and its hooks map.
  // Recreate the insertion containers after cleanup when the Node path changes.
  if (previousReceipt?.lifecycleCommand && previousReceipt.lifecycleCommand !== receipt.lifecycleCommand) {
    if (!hookCommandRegistered(settings, receipt.lifecycleCommand)) {
      replaceFirstHookCommand(settings, previousReceipt.lifecycleCommand, receipt.lifecycleCommand);
    }
    removeHooks(settings, (command) => command === previousReceipt.lifecycleCommand);
  }
  settings.hooks = settings.hooks ?? {};
  if (typeof settings.hooks !== "object" || Array.isArray(settings.hooks)) {
    throw new Error(`provider lifecycle hook config is invalid: ${target.hookPath}`);
  }
  settings.hooks.SessionStart = Array.isArray(settings.hooks.SessionStart)
    ? settings.hooks.SessionStart
    : [];
  if (!hookCommandRegistered(settings, receipt.lifecycleCommand)) {
    settings.hooks.SessionStart.push({
      matcher: target.adapter.hookMatcher,
      hooks: [{ type: "command", command: receipt.lifecycleCommand }],
    });
  }
  return `${JSON.stringify(settings, null, 2)}\n`;
}

function providerAdapterCurrent(target, receipt, { acceptInstalledRelay = false } = {}) {
  if (
    receipt.nativeConfigPath !== path.resolve(target.nativeConfigPath) ||
    receipt.lifecycleHookPath !== path.resolve(target.hookPath) ||
    typeof receipt.lifecycleCommand !== "string" ||
    typeof receipt.runtimeExecutable !== "string"
  ) {
    return false;
  }
  if (target.staged) {
    const manifest = readJsonObject(target.nativeConfigPath, "staged MCP manifest");
    const hooks = readJsonObject(target.hookPath, "staged lifecycle hook manifest");
    return (
      mcpEntryMatches(manifest.servers?.[MCP_NAME], claudeMcpEntry(receipt)) &&
      hookCommandRegistered(hooks, receipt.lifecycleCommand)
    );
  }
  let nativeCurrent;
  if (target.adapter.nativeConfig === "claude-json") {
    const entry = readJsonObject(target.nativeConfigPath, "provider MCP config").mcpServers?.[MCP_NAME];
    const expected = claudeMcpEntry(receipt);
    nativeCurrent =
      mcpEntryMatches(entry, expected) ||
      (acceptInstalledRelay && installedRelayOfOtherVersion(entry, expected, receipt.provider));
  } else {
    nativeCurrent = hasCodexBlock(
      readTextFile(target.nativeConfigPath),
      codexBlockOf(receipt),
      isDureCodexEntry(receipt),
    );
  }
  const hooks = readJsonObject(target.hookPath, "provider lifecycle hook config");
  return nativeCurrent && hookCommandRegistered(hooks, receipt.lifecycleCommand);
}

function hookCommandRegistered(settings, command) {
  const groups = settings?.hooks?.SessionStart;
  return (
    Array.isArray(groups) &&
    groups.some(
      (group) =>
        Array.isArray(group?.hooks) && group.hooks.some((hook) => hook?.command === command),
    )
  );
}

function replaceFirstHookCommand(settings, command, replacement) {
  for (const group of Array.isArray(settings?.hooks?.SessionStart) ? settings.hooks.SessionStart : []) {
    const hook = Array.isArray(group?.hooks) ? group.hooks.find((entry) => entry?.command === command) : undefined;
    if (hook) {
      hook.command = replacement;
      return;
    }
  }
}

/**
 * The Node path the provider lifecycle hook names. Codex trusts a hook by its
 * command text, so a command naming one immutable CLI build
 * (`versions/<build>/bin/node`) needs another review after every update, and
 * unattended sessions stop at that review. When the running Node is the build
 * the install's `current` pointer selects, name it through that pointer: the
 * command then stays the same across updates. Any other runtime keeps its
 * resolved path.
 */
export function lifecycleRuntimeExecutable(runtimeExecutable) {
  const binaryDirectory = path.dirname(runtimeExecutable);
  const versionsRoot = path.dirname(path.dirname(binaryDirectory));
  if (path.basename(binaryDirectory) !== "bin" || path.basename(versionsRoot) !== "versions") {
    return runtimeExecutable;
  }
  const stable = path.join(
    path.dirname(versionsRoot),
    "current",
    "bin",
    path.basename(runtimeExecutable),
  );
  try {
    return fs.realpathSync(stable) === runtimeExecutable ? stable : runtimeExecutable;
  } catch {
    return runtimeExecutable;
  }
}

// Rewrites the provider's native config from its contents at commit time, then
// runs the rest of the commit. A global Claude config is a source of the
// desktop Claude shared-state sync, so the read, the write and any rollback of
// it happen under the sync's lock: a sync write that lands while the payload is
// staged is kept, and a rollback puts back exactly the file it replaced.
function commitNativeConfig(target, options, prepare, rest) {
  const nativeConfigPath = path.resolve(target.nativeConfigPath);
  const commit = () => {
    const snapshot = snapshotFiles([nativeConfigPath]);
    let written = false;
    try {
      const next = prepare();
      const isCodexConfig = !target.staged && target.adapter.nativeConfig === "codex-toml";
      if (isCodexConfig && snapshot.get(nativeConfigPath).exists && next !== readTextFile(nativeConfigPath)) {
        keepSettingsCopy(nativeConfigPath);
      }
      writeFileAtomic(nativeConfigPath, next);
      written = true;
      rest();
    } catch (error) {
      if (written) restoreFiles(snapshot);
      throw error;
    }
  };
  if (target.staged || target.adapter.nativeConfig !== "claude-json" || !options.global) return commit();
  return holdingClaudeSharedState({ dureHome: dureHomeOf(options), timeoutMs: options.sharedStateLockTimeoutMs }, commit);
}

const dureHomeOf = (options) => options.dureHome ?? path.join(options.homeDirectory, ".dure");

function readJsonObject(filePath, label) {
  if (!fs.existsSync(filePath)) return {};
  if (fs.lstatSync(filePath).isSymbolicLink()) throw new Error(`refusing ${label} symlink: ${filePath}`);
  let value;
  try {
    value = JSON.parse(fs.readFileSync(filePath, "utf8"));
  } catch (error) {
    // Node's own message quotes the file, which can hold a person's secrets.
    if (!(error instanceof SyntaxError)) throw error;
    throw new Error(`${label} is not valid JSON: ${filePath}`);
  }
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    throw new Error(`${label} is invalid: ${filePath}`);
  }
  return value;
}

function readTextFile(filePath) {
  if (!fs.existsSync(filePath)) return "";
  if (fs.lstatSync(filePath).isSymbolicLink()) {
    throw new Error(`refusing provider config symlink: ${filePath}`);
  }
  return fs.readFileSync(filePath, "utf8");
}

function snapshotFiles(paths) {
  return new Map(
    paths.map((filePath) => [
      filePath,
      fs.existsSync(filePath)
        ? { exists: true, content: fs.readFileSync(filePath), mode: fs.statSync(filePath).mode }
        : { exists: false },
    ]),
  );
}

function restoreFiles(snapshots) {
  for (const [filePath, snapshot] of snapshots) {
    if (snapshot.exists) {
      writeFileAtomic(filePath, snapshot.content, snapshot.mode);
    } else if (fs.existsSync(filePath)) {
      fs.rmSync(filePath);
    }
  }
}

/** Writes the whole file in one step and keeps its permissions, or gives a new
 * one `mode`. */
function writeFileAtomic(filePath, content, mode = fs.statSync(filePath, { throwIfNoEntry: false })?.mode ?? 0o600) {
  fs.mkdirSync(path.dirname(filePath), { recursive: true });
  if (fs.existsSync(filePath) && fs.lstatSync(filePath).isSymbolicLink()) {
    throw new Error(`refusing provider config symlink: ${filePath}`);
  }
  const temporary = path.join(
    path.dirname(filePath),
    `.${path.basename(filePath)}.next-${process.pid}-${crypto.randomUUID()}`,
  );
  try {
    fs.writeFileSync(temporary, content, { mode: 0o600 });
    fs.chmodSync(temporary, mode & 0o7777);
    fs.renameSync(temporary, filePath);
  } finally {
    if (fs.existsSync(temporary)) fs.rmSync(temporary);
  }
}

function assertSafeTarget(targetPath, providerRoot, explicitRoot) {
  const resolvedTarget = path.resolve(targetPath);
  const resolvedProvider = path.resolve(providerRoot);
  if (
    resolvedTarget === path.parse(resolvedTarget).root ||
    resolvedTarget === resolvedProvider ||
    (!explicitRoot && !resolvedTarget.startsWith(`${resolvedProvider}${path.sep}`)) ||
    (explicitRoot && resolvedTarget.split(path.sep).filter(Boolean).length < 3)
  ) {
    throw new Error(`integration install root must stay below provider root: ${resolvedTarget}`);
  }
}

function assertReference(field, value) {
  if (typeof value !== "string" || !SAFE_REFERENCE.test(value)) {
    throw new Error(`${field} is invalid`);
  }
}
