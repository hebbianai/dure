import { clientProjectBackendGuidance, formatClientProjectBackendGuidance } from "./client-project-backend.mjs";
import {
  AppControlClientError,
  requestAppSshHost,
  publicAppControlIdentity,
  requestAppControl,
} from "./app-control-client.mjs";
import { observeApp } from "./app-observation.mjs";
import { addHostAsker, formatHostReport, hostExitCode, hostReport, parseHostCommand, requireHostCapability } from "./app-ssh-hosts.mjs";
import { CLIENT_COMMANDS } from "./client-commands-help.mjs";
import { confirmedWorkRows, formatWorkRows, parseClientWork } from "./client-work.mjs";
import { childGroup, commandGroupHelp, hasCommand, unknownCommand } from "./command-help.mjs";
import { waitForHostKey } from "./app-ssh-host-key-wait.mjs";
import {
  boundedIdentity, boundedPath, ClientPresentationCommandError, containsControlCharacter,
  humanReceiptIdentity, invalidRequest, MAX_ID_CHARACTERS, readCommandTail,
} from "./client-command-tail.mjs";
import { join, resolve } from "node:path";
import { loadSessionClientProjection } from "./client-registry.mjs";
import { resolveClientSpaceTarget } from "./space-selection.mjs";
import { resolveAppSshHostId } from "./ssh-host-selection.mjs";
import { localFilePanePath } from "./contracts/local-file-pane.mjs";
import {
  closeSelectedPanes,
  formatPaneCloseSelection,
  PANE_CLOSE_SELECTION_FLAGS,
  paneCloseRequest,
  paneCloseSelectionExitCode,
} from "./client-pane-close-selection.mjs";

const PANE_API_VERSION = "dure.client-pane/v1";
const PRESENTATION_API_VERSION = "dure.client-presentation/v1";
const MAX_SPACE_NAME_CHARACTERS = 256;
export function clientSpaceIdentityPayload({ spaceId, desktopId }) {
  const canonical = typeof spaceId === "string" ? spaceId.trim() : "";
  const legacy = typeof desktopId === "string" ? desktopId.trim() : "";
  if (canonical && legacy && canonical !== legacy) {
    throw new ClientPresentationCommandError(
      "client_space_identity_conflict",
      "--space-id and the deprecated --desktop-id must refer to the same Space.",
    );
  }
  const selected = canonical || legacy;
  if (!selected) return {};
  const identity = boundedIdentity(selected, "Space ID");
  return { spaceId: identity, desktopId: identity };
}

/** The command `args` name, by the `dure client` tables, or null. */
export function clientPresentationRequestedCommand(args) {
  if (!Array.isArray(args)) return null;
  if (args[0] === "observe") return { domain: "app", action: "observe" };
  const group = childGroup(CLIENT_COMMANDS, args[0]);
  return group && hasCommand(group, args[1]) ? { domain: args[0], action: args[1] } : null;
}

export function clientPresentationJsonRequested(args) {
  return Array.isArray(args) && args.includes("--json");
}

function parseUnopenedCommand(action, tail) {
  const { target, options } = readCommandTail(tail, {
    values: new Map(action === "get" ? [] : [["--expected-episode", "expectedEpisode"]]),
    flags: new Map([["--json", "json"]]),
    optionLabel: "client unopened",
  });
  const expectedEpisode = Number(options.expectedEpisode);
  if (action !== "get" && (!/^\d+$/.test(options.expectedEpisode ?? "") || !Number.isSafeInteger(expectedEpisode))) {
    throw invalidRequest("--expected-episode requires the non-negative integer returned by unopened get.");
  }
  return {
    domain: "unopened", action, path: "/agents/unopened/visibility",
    body: { schemaVersion: 1, operation: action, agentId: boundedIdentity(target, "agent ID"),
      ...(action === "get" ? {} : { expectedEpisode }) },
  };
}

function parsePaneStateCommand(tail) {
  const { target } = readCommandTail(tail, {
    values: new Map(),
    flags: new Map([["--json", "json"]]),
    optionLabel: "client pane",
  });
  return {
    domain: "pane",
    action: "state",
    path: "/pane/state",
    body: { targetPanelId: boundedIdentity(target, "pane ID") },
  };
}

function locationSelection(options) {
  if (options.space !== undefined && options.spaceId !== undefined) {
    throw invalidRequest("Choose --space or --space-id, not both.");
  }
  const hostId = options.hostId === undefined ? "local" : boundedIdentity(options.hostId, "Host ID");
  return {
    ...(options.space !== undefined ? { spaceSelector: boundedIdentity(options.space, "Space") } : {}),
    body: {
      hostId,
      ...(options.spaceId !== undefined ? { spaceId: boundedIdentity(options.spaceId, "Space ID") } : {}),
    },
  };
}

/** An agent on a server has no app beside it. The app that shows its
 * conversation opens the files it links. */
const SHOW_FILE_ADVICE = Object.freeze({
  client_unavailable:
    "This shows a file only through a Dure app on the same computer. If the person reads you from another computer, " +
    "as with an agent on a server, link the file in your answer instead, with its absolute path as the text too: " +
    "[/path/report.csv](/path/report.csv). In Chat, a click opens it in the app's file viewer, read from this computer.",
});

/** For a page on the web there is another command; `pane open` says so. */
const WEBSITE_ADVICE = "For a website: dure browser open-url URL.";

function parsePaneOpenCommand(tail) {
  const elsewhere = tail.find((word) => /^--(backend|host)(=|$)/.test(word))?.split("=")[0];
  if (elsewhere) {
    throw invalidRequest(`pane open takes no ${elsewhere}: it shows what is on this computer.` +
      (tail.includes("file")
        ? " An agent that runs on the other computer links the file in its answer, as [/path/report.csv](/path/report.csv)."
        : ""));
  }
  const { options, target, targets } = readCommandTail(tail, {
    values: new Map([["--space", "space"], ["--space-id", "spaceId"]]),
    flags: new Map([["--json", "json"], ["--window", "window"]]), optionLabel: "client pane open", maxTargets: 2,
  });
  if (target !== "mobile" && target !== "file") throw invalidRequest(`pane open takes mobile or file PATH. ${WEBSITE_ADVICE}`);
  if (target === "mobile" && targets.length !== 1) throw invalidRequest("open mobile takes no PATH.");
  if (target === "file" && !targets[1]?.trim()) throw invalidRequest("pane open file needs a PATH.");
  if (target === "file" && /^https?:\/\//i.test(targets[1])) {
    throw invalidRequest(`pane open file takes a file on this computer, not a URL. ${WEBSITE_ADVICE}`);
  }
  const path = target === "file" ? localFilePanePath(targets[1]) : undefined;
  if (target === "mobile" && options.space === undefined && options.spaceId === undefined) throw invalidRequest("pane open mobile requires --space or --space-id.");
  if (options.window && target !== "file") throw invalidRequest("--window presents a file: use pane open file PATH --window.");
  if (options.window && (options.space !== undefined || options.spaceId !== undefined)) {
    throw invalidRequest("--window presents the file in its own window; it takes no --space or --space-id.");
  }
  const selection = locationSelection(options);
  return { domain: "pane", action: "open", path: "/pane/open", ...selection,
    body: { tool: target, ...(path === undefined ? {} : { path }), ...(selection.body.spaceId ? { spaceId: selection.body.spaceId } : {}),
      ...(options.window ? { placement: "window" } : {}) },
    ...(target === "file" ? { advice: SHOW_FILE_ADVICE } : {}) };
}

function presenterSessionId(environment) {
  const sessionId = environment?.HMUX_SESSION_ID?.trim();
  return sessionId && sessionId.length <= MAX_ID_CHARACTERS && !containsControlCharacter(sessionId) ? sessionId : undefined;
}

function parsePaneCreateCommand(tail) {
  const { options } = readCommandTail(tail, {
    values: new Map([["--space", "space"], ["--space-id", "spaceId"], ["--cwd", "cwd"], ["--host", "hostId"]]),
    flags: new Map([["--json", "json"]]), optionLabel: "client pane create", maxTargets: 0,
  });
  const selection = locationSelection(options);
  return {
    domain: "pane", action: "create", path: "/hmux/create", ...selection,
    body: { ...selection.body, ...(options.cwd !== undefined ? { cwd: boundedPath(options.cwd) } : {}) },
  };
}

function parseProjectAddCommand(tail) {
  const { options, target } = readCommandTail(tail, {
    values: new Map([["--space", "space"], ["--space-id", "spaceId"], ["--host", "hostId"]]),
    flags: new Map([["--json", "json"], ["--register-backend", "registerBackend"]]), optionLabel: "client project add",
  });
  const selection = locationSelection(options);
  if (selection.body.hostId !== "local" && target === undefined) {
    throw invalidRequest("An explicit PATH is required for an SSH project; local cwd is not a remote directory.");
  }
  // The backend registration is the CLI's follow-up step, not part of the
  // app transaction: it stays out of `body` so the app request is unchanged.
  return {
    domain: "project", action: "add", path: "/project/add", ...selection,
    registerBackend: options.registerBackend === true,
    body: { ...selection.body, ...(target !== undefined ? { path: boundedPath(target) } : {}) },
  };
}

function parsePaneActCommand(tail) {
  const { targets, options } = readCommandTail(tail, {
    values: new Map([["--args-json", "arguments"], ["--idempotency-key", "idempotencyKey"]]),
    flags: new Map([["--json", "json"]]),
    optionLabel: "client pane",
    maxTargets: 2,
  });
  let argumentsValue;
  if (options.arguments !== undefined) {
    try { argumentsValue = JSON.parse(options.arguments); }
    catch { throw invalidRequest("--args-json must contain a JSON object."); }
    if (!argumentsValue || typeof argumentsValue !== "object" || Array.isArray(argumentsValue)) {
      throw invalidRequest("--args-json must contain a JSON object.");
    }
  }
  if (options.idempotencyKey !== undefined && !/^[A-Za-z0-9_.-]{1,128}$/.test(options.idempotencyKey)) {
    throw invalidRequest("--idempotency-key must be 1..128 ASCII letters, numbers, dots, underscores or hyphens.");
  }
  return {
    domain: "pane",
    action: "act",
    path: "/pane/act",
    body: {
      targetPanelId: boundedIdentity(targets[0], "pane ID"),
      actionId: boundedIdentity(targets[1], "action ID"),
      ...(argumentsValue !== undefined ? { arguments: argumentsValue } : {}),
      ...(options.idempotencyKey !== undefined ? { idempotencyKey: options.idempotencyKey } : {}),
    },
  };
}

function parsePaneCommand(action, tail) {
  const values =
    action === "split"
      ? new Map([
          ["--reference-panel-id", "referencePanelId"],
          ["--direction", "direction"],
          ["--cwd", "cwd"],
        ])
      : new Map([
          ["--space-id", "spaceId"],
          ["--desktop-id", "desktopId"],
        ]);
  const flags =
    action === "split"
      ? new Map([["--json", "json"]])
      : new Map([
          ["--json", "json"],
          ["--yes", "yes"],
          ["-y", "yes"],
          ...PANE_CLOSE_SELECTION_FLAGS,
        ]);
  if (action === "close" && tail.includes("--space")) {
    throw invalidRequest("pane close takes the Space's ID, not its name: --space-id ID. dure client observe shows it.");
  }
  const { options, target } = readCommandTail(tail, {
    values,
    flags,
    optionLabel: "client pane",
  });
  if (action === "split") {
    const direction = options.direction || "below";
    if (direction !== "below" && direction !== "right") {
      throw invalidRequest("--direction must be below or right.");
    }
    const body = {
      referenceSessionId: boundedIdentity(target, "reference Session ID"),
      direction,
    };
    if (options.referencePanelId !== undefined) {
      body.referencePanelId = boundedIdentity(
        options.referencePanelId,
        "reference pane ID",
      );
    }
    if (options.cwd !== undefined) body.cwd = boundedPath(options.cwd);
    return { domain: "pane", action, path: "/pane/create", body };
  }

  const selections = PANE_CLOSE_SELECTION_FLAGS.filter(([, selection]) => options[selection]);
  if (selections.length > 0) return parsePaneCloseSelection(selections, target, options);
  if (!options.yes) {
    throw new ClientPresentationCommandError(
      "confirmation_required",
      "client pane close is destructive. Specify --yes to execute it.",
    );
  }
  const spaceIdentity = clientSpaceIdentityPayload(options);
  if (!spaceIdentity.spaceId) {
    throw invalidRequest("client pane close requires --space-id.");
  }
  return {
    domain: "pane",
    action,
    ...paneCloseRequest({ panelId: boundedIdentity(target, "pane ID"), spaceIdentity }),
  };
}

/** A selection previews by default; --yes closes what it selected. */
function parsePaneCloseSelection(selections, target, options) {
  const flags = selections.map(([flag]) => flag);
  if (selections.length > 1) {
    throw invalidRequest(`client pane close takes one selection, not ${flags.join(" and ")}.`);
  }
  if (target !== undefined) {
    throw invalidRequest(`client pane close ${flags[0]} selects its panes; omit the pane ID.`);
  }
  const spaceIdentity = clientSpaceIdentityPayload(options);
  if (!spaceIdentity.spaceId) {
    throw invalidRequest(`client pane close ${flags[0]} requires --space-id.`);
  }
  return {
    domain: "pane",
    action: "close",
    selection: selections[0][1],
    spaceIdentity,
    confirm: options.yes === true,
  };
}

function parseWorkspaceCommand(action, tail) {
  const { options, target } = readCommandTail(tail, {
    values: new Map([
      ["--space-id", "spaceId"],
      ["--desktop-id", "desktopId"],
      ["--target", "targetId"],
    ]),
    flags: new Map([["--json", "json"]]),
    optionLabel: "client workspace",
  });
  const spaceIdentity = clientSpaceIdentityPayload(options);
  if (!spaceIdentity.spaceId) {
    throw invalidRequest("client workspace open requires --space-id.");
  }
  const body = {
    panelId: boundedIdentity(target, "pane ID"),
    ...spaceIdentity,
  };
  if (options.targetId !== undefined) {
    body.targetId = boundedIdentity(options.targetId, "external target ID");
  }
  return {
    domain: "workspace",
    action,
    path: "/workspace/open-external",
    body,
  };
}

export function parseClientPresentationCommand(args) {
  const tokens = Array.isArray(args) ? args : [];
  const [domain, action, ...tail] = tokens;
  const help = commandGroupHelp(CLIENT_COMMANDS, tokens);
  if (help !== undefined) return { help: true, text: help };
  // Only what the tables list runs; a listed command nothing below runs is refused too.
  const group = childGroup(CLIENT_COMMANDS, domain);
  const unknown = () => invalidRequest(group ? unknownCommand(group, action) : unknownCommand(CLIENT_COMMANDS, domain));
  if (group ? !hasCommand(group, action) : !hasCommand(CLIENT_COMMANDS, domain)) throw unknown();
  if (domain === "observe") {
    readCommandTail(tokens.slice(1), { values: new Map(), flags: new Map([["--json", "json"]]), optionLabel: "client observe", maxTargets: 0 });
    return { help: false, domain: "app", action: "observe" };
  }
  if (domain === "host") return { help: false, ...parseHostCommand(action, tail) };
  if (domain === "work") return parseClientWork(action, tail);
  if (domain === "space" && action === "create") {
    const { options } = readCommandTail(tail, {
      values: new Map([["--name", "name"]]), flags: new Map([["--json", "json"], ["--select", "select"]]),
      optionLabel: "client space create", maxTargets: 0,
    });
    return { help: false, domain, action, path: "/space/create",
      body: { select: options.select === true, ...(options.name === undefined ? {} : { name: boundedIdentity(options.name, "Space name", MAX_SPACE_NAME_CHARACTERS) }) } };
  }
  if (domain === "space" && action === "show") {
    const { target } = readCommandTail(tail, { values: new Map(), flags: new Map([["--json", "json"]]), optionLabel: "client space show" });
    return { help: false, domain, action, path: "/space/activate", body: { spaceId: boundedIdentity(target, "Space ID") } };
  }
  if (domain === "unopened") {
    return { help: false, ...parseUnopenedCommand(action, tail) };
  }
  if (domain === "pane" && (action === "split" || action === "close")) {
    return { help: false, ...parsePaneCommand(action, tail) };
  }
  if (domain === "pane" && action === "move") {
    if (tail.includes("--space")) {
      throw invalidRequest("pane move takes the Spaces' IDs, not their names: --from-space-id ID --space-id ID. dure client observe shows them.");
    }
    const { target, options } = readCommandTail(tail, {
      values: new Map([["--from-space-id", "fromSpaceId"], ["--space-id", "spaceId"]]),
      flags: new Map([["--json", "json"]]), optionLabel: "client pane move",
    });
    return { help: false, domain, action, path: "/pane/move", body: {
      targetPanelId: boundedIdentity(target, "pane ID"),
      fromSpaceId: boundedIdentity(options.fromSpaceId, "source Space ID (--from-space-id)"),
      spaceId: boundedIdentity(options.spaceId, "destination Space ID (--space-id)"),
    } };
  }
  if (domain === "project" && action === "add") {
    return { help: false, ...parseProjectAddCommand(tail) };
  }
  if (domain === "pane" && action === "open") {
    return { help: false, ...parsePaneOpenCommand(tail) };
  }
  if (domain === "pane" && action === "create") {
    return { help: false, ...parsePaneCreateCommand(tail) };
  }
  if (domain === "pane" && action === "state") {
    return { help: false, ...parsePaneStateCommand(tail) };
  }
  if (domain === "pane" && action === "act") {
    return { help: false, ...parsePaneActCommand(tail) };
  }
  if (domain === "workspace" && action === "open") {
    return { help: false, ...parseWorkspaceCommand(action, tail) };
  }
  throw unknown();
}

function clientIdentity(descriptor) {
  return {
    channel: null, generation: null, buildId: null,
    ...publicAppControlIdentity(descriptor),
  };
}

function responseMember(payload, command) {
  if (command.domain === "work") return confirmedWorkRows(payload.work, command);
  if (command.domain === "space") return payload.space;
  if (command.domain === "unopened") return payload.visibility;
  if (command.domain === "project") return payload.registration;
  if (command.domain === "host") return command.action === "add" ? payload.registration : payload;
  if (command.domain === "workspace") return payload.workspace;
  if (command.body?.placement === "window") return payload.window;
  return command.action === "close" ? payload.closed : payload.pane;
}

export async function runClientPresentationCommand(
  args,
  { descriptor, directory, environment = process.env, fetchImpl, collectSpace } = {},
) {
  const command = parseClientPresentationCommand(args);
  if (command.help) return command;
  if (command.action === "observe") return observeApp({ directory, descriptor, fetchImpl });
  if (command.selection) {
    const report = await closeSelectedPanes({ ...command, descriptor, collectSpace, fetchImpl });
    return { ...report, client: clientIdentity(descriptor) };
  }
  if (descriptor && command.domain === "pane" && command.action === "move"
    && !descriptor.capabilities?.includes("pane.move_v1")) {
    throw new AppControlClientError("client_capability_missing", "Update the running Dure app; pane.move_v1 is required.");
  }
  if (descriptor && command.domain === "space" && command.action === "create" && !command.body.select
    && !descriptor.capabilities?.includes("space.create_background_v1")) {
    throw new AppControlClientError("client_capability_missing", "Update the running Dure app for background Space creation, or pass --select to select the new Space.");
  }
  if (command.domain === "host") requireHostCapability(command, descriptor);
  if (command.domain === "work" && descriptor && !descriptor.capabilities?.includes("work.list_v1")) {
    throw new AppControlClientError("client_capability_missing", "Update the running Dure app to manage Work conversations.");
  }
  let loadedRegistry;
  const clientRegistry = () => {
    if (loadedRegistry === undefined) {
      loadedRegistry = directory
        ? loadSessionClientProjection({ registryPath: join(directory, "agents.json") })
        : undefined;
    }
    return loadedRegistry;
  };
  if (command.body?.hostId !== undefined) {
    command.body.hostId = resolveAppSshHostId(command.body.hostId, {
      registry: clientRegistry(),
      allowLocal: command.domain !== "host",
    });
  }
  if (command.domain === "host") addHostAsker(command, descriptor, presenterSessionId(environment));
  if (command.wait) {
    const request = ({ body, timeoutMs }) => requestAppControl({ descriptor, path: command.path, body, timeoutMs, fetchImpl, advice: command.advice });
    const hostName = clientRegistry()?.sshHosts?.find((host) => host.id === command.body.hostId)?.name;
    return { schemaVersion: 1, apiVersion: PRESENTATION_API_VERSION, ...(await waitForHostKey(command, { request, hostName })), client: clientIdentity(descriptor) };
  }
  if (command.domain === "host" && command.body.keyPath !== undefined
    && !command.body.keyPath.startsWith("~/")) {
    command.body.keyPath = resolve(command.body.keyPath);
  }
  if (descriptor && command.domain === "unopened"
    && !(Array.isArray(descriptor.capabilities) && descriptor.capabilities.includes("unopened_agents.visibility_v1"))) {
    throw new AppControlClientError("client_capability_missing", "Update the running Dure app; unopened_agents.visibility_v1 is required.");
  }
  if (command.body?.placement === "window") {
    if (descriptor && !(Array.isArray(descriptor.capabilities) && descriptor.capabilities.includes("file_window.present_v1"))) {
      throw new AppControlClientError("client_capability_missing", "Update the running Dure app; file_window.present_v1 is required.");
    }
    command.body.path = localFilePanePath(resolve(command.body.path), { absolute: true });
    // Names the presenting Agent in the window header; not an authenticated identity.
    const sessionId = presenterSessionId(environment);
    if (sessionId) command.body.presenterSessionId = sessionId;
  } else if ((command.domain === "pane" && (command.action === "create" || command.action === "open")) || command.domain === "project") {
    const capability = command.domain === "project" ? "project_registration.add_v1" : command.action === "open" ? (command.body.tool === "file" ? "file_pane.open_v1" : "mobile_pane.open_v1") : "terminal_pane.create_v1";
    if (descriptor && !(Array.isArray(descriptor.capabilities) && descriptor.capabilities.includes(capability))) {
      throw new AppControlClientError("client_capability_missing", `Update the running Dure app; ${capability} is required.`);
    }
    if (command.body.spaceId === undefined && descriptor) {
      const target = resolveClientSpaceTarget({
        spaceSelector: command.spaceSelector, environment,
        registry: clientRegistry(),
      });
      if (target.state === "requested") command.body.spaceId = target.spaceId;
    }
    if (command.body.hostId === "local") {
      const field = command.domain === "project" ? "path" : "cwd";
      command.body[field] = resolve(command.body[field] ?? process.cwd());
    }
    if (command.body.tool === "file") {
      if (descriptor && command.body.spaceId === undefined) {
        throw invalidRequest("pane open file requires --space or --space-id when the invoking pane's Space is unknown.");
      }
      command.body.path = localFilePanePath(resolve(command.body.path), { absolute: true });
    }
  }
  if (descriptor && command.action === "act" && (command.body.arguments !== undefined || command.body.idempotencyKey !== undefined)
    && !(Array.isArray(descriptor?.capabilities) && descriptor.capabilities.includes("pane_actions.arguments_results_v1"))) {
    throw new AppControlClientError("client_capability_missing", "Update the running Dure app before using parameterized or replayable pane actions.");
  }
  const payload = await requestAppControl({
    descriptor,
    path: command.path,
    body: command.body,
    fetchImpl,
    advice: command.advice,
  });
  const member = responseMember(payload, command);
  if (command.domain === "work") {
    return { schemaVersion: 1, apiVersion: PRESENTATION_API_VERSION, kind: `dure.client_work.${command.action}`,
      action: command.action, client: clientIdentity(descriptor), work: member };
  }
  if (!member || typeof member !== "object" || Array.isArray(member)) {
    throw new AppControlClientError(
      "client_response_invalid",
      "Dure client presentation receipt is invalid.",
    );
  }
  if (command.body.placement === "window") {
    if (!humanReceiptIdentity(member.label) || typeof member.reused !== "boolean"
      || member.file?.source !== "local" || member.file?.path !== command.body.path
      || member.file?.hostId !== undefined || member.file?.sessionId !== undefined
      || (member.presenter !== undefined && !humanReceiptIdentity(member.presenter?.name))) {
      throw new AppControlClientError("client_response_invalid", "File presentation was not confirmed; inspect the app before presenting again.");
    }
    return {
      schemaVersion: 1, apiVersion: PANE_API_VERSION, kind: "dure.client_pane.open",
      action: command.action, client: clientIdentity(descriptor), window: member,
    };
  }
  if (command.body.tool === "file" && (!humanReceiptIdentity(member.panelId)
    || member.spaceId !== command.body.spaceId || member.mounted !== true
    || !["fileviewer", "mockup"].includes(member.component) || typeof member.reused !== "boolean"
    || member.file?.source !== "local" || member.file?.path !== command.body.path
    || member.file?.hostId !== undefined || member.file?.sessionId !== undefined)) {
    throw new AppControlClientError("client_response_invalid", "File pane placement was not confirmed; inspect client observe before retrying.");
  }
  if (command.domain === "pane" && command.action === "move"
    && (member.panelId !== command.body.targetPanelId || member.fromSpaceId !== command.body.fromSpaceId
      || member.spaceId !== command.body.spaceId || typeof member.moved !== "boolean")) {
    throw new AppControlClientError("client_response_invalid", "Pane move was not confirmed; inspect client observe before another move.");
  }
  if (command.domain === "unopened") {
    if (member.schemaVersion !== 1 || member.agentId !== command.body.agentId
      || !["unopened", "placed", "hidden_pane"].includes(member.placement)
      || !Number.isSafeInteger(member.episode) || member.episode < 0
      || typeof member.hidden !== "boolean" || typeof member.changed !== "boolean" || member.persisted !== true) {
      throw new AppControlClientError("client_response_invalid", "Dure unopened visibility receipt is invalid; inspect the app before another change.");
    }
    return {
      schemaVersion: 1, apiVersion: PRESENTATION_API_VERSION,
      kind: "dure.client_unopened.visibility", action: command.action,
      client: clientIdentity(descriptor), visibility: member,
    };
  }
  if (command.domain === "space") {
    if (command.action === "create") {
      const spaceId = humanReceiptIdentity(member.spaceId);
      const name = humanReceiptIdentity(member.name);
      if (!spaceId || spaceId !== spaceId.trim() || !name || name !== name.trim()
        || name.length > MAX_SPACE_NAME_CHARACTERS || (command.body.select ? member.mounted !== true : typeof member.mounted !== "boolean")
        || (member.desktopId !== undefined && member.desktopId !== spaceId)
        || (command.body.name !== undefined && name !== command.body.name)) {
        throw new AppControlClientError("client_response_invalid", "Space creation was not confirmed; inspect client observe before creating again.");
      }
    } else if (member.spaceId !== command.body.spaceId || member.active !== true) {
      throw new AppControlClientError("client_response_invalid", "The requested Space was not confirmed active; inspect client observe.");
    }
    return { schemaVersion: 1, apiVersion: PRESENTATION_API_VERSION, kind: `dure.client_space.${command.action}`,
      action: command.action, client: clientIdentity(descriptor), space: member };
  }
  if (command.domain === "project") {
    return {
      schemaVersion: 1, apiVersion: PRESENTATION_API_VERSION,
      kind: "dure.client_project.add", action: command.action,
      client: clientIdentity(descriptor), registration: member,
      backendProject: await clientProjectBackendGuidance(member, {
        environment, registerBackend: command.registerBackend === true,
        lookupHost: async (hostId) => (await requestAppSshHost(hostId, { descriptor, fetchImpl })).host,
      }),
    };
  }
  if (command.domain === "host") {
    return { schemaVersion: 1, apiVersion: PRESENTATION_API_VERSION, ...hostReport(command, member), client: clientIdentity(descriptor) };
  }
  if (command.domain === "workspace") {
    return {
      schemaVersion: 1,
      apiVersion: PRESENTATION_API_VERSION,
      kind: "dure.client_workspace.open",
      action: command.action,
      client: clientIdentity(descriptor),
      workspace: member,
    };
  }
  return {
    schemaVersion: 1,
    apiVersion: PANE_API_VERSION,
    kind: `dure.client_pane.${command.action}`,
    action: command.action,
    client: clientIdentity(descriptor),
    pane: member,
  };
}

export function clientPresentationErrorReport(error, request = null) {
  const workspace = request?.domain === "workspace";
  const app = request?.domain === "app";
  const project = request?.domain === "project";
  const host = request?.domain === "host";
  const unopened = request?.domain === "unopened";
  const work = request?.domain === "work";
  const space = request?.domain === "space";
  return {
    schemaVersion: 1,
    apiVersion: workspace || app || project || host || unopened || space || work ? PRESENTATION_API_VERSION : PANE_API_VERSION,
    kind: work ? "dure.client_work.error" : space ? "dure.client_space.error" : host ? "dure.client_host.error" : unopened ? "dure.client_unopened.error" : project ? "dure.client_project.error" : app ? "dure.client_observation.error" : workspace ? "dure.client_workspace.error" : "dure.client_pane.error",
    action: request?.action ?? null,
    error: {
      code:
        error && typeof error.code === "string"
          ? error.code
          : "client_presentation_failed",
      message: error instanceof Error ? error.message : String(error),
      ...(typeof error?.retryable === "boolean"
        ? { retryable: error.retryable }
        : {}),
      ...(typeof error?.nextAction === "string" && error.nextAction
        ? { nextAction: error.nextAction }
        : {}),
      ...(error?.execution === "not_started" ? { execution: "not_started" } : {}),
    },
  };
}

export function formatClientPresentationReceipt(report) {
  if (report.work) return formatWorkRows(report.work);
  if (report.kind === "dure.client_pane.close_selection") return formatPaneCloseSelection(report);
  if (report.space) return `✓ Space ${report.action === "create" ? "created" : "selected"} → ${humanReceiptIdentity(report.space.spaceId) ?? "unknown"}`;
  if (report.kind?.startsWith("dure.client_host.")) return formatHostReport(report);
  if (report.visibility) {
    const { agentId, hidden, placement, episode } = report.visibility;
    return `✓ ${humanReceiptIdentity(agentId) ?? "agent"}: ${placement}, ${hidden ? "hidden from list" : "not hidden from list"} (episode ${episode})`;
  }
  if (report.registration) {
    const projectId = humanReceiptIdentity(report.registration.project?.id);
    return `✓ app project registered${projectId ? ` → ${projectId}` : ""}${formatClientProjectBackendGuidance(report.backendProject)}`;
  }
  if (report.kind === "dure.client_observation") {
    return JSON.stringify(report, null, 2);
  }
  if (report.workspace) {
    const spaceId = humanReceiptIdentity(
      report.workspace.spaceId ?? report.workspace.desktopId,
    );
    const panelId = humanReceiptIdentity(report.workspace.panelId);
    const targetId = humanReceiptIdentity(report.workspace.targetId);
    const identity = [spaceId, panelId].filter(Boolean).join("/");
    return `✓ workspace opened${identity ? ` → ${identity}` : ""}${
      targetId ? ` in ${targetId}` : ""
    }`;
  }
  if (report.window) {
    const label = humanReceiptIdentity(report.window.label) ?? "window";
    const file = humanReceiptIdentity(report.window.file?.path);
    const presenter = humanReceiptIdentity(report.window.presenter?.name);
    return `✓ file presented${report.window.reused ? " in the open window" : ""} → ${label}${file ? `: ${file}` : ""}${
      presenter ? ` (by ${presenter})` : ""
    }`;
  }
  if (report.action === "state") {
    const paneId = humanReceiptIdentity(report.pane.paneId);
    const status = humanReceiptIdentity(report.pane.status) ?? "unknown";
    const actions = Array.isArray(report.pane.actions)
      ? report.pane.actions.filter((value) => humanReceiptIdentity(value))
      : [];
    const errorText = humanReceiptIdentity(report.pane.error);
    return [
      `✓ ${paneId ?? "pane"}: ${status}`,
      errorText ? `  error: ${errorText}` : null,
      actions.length ? `  actions: ${actions.join(", ")}` : null,
    ]
      .filter(Boolean)
      .join("\n");
  }
  if (report.action === "act") {
    const paneId = humanReceiptIdentity(report.pane.paneId);
    const invoked = humanReceiptIdentity(report.pane.invoked);
    const outcome = report.pane.result?.outcome ?? "invoked";
    const failure = report.pane.result?.error;
    return `${clientPresentationExitCode(report) ? "✗" : "✓"} client pane action ${invoked ?? "?"} ${outcome}${
      paneId ? ` → ${paneId}` : ""
    }${failure ? `\n  ${failure.code}: ${failure.message}` : ""}`;
  }
  const spaceId = humanReceiptIdentity(
    report.pane.spaceId ?? report.pane.desktopId,
  );
  const panelId = humanReceiptIdentity(report.pane.panelId);
  const target = [spaceId, panelId].filter(Boolean).join("/");
  const detail = report.action === "open" ? "opened" : report.action === "create" ? "created" : report.action === "split" ? "split" : report.action === "move" ? (report.pane.moved ? "moved" : "already at destination") : "closed";
  return `✓ client pane ${detail}${target ? ` → ${target}` : ""}`;
}

export function clientPresentationExitCode(report) {
  if (report.kind === "dure.client_pane.close_selection") return paneCloseSelectionExitCode(report);
  if (["refused", "failed"].includes(report.pane?.result?.outcome)) return 2;
  // The app registration succeeded, the requested backend registration did
  // not: a partial result, reported like a Run whose receipt did not succeed.
  if (report.backendProject?.registration === "failed") return 1;
  return hostExitCode(report);
}
