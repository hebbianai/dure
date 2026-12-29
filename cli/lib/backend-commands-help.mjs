// The `dure backend` commands, which run, check, install and update a backend,
// in the command-help.mjs shape.

import { APP_SSH_HOST_ID_SOURCE, providerSignInNext } from "./app-ssh-hosts.mjs";
import { BACKEND_REPLACEMENT_EFFECT, backendReplacementLimits } from "./backend-release-record.mjs";

/** The `dure backend` subcommands; `dure server` is the same group. */
export const BACKEND_COMMANDS = Object.freeze({
  command: "dure backend",
  title: "dure backend — check, recover, install and update a Dure backend, on this computer or a server",
  rows: [
    {
      name: "status",
      usage: ["dure backend status [--json] [--timeout-ms N] [--probe-budget-ms N]"],
      summary: ["Read backend/Hmux status independently of the app"],
    },
    {
      name: "health",
      usage: ["dure backend health [--json] [--timeout-ms N] [--probe-budget-ms N]"],
      summary: ["Status JSON; exit 0 ready, 1 degraded, 2 failure"],
    },
    {
      name: "reconcile",
      usage: ["dure backend reconcile [--backend ID] [--json]"],
      summary: ["Connect to a compatible owner; recover an unavailable local service"],
    },
    {
      name: "activate",
      usage: ["dure backend activate [--backend ID] [--allow-downgrade] [--json]"],
      summary: [
        "Activate this verified bundle through the managed replacement transaction;",
        "refuses to replace a newer release unless --allow-downgrade",
      ],
    },
    {
      name: "install",
      usage: ["dure backend install <ID> --host <APP_SSH_HOST_ID> [--allow-downgrade] [--json]"],
      summary: ["Install this release's backend on that Linux host and add profile ID"],
    },
    {
      name: "check",
      usage: ["dure backend check <ID> --host <APP_SSH_HOST_ID> [--allow-downgrade] [--json]"],
      summary: [
        "Say whether dure backend install would go ahead there, and the room it",
        "needs; changes nothing",
      ],
    },
    {
      name: "update",
      usage: ["dure backend update <ID> [--json]"],
      summary: ["Install this release's backend on the host profile ID reaches"],
    },
    {
      name: "repin",
      usage: ["dure backend repin <ID> [--if-updated] [--json]"],
      summary: [
        "Pin profile ID to the backend now running on its host;",
        "--if-updated only when it is the same instance, same or newer release",
      ],
    },
    {
      name: "remove",
      usage: ["dure backend remove <ID> [--stop-agents | --plan <TOKEN>] [--json]"],
      summary: [
        "Preview removal or confirm the preview with --plan.",
        "--stop-agents pauses schedules, stops and keeps the listed agents,",
        "and shows a new plan without removing the backend.",
      ],
    },
    {
      name: "remove-here",
      usage: ["dure backend remove-here --generation <GENERATION>"],
      summary: ["What `dure backend remove` runs on the server it removes a backend from"],
      unlisted: true,
    },
    {
      name: "leave-here",
      usage: ["dure backend leave-here"],
      summary: ["What Dure's uninstaller on Windows runs before the app goes"],
      unlisted: true,
    },
    {
      name: "prepare",
      usage: ["dure backend prepare [--if-present] [--json]"],
      summary: [
        "Download the Claude chat runtime now, before a Claude chat needs it;",
        "with --if-present, only if this host already has an earlier one",
      ],
    },
    {
      name: "releases",
      usage: ["dure backend releases [prune [--yes]] [--json]"],
      summary: [
        "List the Dure releases installed on this computer and why each",
        "stays; prune --yes moves approved integrations to this release, then",
        "removes the unused ones",
      ],
    },
    // A maintainer's offer of team chat for an internal trial (#1286), left
    // out of the listing and the docs on purpose.
    {
      name: "team-trial",
      usage: ["dure backend team-trial [offer|withdraw|status] [--json]"],
      summary: ["Offer team chat to this computer for an internal trial"],
      unlisted: true,
    },
    // A person decides whether to end a process, so only the message of an
    // activation that waits for it, and the app's Settings, lead here (#1995).
    {
      name: "previous",
      usage: ["dure backend previous [--json]"],
      summary: ["Show the older backend on this computer that the current one waits for"],
      unlisted: true,
    },
    {
      name: "end-previous",
      usage: ["dure backend end-previous --process TOKEN [--json]"],
      summary: ["End the process `dure backend previous` showed, and no other"],
      unlisted: true,
    },
  ],
  notes: [
    {
      about: ["activate", "install", "update"],
      text: [
        `When activate, install or update replaces a running backend, ${BACKEND_REPLACEMENT_EFFECT}.`,
        ...backendReplacementLimits(),
      ].join(" "),
    },
    { about: ["install", "check"], text: APP_SSH_HOST_ID_SOURCE },
    { about: ["install"], text: providerSignInNext() },
  ],
});
