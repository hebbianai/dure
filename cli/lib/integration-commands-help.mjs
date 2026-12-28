// The `dure integration` commands, in the command-help.mjs shape (#2100).

import { dureCommandLine } from "./dure-command-line.mjs";

// The app's settings page runs these commands only when they match its own
// copies verbatim (src/lib/agents/agentEnvironment.ts), so never reword them.
export function integrationCommand(action, provider, backend) {
  return dureCommandLine(["integration", action, "--global", ...(provider ? ["--provider", provider] : []),
    ...(["refresh", "status"].includes(action) ? [] : ["--approve-global-config"]),
    ...(backend ? ["--remote", "--backend", backend] : [])]);
}

/** The `dure integration` subcommands. */
export const INTEGRATION_COMMANDS = Object.freeze({
  command: "dure integration",
  title: "dure integration — install, inspect, update or remove the shared orchestration client",
  rows: [
    {
      name: "install",
      usage: [
        "dure integration install [--global --approve-global-config]",
        "                         [--provider codex|claude] [--remote --backend ID] [--json]",
      ],
      summary: ["Install the shared orchestration client and skill for supported providers"],
    },
    {
      name: "status",
      usage: ["dure integration status [--global] [--provider codex|claude] [--remote --backend ID] [--json]"],
      summary: ["Inspect the installed orchestration integration state and capabilities"],
    },
    {
      name: "update",
      usage: [
        "dure integration update [--global --approve-global-config]",
        "                        [--provider codex|claude] [--remote --backend ID] [--json]",
      ],
      summary: ["Update an existing orchestration integration to this CLI's build"],
    },
    {
      name: "refresh",
      usage: ["dure integration refresh [--global --approve-global-config] [--provider codex|claude] [--json]"],
      summary: ["Refresh local approved orchestration integration files in place"],
    },
    {
      name: "uninstall",
      usage: [
        "dure integration uninstall [--global --approve-global-config]",
        "                           [--provider codex|claude] [--remote --backend ID] [--json]",
      ],
      summary: ["Remove the recorded orchestration integration and its receipt"],
    },
    {
      name: "launch",
      usage: ["dure integration launch --provider antigravity|cursor"],
      summary: ["Start a provider with Dure's recorded integration settings"],
    },
  ],
  notes: [
    {
      about: ["install", "status", "update", "refresh", "uninstall"],
      text: "Identifies the current agent automatically; use --agent <name> outside a pane.\n--backend requires --remote; remote integration derives its own install and transport references.",
    },
    {
      about: ["refresh"],
      text: "Approved integration refresh is local-only and cannot be combined with --remote.",
    },
  ],
});
