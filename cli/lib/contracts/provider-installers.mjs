/** The providers' own installers for macOS and Linux: the script, the shell it
 * runs in, and the folder below HOME it puts the program in. The app shows and
 * runs them; a backend also looks for programs in their folders. */
export const POSIX_PROVIDER_INSTALLERS = Object.freeze({
  claude: { url: "https://claude.ai/install.sh", shell: "bash", folder: ".local/bin" },
  codex: { url: "https://chatgpt.com/codex/install.sh", shell: "sh", folder: ".local/bin" },
  kimi: { url: "https://code.kimi.com/kimi-code/install.sh", shell: "bash", folder: ".kimi-code/bin" },
  cursor: { url: "https://cursor.com/install", shell: "bash", folder: ".local/bin" },
  hermes: { url: "https://hermes-agent.nousresearch.com/install.sh", shell: "bash", folder: ".local/bin" },
  antigravity: { url: "https://antigravity.google/cli/install.sh", shell: "bash", folder: ".local/bin" },
});
