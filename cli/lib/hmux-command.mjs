import { homedir } from "node:os";
import { join } from "node:path";

/**
 * The Hmux executable this CLI runs: `DURE_HMUX_BIN`, which the packaged CLI
 * sets to the Hmux of its own release; a dev channel's own build; or the
 * `hmux` on PATH.
 */
export function hmuxCommand(environment = process.env) {
  const configured = environment.DURE_HMUX_BIN?.trim();
  if (configured) return configured;
  const channel = environment.DURE_APP_CHANNEL ?? environment.HEBBIAN_APP_CHANNEL ?? "stable";
  if (channel.startsWith("dev-")) {
    return join(
      homedir(),
      ".local",
      "share",
      "hmux",
      "channels",
      channel,
      "bin",
      process.platform === "win32" ? "hmux.exe" : "hmux",
    );
  }
  return environment.HEBBIAN_HMUX_BIN?.trim() || "hmux";
}
