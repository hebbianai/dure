import {
  AppControlClientError,
  isAppConnectionError,
  requestAppControl,
} from "./app-control-client.mjs";
import { shortIds } from "./short-id.mjs";

const PANE_API_VERSION = "dure.client-pane/v1";

/** The app checks a close's `expectedBinding` inside its close transaction. */
const PANE_CLOSE_EXPECTED_BINDING_CAPABILITY = "pane.close_expected_binding_v1";

/**
 * Which saved panes a bulk close selects, read from the `dure spaces show`
 * projection. Only a Host-proven exit qualifies: a stale or unknown session
 * may still be running where this CLI cannot see it.
 */
const PANE_CLOSE_SELECTIONS = Object.freeze({
  exited: {
    selects: (pane) => pane.runtime.session?.liveness.state === "exited",
    phrase: "an exited session",
  },
});

export const PANE_CLOSE_SELECTION_FLAGS = Object.freeze(
  Object.keys(PANE_CLOSE_SELECTIONS).map((selection) => [`--${selection}`, selection]),
);

/** The one `/pane/close` request shape, for a single pane or a selection. */
export function paneCloseRequest({ panelId, spaceIdentity, expectedBinding }) {
  return {
    path: "/pane/close",
    body: {
      targetPanelId: panelId,
      ...spaceIdentity,
      ...(expectedBinding ? { expectedBinding } : {}),
      confirm: true,
    },
  };
}

function selectionError(report, spaceId) {
  if (report.kind === "dure.spaces.error") {
    return new AppControlClientError(
      report.error.code,
      `Could not read the panes of Space ${spaceId}; dure spaces show ${spaceId} reports the same error.`,
    );
  }
  // Space queries also resolve a unique name; a destructive selection needs the exact ID.
  return report.space.id === spaceId
    ? null
    : new AppControlClientError(
        "client_space_not_found",
        `No Space has the ID ${spaceId}. Use the exact ID from dure spaces list.`,
      );
}

function errorSummary(error) {
  return {
    code: typeof error?.code === "string" ? error.code : "client_presentation_failed",
    message: error instanceof Error ? error.message : String(error),
  };
}

/**
 * Select panes from one Space projection snapshot and, when confirmed, close
 * each through the existing close transaction. Every close names the binding
 * the snapshot showed, so the app refuses a pane that has been rebound since.
 * Sessions and their history are never touched.
 */
export async function closeSelectedPanes({
  selection,
  spaceIdentity,
  confirm,
  descriptor,
  collectSpace,
  fetchImpl,
}) {
  if (
    confirm &&
    descriptor &&
    !descriptor.capabilities?.includes(PANE_CLOSE_EXPECTED_BINDING_CAPABILITY)
  ) {
    throw new AppControlClientError(
      "client_capability_missing",
      `Update the running Dure app; ${PANE_CLOSE_EXPECTED_BINDING_CAPABILITY} is required.`,
    );
  }
  const { spaceId } = spaceIdentity;
  const report = await collectSpace(spaceId);
  const refusal = selectionError(report, spaceId);
  if (refusal) throw refusal;
  const selected = report.space.panes
    .filter(PANE_CLOSE_SELECTIONS[selection].selects)
    .map(({ id, type, title, binding }) => ({ panelId: id, type, title, binding }));
  const closed = [];
  const failed = [];
  const notAttempted = [];
  let stopped = false;
  for (const pane of confirm ? selected : []) {
    if (stopped) {
      notAttempted.push(pane.panelId);
      continue;
    }
    try {
      const payload = await requestAppControl({
        descriptor,
        ...paneCloseRequest({ panelId: pane.panelId, spaceIdentity, expectedBinding: pane.binding }),
        fetchImpl,
      });
      closed.push({ panelId: pane.panelId, mode: payload?.closed?.mode ?? null });
    } catch (error) {
      // An unreachable app may still have applied the close: report what is
      // known and stop instead of sending more closes blindly.
      if (isAppConnectionError(error)) {
        if (closed.length === 0 && failed.length === 0) throw error;
        stopped = true;
      }
      failed.push({ panelId: pane.panelId, error: errorSummary(error) });
    }
  }
  return {
    schemaVersion: 1,
    apiVersion: PANE_API_VERSION,
    kind: "dure.client_pane.close_selection",
    action: "close",
    selection,
    dryRun: !confirm,
    space: { id: report.space.id, name: report.space.name },
    complete: report.complete,
    selected,
    closed,
    failed,
    notAttempted,
  };
}

function spaceLabel(space) {
  return `Space ${space.name} (${space.id})`;
}

/** A pane's Session as `workspace/session`, each by the beginning that read,
 * attach and send take (#2924). */
function sessionLabel(binding, show) {
  return binding ? `${show(binding.workspaceId)}/${show(binding.sessionId)}` : "-";
}

export function formatPaneCloseSelection(report) {
  const { phrase } = PANE_CLOSE_SELECTIONS[report.selection];
  const lines = [];
  if (report.selected.length === 0) {
    lines.push(`No pane in ${spaceLabel(report.space)} has ${phrase}.`);
  } else if (report.dryRun) {
    const show = shortIds(report.selected.flatMap(({ binding }) => (binding ? [binding.workspaceId, binding.sessionId] : [])));
    lines.push(
      `${report.selected.length} pane${report.selected.length === 1 ? "" : "s"} in ${spaceLabel(report.space)} ${report.selected.length === 1 ? "has" : "have"} ${phrase}. Nothing was closed (dry run).`,
      "PANE\tTYPE\tTITLE\tSESSION",
      ...report.selected.map((pane) =>
        [pane.panelId, pane.type, pane.title ?? "-", sessionLabel(pane.binding, show)].join("\t"),
      ),
      `To close them: dure client pane close --space-id ${report.space.id} --${report.selection} --yes`,
    );
  } else {
    if (report.closed.length > 0) {
      lines.push(
        `✓ closed ${report.closed.length} pane${report.closed.length === 1 ? "" : "s"} with ${phrase} in ${spaceLabel(report.space)}: ${report.closed.map((pane) => pane.panelId).join(", ")}`,
      );
    }
    for (const { panelId, error } of report.failed) {
      lines.push(`✗ ${panelId}: ${error.code}: ${error.message}`);
    }
    if (report.notAttempted.length > 0) {
      lines.push(
        `Not attempted after the app stopped answering: ${report.notAttempted.join(", ")}. Run the command again without --yes to see what remains.`,
      );
    }
  }
  if (!report.complete) {
    lines.push("Some panes or sessions could not be read; only panes whose exit the Host confirmed are selected.");
  }
  return lines.join("\n");
}

export function paneCloseSelectionExitCode(report) {
  return report.failed.length > 0 || report.notAttempted.length > 0 ? 1 : 0;
}
