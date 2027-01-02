// Where `dure integration` writes for each provider: the provider's own
// settings, its hook file and the folder Dure's payload and receipt lie in, in
// the person's home, in a project or in a folder of its own. The installer
// writes there, `dure backend remove` names the same places in its plan, and
// release-uses.mjs reads which release they name.

import fs from "node:fs";
import path from "node:path";
import { closeToOthers } from "./app-control-location.mjs";
import { LAUNCH_ORCHESTRATION_PROVIDERS } from "./orchestration-launch-integration.mjs";

const PROVIDERS = Object.freeze({
  claude: {
    directory: ".claude",
    skillDirectory: ["skills", "dure-orchestration"],
    nativeConfig: "claude-json",
    hookFile: "settings.json",
    hookMatcher: "",
  },
  codex: {
    directory: ".codex",
    skillDirectory: ["skills", "dure-orchestration"],
    nativeConfig: "codex-toml",
    hookFile: "hooks.json",
    hookMatcher: "startup|resume|clear",
  },
});
/** Providers that need an explicit installation in the provider's settings. */
export const INSTALLABLE_PROVIDERS = Object.freeze(Object.keys(PROVIDERS));
/** The providers with Dure's durable inbox, installed or launch-delivered. */
export const ORCHESTRATION_INTEGRATION_PROVIDERS = Object.freeze([...INSTALLABLE_PROVIDERS, ...LAUNCH_ORCHESTRATION_PROVIDERS]);
/** The file, beside the payload, that says what an install put there. */
export const RECEIPT = "install-receipt.json";

export function selectedProviders(provider) {
  if (provider === undefined) return Object.entries(PROVIDERS);
  if (LAUNCH_ORCHESTRATION_PROVIDERS.includes(provider)) {
    throw new Error(`${provider} gets its orchestration integration with each launch Dure makes; there is nothing to install`);
  }
  if (!Object.hasOwn(PROVIDERS, provider)) throw new Error(`unsupported provider: ${provider}`);
  return [[provider, PROVIDERS[provider]]];
}

export function targetFor({ provider, adapter, homeDirectory, global, installRoot, workspaceRoot }) {
  const workspace = path.resolve(workspaceRoot ?? process.cwd());
  const providerRoot = global
    ? path.join(homeDirectory, adapter.directory)
    : path.join(workspace, adapter.directory);
  const sharedStage = installRoot !== undefined;
  const payloadRoot = sharedStage
    ? path.join(installRoot, "payloads", provider)
    : path.join(providerRoot, "dure", "orchestration");
  const stagedProviderRoot = sharedStage ? path.join(installRoot, "provider", provider) : providerRoot;
  return {
    adapter,
    provider,
    providerRoot,
    installRoot: payloadRoot,
    skillRoot: installRoot
      ? path.join(stagedProviderRoot, "skills", "dure-orchestration")
      : path.join(providerRoot, ...adapter.skillDirectory),
    nativeConfigPath: installRoot
      ? path.join(stagedProviderRoot, "mcp-servers.json")
      : adapter.nativeConfig === "claude-json"
        ? global
          ? path.join(homeDirectory, ".claude.json")
          : path.join(workspace, ".mcp.json")
        : path.join(providerRoot, "config.toml"),
    hookPath: path.join(stagedProviderRoot, installRoot ? "lifecycle-hooks.json" : adapter.hookFile),
    staged: sharedStage,
  };
}

/** An install only ever writes into, and takes away, a folder of its own. */
export function assertSafeTarget(targetPath, providerRoot, explicitRoot) {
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

/** Whether other accounts of a Windows computer may change `file`. It only asks. */
export const othersMayChange = (file) => process.platform === "win32" && fs.existsSync(file) &&
  closeToOthers(file, { file: true, readable: true }) === "changeable";

/** Closes the empty `folder` Dure just made for a copy of `file` to other
 * accounts of a Windows computer. */
export function closeMadeFolder(folder, file) {
  if (process.platform !== "win32" || closeToOthers(folder, { made: true }) === "closed") return;
  throw new Error(`${file} wasn't changed: Dure couldn't keep other accounts out of ${folder}, where it keeps a copy meanwhile`);
}

/** Whether `target` is in the person's own folder of the provider, as an install
 * for the workspace is when that is the home folder. */
function isInTheHome({ providerRoot, adapter }, homeDirectory) {
  const real = (folder) => fs.existsSync(folder) ? fs.realpathSync.native(folder) : path.resolve(folder);
  return real(providerRoot) === real(path.join(homeDirectory, adapter.directory));
}

/**
 * Refuses an install into the person's own settings on Windows that other
 * accounts of the computer may change. The install saves them as new files, which would hide
 * that, and what others wrote would pass for the person's own.
 */
export function refuseSettingsOthersMayChange(targets, homeDirectory) {
  const own = targets.filter((target) => !target.staged && isInTheHome(target, homeDirectory));
  for (const file of own.flatMap((target) => [target.nativeConfigPath, target.hookPath])) {
    if (!othersMayChange(file)) continue;
    throw new Error(`Other accounts on this computer may change ${file}, so Dure didn't change its agent integration. ` +
      "Take their access away under its Properties, Security. Check the settings there for anything you didn't add, " +
      "then try again.");
  }
}

/** The Dure home whose accounts hold copies of the settings. */
export const dureHomeOf = (options) => options.dureHome ?? path.join(options.homeDirectory, ".dure");

/** The providers an install without `--provider` covers, or that one. */
export const orchestrationIntegrationProviders = (provider) =>
  selectedProviders(provider).map(([name]) => name);

/** The files an install of `provider`, or of every provider, writes that name
 * the release it came from: the MCP entry, the hook and the receipt. */
export function orchestrationIntegrationFiles({ provider, ...location }) {
  return selectedProviders(provider).flatMap(([name, adapter]) => {
    const target = targetFor({ provider: name, adapter, ...location });
    return [target.nativeConfigPath, target.hookPath, path.join(target.installRoot, RECEIPT)];
  });
}

/** The same entries in one Dure account's own folder, which holds a copy of
 * its provider's settings. */
export function orchestrationIntegrationAccountFiles(accountDirectory) {
  return Object.values(PROVIDERS).flatMap((adapter) =>
    [adapter.nativeConfig === "claude-json" ? ".claude.json" : "config.toml", adapter.hookFile].map(
      (name) => path.join(accountDirectory, name),
    ));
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

/** What a global integration writes in a home, for every provider, relative to
 * that home and with `/` between names: the `settings` files that hold Dure's
 * entries beside the person's own, and the `folders` that hold only Dure's. */
export function globalIntegrationPaths() {
  const home = path.resolve("/");
  return Object.entries(PROVIDERS).map(([provider, adapter]) => {
    const target = targetFor({ provider, adapter, homeDirectory: home, global: true });
    const inHome = (location) => path.relative(home, location).split(path.sep).join("/");
    return {
      provider,
      settings: [target.nativeConfigPath, target.hookPath].map(inHome),
      folders: [target.installRoot, target.skillRoot].map(inHome),
    };
  });
}
