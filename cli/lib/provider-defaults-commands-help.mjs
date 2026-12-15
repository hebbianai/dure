// The `dure provider-defaults` commands, which read and change what a
// backend launches each provider with, in the command-help.mjs shape.

/** The `dure provider-defaults` subcommands. */
export const PROVIDER_DEFAULTS_COMMANDS = Object.freeze({
  command: "dure provider-defaults",
  title: "dure provider-defaults — read or change provider permission defaults and launch features on the selected backend",
  rows: [
    {
      name: "get",
      usage: ["dure provider-defaults get [--backend ID] [--json]"],
      summary: ["Read each provider's saved permission default and launch features"],
    },
    {
      name: "set",
      usage: [
        "dure provider-defaults set <provider-id> require_approvals|bypass_approvals [--idempotency-key KEY] [--backend ID] [--json]",
      ],
      summary: ["Save the permission mode the provider launches with"],
    },
    {
      name: "feature",
      usage: ["dure provider-defaults feature <provider-id> <feature> on|off [--idempotency-key KEY] [--backend ID] [--json]"],
      summary: ["Turn a launch feature of the provider on or off"],
    },
  ],
});
