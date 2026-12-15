// On Windows corepack is a command file (corepack.cmd). Without a shell, Node
// starts only .exe and .com files, so corepack starts through the command
// interpreter there.

/**
 * The command and arguments that start `command` with `args` on `platform`,
 * with `environment` naming the Windows command interpreter.
 */
export function startableCommand(
  { command, args },
  { platform = process.platform, environment = process.env } = {},
) {
  if (platform !== "win32" || command !== "corepack") return { command, args };
  return {
    command: environment.ComSpec || environment.COMSPEC || "cmd.exe",
    args: ["/d", "/s", "/c", command, ...args],
  };
}
