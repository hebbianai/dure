/** When a new Run is headless, what it runs on then and who answers what it
 * asks, for dure run --help. */
export const RUN_HEADLESS_HELP = `In a terminal or CI environment without a verified calling pane, the Run executes headlessly.
A pane follows the connected app's “New agents open in” setting. A headless Run uses the provider's
chat runtime when the host has one (read it with dure transcript AGENT_ID) and a terminal session
otherwise. A local Run the connected app adopts stays a terminal session, unless --runtime chat asks
for its chat runtime; the app lists either without a pane. When that default is a
terminal session but the execution host has no Dure-managed terminal integration for the provider,
the Run starts in the provider's chat runtime instead and says so on stderr.
A headless Run asks for approvals as any other does, and waits until a person answers. What a Chat
agent asks is answered in the Dure app, on a computer or phone connected to the backend: no dure
command answers it, dure send included, and dure transcript AGENT_ID shows it. What a terminal agent
asks is answered in its terminal, or with dure send-keys --ignore-draft when the user asks you to,
but never a question whether to trust a folder: only the person answers that.
When nobody can answer, the user chooses at launch what the Run does without asking, with
--permission-override: require_approvals is refused for providers known to run commands
without asking. Otherwise it keeps the provider's usual approvals. auto_edit
approves edits in its work folder, and bypass_approvals skips approval prompts, which may turn the
provider's sandbox off too (Codex's, it does). A provider without the mode refuses the Run. A Run
without the option uses the backend's default for the provider (dure provider-defaults get). A person
can change the mode later in the app, which restarts the agent on the same conversation.
A Codex agent that asks even before ls runs where Codex can't start its sandbox, as on Ubuntu 24.04
until its AppArmor allows it: codex sandbox -- true then fails on that host too. dure run checks this
before the Run starts and says why on stderr, and in hostWarnings with --json. Fixing the host needs
the user; auto_edit alone doesn't help there.`;
