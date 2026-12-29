/** When a new Run is headless, what it runs on then and who answers what it
 * asks, for dure run --help. */
export const RUN_HEADLESS_HELP = `  --space ID|NAME  Open a pane in this Space. A plain Hmux pane defaults to
    its own Space. Without a verified calling pane the agent runs headlessly.
  --runtime chat|terminal  Force one interface. Panes normally follow app settings.
    Headless agents use Chat if available. A local agent the app adopts
    normally uses a terminal.
  --permission-override MODE  Only on request. See dure provider-defaults get.
    require_approvals keeps normal checks; refused for an agent that runs
    commands without asking. auto_edit permits work folder edits.
    bypass_approvals skips approvals and can disable the sandbox (as in Codex).
  --skip-permissions  Same as bypass_approvals.
  Even headless agents wait for approvals. The person answers in the app
  for Chat or in the terminal. Only they can trust a folder.`;
