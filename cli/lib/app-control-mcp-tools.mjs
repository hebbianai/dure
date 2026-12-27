import { appControlDirectory, loadAppControlDescriptor } from "./app-control-location.mjs";
import {
  clientPresentationErrorReport,
  clientPresentationExitCode,
  clientPresentationRequestedCommand,
  runClientPresentationCommand,
} from "./client-presentation-command.mjs";
import { record } from "./contracts/wire-validation.mjs";

const id = { type: "string", minLength: 1, maxLength: 512 };
const operations = {
  app_space_create: {
    description: "Create and select a new Space through the connected app's existing creation transaction. Optional name defaults to the app's next Space name. Returns space.spaceId after mounting; use it for app_space_show or pane placement. Inspect app_observe before creating again after an uncertain response.",
    properties: { name: { type: "string", minLength: 1, maxLength: 256 } }, required: [],
    args: ({ name }) => ["space", "create", "--select", ...(name !== undefined ? ["--name", name] : [])],
  },
  app_space_show: {
    description: "Select one exact Space in its owning Dure window. Discover spaceId with app_observe. Changes the selected Space without OS foreground focus; creates no panes, sessions or devices. For a hidden mobile pane, show its Space, then inspect preview readiness before input.",
    properties: { spaceId: id }, required: ["spaceId"], args: ({ spaceId }) => ["space", "show", spaceId],
  },
  app_project_add: {
    description: "Register a folder in the connected app's shared project list using the GUI registration owner. Space (ID or unique name) or spaceId selects request context, not project ownership; omission uses the known invoking pane's Space or app default. Local path defaults to CLI cwd; SSH requires an explicit path and registered app hostId (ID, display name or SSH config alias). Returns the canonical persisted project; creates no pane, process or worktree. In a local project added only this way, Codex ignores the repository's own .codex settings until a person adds the folder in the app. The app registration is independent of backend projects.register and DURE_BACKEND_PROFILE; registerBackend=true additionally registers an unregistered folder on its backend (local: the local backend; SSH: the one backend profile that reaches that host) so dure run can use it, and reports backendProject.registration (created, existing, not_requested, failed).",
    properties: { path: { type: "string", maxLength: 4096 }, space: id, spaceId: id, hostId: id, registerBackend: { type: "boolean" } }, required: [],
    args: ({ path, space, spaceId, hostId, registerBackend }) => ["project", "add", ...(path !== undefined ? [path] : []),
      ...(space !== undefined ? ["--space", space] : []),
      ...(spaceId !== undefined ? ["--space-id", spaceId] : []),
      ...(hostId !== undefined ? ["--host", hostId] : []),
      ...(registerBackend === true ? ["--register-backend"] : [])],
  },
  app_observe: {
    description: "Discover Dure Spaces, windows, exact pane IDs and registered SSH hosts from the saved client projection, with its age. Follow with app_pane_state for current actions.",
    properties: {}, required: [], args: () => ["observe"], readOnly: true,
  },
  app_pane_state: {
    description: "Read one Dure pane, opening its Space behind what is on screen if no window has it: status, diagnostics, available actions, parameter choices, current settings and disabled reasons. Status detached means the pane shows no terminal now (too small, hidden or open in its large window), not that its session ended. Use exact pane IDs from app_observe.",
    properties: { paneId: id }, required: ["paneId"],
    args: ({ paneId }) => ["pane", "state", paneId], readOnly: true,
  },
  app_pane_act: {
    description: "Invoke the same handler as the pane UI. Discover the action with app_pane_state first. Declared actions return applied/unchanged/pending/refused/failed; legacy invoked does not prove success. Reuse the same idempotency key after an uncertain response. An explicit error.execution=not_started refusal allows a new key after its stated recovery and fresh pane state inspection. New status observations need fresh keys; reused keys replay earlier observations.",
    properties: {
      paneId: id, actionId: id,
      arguments: { type: "object", description: "Arguments described by this pane's actionDefinitions." },
      idempotencyKey: { type: "string", pattern: "^[A-Za-z0-9_.-]{1,128}$" },
    },
    required: ["paneId", "actionId", "idempotencyKey"],
    destructive: true,
    args: ({ paneId, actionId, arguments: input = {}, idempotencyKey }) => [
      "pane", "act", paneId, actionId, "--args-json", JSON.stringify(input), "--idempotency-key", idempotencyKey,
    ],
  },
  app_workspace_open: {
    description: "Open the exact pane workspace in an external editor using the same transaction as Dure's Open in menu.",
    properties: { paneId: id, spaceId: id, targetId: id }, required: ["paneId", "spaceId"],
    args: ({ paneId, spaceId, targetId }) => ["workspace", "open", paneId, "--space-id", spaceId, ...(targetId !== undefined ? ["--target", targetId] : [])],
  },
  app_pane_split: {
    description: "Split beside an exact session through Dure's existing pane creation transaction.",
    properties: { sessionId: id, referencePaneId: id, direction: { type: "string", enum: ["below", "right"] }, cwd: { type: "string", maxLength: 4096 } },
    required: ["sessionId"],
    args: ({ sessionId, referencePaneId, direction, cwd }) => ["pane", "split", sessionId,
      ...(referencePaneId !== undefined ? ["--reference-panel-id", referencePaneId] : []),
      ...(direction !== undefined ? ["--direction", direction] : []), ...(cwd !== undefined ? ["--cwd", cwd] : [])],
  },
  app_pane_open: {
    description: "Open or focus the mobile simulator tool in an explicit Space, preserving its selection and saved profiles. Reuses an existing mobile pane. Use the returned panelId with app_pane_state to discover device selection, preview, profile and report actions.",
    properties: { tool: { type: "string", enum: ["mobile"] }, space: id, spaceId: id }, required: ["tool"],
    args: ({ tool, space, spaceId }) => ["pane", "open", tool,
      ...(space !== undefined ? ["--space", space] : []),
      ...(spaceId !== undefined ? ["--space-id", spaceId] : [])],
  },
  app_file_present: {
    description: "Put one local file in front of the person in Dure's large presentation window, raised and focused: images, video, PDF, Markdown, HTML and text open in the app's file viewer. Use it when the person should look at something you produced (a screenshot, recording, report or document) instead of only printing its path. Presenting again replaces the file in the same window, and presenting the same file again reloads it; the window header names your Agent. path is a file on the connected app host, absolute or relative to this server's working directory; URLs and SSH files are refused. The receipt's window.label and window.file confirm the window and file, not that the file loaded. Without a Dure app on this computer, as on a server, it answers client_unavailable: link the file in your answer instead, as [/path/report.csv](/path/report.csv).",
    properties: { path: { type: "string", minLength: 1, maxLength: 4096 } }, required: ["path"],
    args: ({ path }) => ["pane", "open", "file", path, "--window"],
  },
  app_pane_create: {
    description: "Create a terminal through the connected app's existing local or registered SSH creation transaction, independently of the runtime backend profile. Choose space (ID or unique name) or spaceId (exact ID without a saved projection); omission uses the invoking pane's Space when known, otherwise the app's active Space. hostId accepts local or a registered app SSH host ID, display name or SSH config alias. No worktree is created. Local receipts prove attachment; SSH receipts prove durable mount. A failed local create sets error.retryable=true only after confirming its pane and session were removed; otherwise follow error.nextAction. An uncertain response must not be blindly retried.",
    properties: { space: id, spaceId: id, hostId: id, cwd: { type: "string", maxLength: 4096 } }, required: [],
    args: ({ space, spaceId, hostId, cwd }) => ["pane", "create",
      ...(space !== undefined ? ["--space", space] : []),
      ...(spaceId !== undefined ? ["--space-id", spaceId] : []),
      ...(hostId !== undefined ? ["--host", hostId] : []),
      ...(cwd !== undefined ? ["--cwd", cwd] : [])],
  },
  app_pane_close: {
    description: "Close one exact pane using Dure's existing close transaction. Requires explicit confirmation.",
    properties: { paneId: id, spaceId: id, confirm: { type: "boolean", const: true } }, required: ["paneId", "spaceId", "confirm"],
    args: ({ paneId, spaceId, confirm }) => ["pane", "close", paneId, "--space-id", spaceId, ...(confirm ? ["--yes"] : [])],
    destructive: true,
  },
};

export const appControlMcpTools = Object.entries(operations).map(([name, operation]) => ({
  name, description: operation.description,
  inputSchema: { type: "object", properties: operation.properties, required: operation.required, additionalProperties: false },
  annotations: { readOnlyHint: operation.readOnly === true, destructiveHint: operation.destructive === true, openWorldHint: false },
}));

function validInput(input, operation) {
  return record(input)
    && operation.required.every((key) => Object.hasOwn(input, key))
    && Object.entries(input).every(([key, value]) => {
      const schema = operation.properties[key];
      return schema && typeof value === schema.type && value !== null && !Array.isArray(value)
        && (schema.const === undefined || value === schema.const)
        && (!schema.enum || schema.enum.includes(value));
    });
}

/** Transport adaptation only: argument parsing, HTTP and receipt formatting are
 * shared with the CLI; execution and state remain in the mounted UI/domain. */
export async function callAppControlMcpTool(name, input, environment, dependencies = {}) {
  if (!Object.hasOwn(operations, name)) return undefined;
  let receipt;
  let request;
  try {
    const operation = operations[name];
    if (!validInput(input, operation)) throw Object.assign(new Error("Invalid Dure app tool arguments."), { code: "invalid_request" });
    const directory = dependencies.appControlDirectory ?? appControlDirectory(environment);
    const args = operation.args(input);
    request = clientPresentationRequestedCommand(args);
    receipt = await runClientPresentationCommand(args, {
      directory,
      environment,
      descriptor: dependencies.appControlDescriptor ?? loadAppControlDescriptor(directory),
      fetchImpl: dependencies.appControlFetch,
    });
  } catch (error) {
    receipt = clientPresentationErrorReport(error, request);
  }
  return {
    content: [{ type: "text", text: JSON.stringify(receipt) }],
    structuredContent: receipt,
    isError: Boolean(receipt.error) || clientPresentationExitCode(receipt) !== 0,
  };
}
