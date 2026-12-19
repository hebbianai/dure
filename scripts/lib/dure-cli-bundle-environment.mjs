import { join } from "node:path";

/** What scripts/stage-dure-cli.mjs gives the process that bundles the packaged
 * Dure CLI. Programs, build IDs and versions come from this checkout alone,
 * whatever the caller's environment names. `backend` is the folder that the
 * Linux backend was just built into; on a Mac the bundling process builds it. */
export function dureCliBundleEnvironment({ environment, root, revision, target, backend }) {
  const own = Object.entries(environment).filter(([key]) =>
    !/^(CARGO_BUILD_TARGET$|DURE_CLI_|HEBBIAN_IDE_CLI_|DURE_HMUX_|HMUX_BUILD_ID$|DURE_CONTROL_PLANE_BIN$|DURE_CLAUDE_PROCESS_RELAY_BIN$)/.test(key));
  return {
    ...Object.fromEntries(own),
    DURE_APP_CHANNEL: "stable",
    DURE_CLI_SOURCE_REVISION: revision,
    DURE_HMUX_BIN: join(root, "src-tauri", "binaries", `hmux-${target}`),
    DURE_HMUX_RUNTIME_BIN: join(root, "src-tauri", "binaries", `hmux-runtime-${target}`),
    DURE_HMUX_BUILD_ID: `release-${revision}`,
    ...(backend ? { DURE_CONTROL_PLANE_BIN: join(backend, "dure-control-plane") } : {}),
  };
}
