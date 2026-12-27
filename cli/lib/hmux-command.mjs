import { absoluteProgramPath, environmentValue } from "./program-launch.mjs";
import { homedir } from "node:os";
import { dirname, join, win32 } from "node:path";

/** Packaged CLIs pin Hmux. Windows otherwise uses the sibling executable. */
export function hmuxCommand(environment = process.env, platform = process.platform, cliScriptPath) {
  if (platform === "win32") {
    const get = (name) => environmentValue(environment, name, platform);
    const folder = get("HMUX_INSTALL_DIR") ||
      (cliScriptPath ? win32.dirname(cliScriptPath) : dirname(import.meta.dirname));
    const command = get("DURE_HMUX_BIN") || get("HEBBIAN_HMUX_BIN") || win32.join(folder, "hmux.exe");
    if (!absoluteProgramPath(command, platform)) {
      // Refusal harm (access): a relative override lets the working directory select the program to run.
      throw Object.assign(new Error("the Hmux executable must be an absolute path"), {
        code: "local_backend_hmux_executable_invalid",
      });
    }
    return command;
  }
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
      "hmux",
    );
  }
  return environment.HEBBIAN_HMUX_BIN?.trim() || "hmux";
}
