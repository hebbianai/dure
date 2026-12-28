// The `dure client` commands, one table per domain in the command-help.mjs
// shape (`dure client host` is in app-ssh-hosts.mjs) under the `dure client`
// group, and the `dure --help` lines for them. Each domain's help ends with
// the notes about every client command.

import { CLIENT_HOST_COMMANDS } from "./app-ssh-hosts.mjs";
import { CLIENT_PROJECT_BACKEND_HELP } from "./client-project-backend.mjs";
import { CLIENT_WORK_COMMANDS } from "./client-work.mjs";
import { formatCommandRows, groupRow, rowsNamed } from "./command-help.mjs";

/** What every client command does: one request to the running app. */
const CLIENT_NOTE = Object.freeze({
  text: `Commands call the connected app's existing presentation transactions.
Client presentation uses the connected app, independently of DURE_BACKEND_PROFILE.
Without a connected app, the result is client_unavailable.`,
});

/** The `dure client space` commands. */
const CLIENT_SPACE_COMMANDS = Object.freeze({
  command: "dure client space",
  title: "dure client space — create a Space, or select one in its window",
  rows: [
    {
      name: "create",
      usage: ["dure client space create [--name NAME] [--select] [--json]"],
      summary: ["Create a Space in the background; --select selects it"],
    },
    {
      name: "show",
      usage: ["dure client space show <space-id> [--json]"],
      summary: ["Select the exact Space in its owning window"],
    },
  ],
  notes: [
    {
      about: ["create"],
      text: `Space create adds a Space in the background; --select also selects it. Omit --name for the app's default name.
It returns space.spaceId; background creation needs no mounted panes. Inspect client observe before retrying an uncertain creation.`,
    },
    {
      about: ["show"],
      text: `Space show selects that exact Space in its owning Dure window without creating panes or devices.
Discover IDs with client observe. This changes the selected Space, not OS foreground focus.`,
    },
    CLIENT_NOTE,
  ],
});

/** The `dure client unopened` commands. */
const CLIENT_UNOPENED_COMMANDS = Object.freeze({
  command: "dure client unopened",
  title: "dure client unopened — hide an Agent from the Unopened list, or show it there again",
  rows: [
    {
      name: "get",
      usage: ["dure client unopened get <agent-id> [--json]"],
      summary: ["Read whether that Agent is hidden from the Unopened list, and its episode"],
    },
    {
      name: "hide",
      usage: ["dure client unopened hide <agent-id> --expected-episode N [--json]"],
      summary: ["Hide that Agent from the Unopened list"],
    },
    {
      name: "restore",
      usage: ["dure client unopened restore <agent-id> --expected-episode N [--json]"],
      summary: ["Show that Agent in the Unopened list again"],
    },
  ],
  notes: [
    {
      text: `Unopened visibility changes only Hide from list, never sessions or worktrees.
Use the exact registered agent ID and the episode returned by get; newer activity resurfaces it.
After an uncertain response, get its current visibility before requesting another change.`,
    },
    CLIENT_NOTE,
  ],
});

/** The `dure client project` commands. */
const CLIENT_PROJECT_COMMANDS = Object.freeze({
  command: "dure client project",
  title: "dure client project — add a project to the Dure app, on this computer or an SSH host",
  rows: [
    {
      name: "add",
      usage: [
        "dure client project add [PATH] [--space ID_OR_NAME | --space-id ID]",
        "                        [--host local|SSH_HOST] [--register-backend] [--json]",
      ],
      summary: ["Add an app project, on that host with --host; creates no pane or worktree"],
    },
  ],
  notes: [
    {
      about: ["add"],
      text: `Project add registers a shared app location; Space is request context, not ownership.
It creates no pane/session/worktree. Local PATH defaults to CLI cwd; SSH PATH is required.
The folder is inspected and its repository identified as in the app. In a local project
added only from the command line, Codex ignores the repository's own .codex settings until
someone adds the folder in the app (Open local folder), even though it is listed already.`,
    },
    { about: ["add"], text: CLIENT_PROJECT_BACKEND_HELP },
    CLIENT_NOTE,
  ],
});

/** The `dure client pane` commands. */
const CLIENT_PANE_COMMANDS = Object.freeze({
  command: "dure client pane",
  title: "dure client pane — open, create, split, close, move and act on panes in the running app",
  rows: [
    {
      name: "open",
      usage: ["dure client pane open mobile (--space ID_OR_NAME | --space-id ID) [--json]"],
      summary: ["Open the mobile simulator pane in that Space, or reuse the one there"],
    },
    {
      name: "open",
      usage: ["dure client pane open file PATH [--space ID_OR_NAME | --space-id ID] [--json]"],
      summary: ["Open a local document with the GUI file viewer"],
    },
    {
      name: "open",
      usage: ["dure client pane open file PATH --window [--json]"],
      summary: ["Present a local image, video, document or report in one large window in front"],
    },
    {
      name: "create",
      usage: [
        "dure client pane create [--space ID_OR_NAME | --space-id ID]",
        "                        [--cwd PATH] [--host local|SSH_HOST] [--json]",
      ],
      summary: ["Open a terminal pane in a Space, on this computer or an app SSH host"],
    },
    {
      name: "split",
      usage: [
        "dure client pane split <reference-session-id> [--reference-panel-id ID]",
        "                       [--direction below|right] [--cwd PATH] [--json]",
      ],
      summary: ["Open a terminal pane beside the one showing that session"],
    },
    {
      name: "close",
      usage: ["dure client pane close <panel-id> --space-id ID --yes [--json]"],
      summary: ["Close that pane through the app's close transaction"],
    },
    {
      name: "close",
      usage: ["dure client pane close --space-id ID --exited [--yes] [--json]"],
      summary: ["List a Space's panes whose session exited; --yes closes them"],
    },
    {
      name: "move",
      usage: ["dure client pane move <panel-id> --from-space-id SOURCE --space-id TARGET [--json]"],
      summary: ["Move a pane to another Space without restarting its session"],
    },
    {
      name: "state",
      usage: ["dure client pane state <panel-id> [--json]"],
      summary: ["Read a pane's status and the actions it offers"],
    },
    {
      name: "act",
      usage: [
        "dure client pane act <panel-id> <action-id> [--args-json OBJECT]",
        "                    [--idempotency-key KEY] [--json]",
      ],
      summary: ["Run one of the actions pane state lists"],
    },
  ],
  notes: [
    {
      about: ["open"],
      text: `Open mobile reuses the mobile simulator pane in the explicitly selected Space.
Use its returned panelId with pane state to discover device, profile, preview and report actions.`,
    },
    {
      about: ["open"],
      text: `Open file selects the Space and uses the GUI file opener, reusing an existing document pane.
A reused pane without unsaved edits reloads the file, so open it again after changing it.
Without --space it uses the invoking pane's Space; outside a Dure pane, name the Space.
PATH is local to the CLI and connected app host; relative paths resolve from CLI cwd.
URLs, --host and --backend are not supported; no SSH file is copied or opened as local.
Markdown and HTML render in the viewer, which can switch to the source. HTML previews do not run
scripts, submit forms or follow links to other pages; relative images load from beside the file.
design/mockups/<cluster>/<Name>/<state>.html opens the mockup preview, with the app's design tokens.
Use it to show a person a page, report or image you produced: it needs no sign-in or hosted link.
The receipt confirms pane placement, not file loading; missing/unreadable files show the GUI's read error.`,
    },
    {
      about: ["open"],
      text: `Open file --window presents the file in Dure's one large presentation window instead, raised and
focused in front of the person. It takes no Space; presenting again replaces the file in the same
window, and presenting the same file again reloads it. Its header names the presenting Agent.
Use it when the person should look at an image, video, document or report now; the receipt's
window.label and window.file confirm the window and file, not file loading.
Open file needs a Dure app on this computer, with --window or without. An agent on a server has
none: link the file in the answer instead, as [/path/report.csv](/path/report.csv), and the person
opens it from Chat.`,
    },
    {
      about: ["create"],
      text: `Pane create uses the invoking pane's Space when known, otherwise the app's active Space.
Local cwd defaults to the CLI working directory; SSH cwd defaults to the remote home.
No Git worktree is created. --host selects a registered app SSH host (by ID, display name or SSH config alias), not a backend profile.
Local creation reports native attachment; SSH creation reports durable pane mount.
An uncertain response is not permission to create again; inspect the app first.
A failed local create sets error.retryable=true only after its pane and session were removed.`,
    },
    {
      about: ["state", "act"],
      text: "Use pane state/act for a pane's actions (including terminal.input).",
    },
    {
      about: ["state"],
      text: `Pane state opens the pane's Space behind what is on screen when no window has it.
For every saved pane's session liveness and idle time in a Space, without opening
anything, use dure spaces show <space-id>.`,
    },
    {
      text: "An Agent pane's ID also selects its Agent for dure read, send and wait, mounted or not.",
    },
    {
      about: ["state"],
      text: `Status detached: the pane is mounted but shows no terminal now, because it is too small (it
shows a status card), hidden behind another tab or window, or open in its large window.
That says nothing about its session; dure ls does. The listed actions need no terminal.
A Space behind another view lets go of its terminals after a while; state and act bring back
the terminal of the pane they name.
diagnostics.connection (--json) has the connection's last state, reason and time, or null.`,
    },
    {
      about: ["close"],
      text: `Pane close --exited selects the panes in that Space whose session dure spaces show
reports exited (never stale or unknown) and lists them without closing anything.
Add --yes to close each one through the same close transaction; a pane bound to
another session since the listing is refused with pane_changed. Sessions and their
history are untouched. Exit code 1 means some selected panes were not closed.`,
    },
    {
      about: ["move"],
      text: `Pane move transfers an existing pane without restarting its session or selecting another Space.
Use exact source and destination Space IDs from client observe. Repeating the same move is a no-op.`,
    },
    {
      about: ["act"],
      text: `When a managed Agent pane offers refresh, pane act uses the same conversation
recovery as the UI Refresh and Resume session controls, including closed-source recovery.
When a terminal offers reconnect, pane act retries the same session attachment without restarting its provider.
A pending result acknowledges the request; read pane state again to confirm attachment.
Inspect pane state first; reuse the same --idempotency-key after an uncertain action response.
Only an explicit error.execution=not_started refusal permits a new key after the stated recovery.
For pane_not_found, reopen the existing pane and confirm pane state first; the previous key keeps its refusal.
Use a fresh key for each new status observation; reusing a key replays the earlier observation.`,
    },
    CLIENT_NOTE,
  ],
});

/** The `dure client workspace` commands. */
const CLIENT_WORKSPACE_COMMANDS = Object.freeze({
  command: "dure client workspace",
  title: "dure client workspace — open a pane's workspace in an external app",
  rows: [
    {
      name: "open",
      usage: ["dure client workspace open <panel-id> --space-id ID [--target TARGET] [--json]"],
      summary: ["Open the exact local workspace in an external app"],
    },
  ],
  notes: [
    {
      about: ["open"],
      text: "Workspace open uses the last successful target when --target is omitted.",
    },
    CLIENT_NOTE,
  ],
});

/** `dure client`: `observe`, each domain's group, and the notes about every client command. */
export const CLIENT_COMMANDS = Object.freeze({
  command: "dure client",
  title: "dure client — act through the running Dure app: Spaces, panes, files, projects and SSH hosts",
  rows: [
    {
      name: "observe",
      usage: ["dure client observe [--json]"],
      summary: ["Discover connected-client Spaces, pane IDs and registered SSH hosts"],
    },
  ],
  notes: [CLIENT_NOTE],
  groups: {
    space: CLIENT_SPACE_COMMANDS,
    work: Object.freeze({ ...CLIENT_WORK_COMMANDS, notes: [...CLIENT_WORK_COMMANDS.notes, CLIENT_NOTE] }),
    unopened: CLIENT_UNOPENED_COMMANDS,
    project: CLIENT_PROJECT_COMMANDS,
    host: Object.freeze({ ...CLIENT_HOST_COMMANDS, notes: [...CLIENT_HOST_COMMANDS.notes, CLIENT_NOTE] }),
    pane: CLIENT_PANE_COMMANDS,
    workspace: CLIENT_WORKSPACE_COMMANDS,
  },
});

/** The `dure --help` lines for the client commands it lists outside "Set up a server". */
export const CLIENT_COMMANDS_HELP = formatCommandRows([
  ...CLIENT_COMMANDS.rows,
  ...CLIENT_SPACE_COMMANDS.rows,
  groupRow(CLIENT_PANE_COMMANDS),
  ...rowsNamed(CLIENT_PANE_COMMANDS, "open", "close"),
  ...CLIENT_WORKSPACE_COMMANDS.rows,
]);
