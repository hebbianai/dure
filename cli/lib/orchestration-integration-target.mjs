// Where `dure integration` writes for each provider: the installer writes
// there, and `dure backend remove` names the same places in its plan.
import path from "node:path";

export const PROVIDERS = Object.freeze({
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
