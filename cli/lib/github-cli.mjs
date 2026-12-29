import { execFile } from "./program-launch.mjs";

// Both local commands and shared reads use the person's gh sign-in.
export function executeGithubCli(
  args,
  { signal, gh = "gh", environment = process.env, timeoutMs = 20_000 } = {},
) {
  const env = {
    ...environment,
    GH_PROMPT_DISABLED: "1",
    GH_NO_UPDATE_NOTIFIER: "1",
    GH_PAGER: "cat",
    PAGER: "cat",
    NO_COLOR: "1",
    CLICOLOR: "0",
    GIT_TERMINAL_PROMPT: "0",
  };
  delete env.GH_DEBUG;
  delete env.DEBUG;
  delete env.GH_FORCE_TTY;
  return new Promise((resolve) => {
    execFile(
      gh,
      args,
      {
        env,
        signal,
        timeout: timeoutMs,
        killSignal: "SIGKILL",
        maxBuffer: 2 * 1024 * 1024,
        encoding: "utf8",
        windowsHide: true,
      },
      (error, stdout, stderr) => resolve({ error, stdout, stderr }),
    );
  });
}
