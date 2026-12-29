import { dirname, join } from "node:path";
import { inspectHubRuns } from "./hub-run-records.mjs";
import { inspectLocalRefusals, refusalsSince } from "./local-refusals.mjs";
import { processId, readOwnerJson } from "./owner-record.mjs";
import { processExists } from "./process-exists.mjs";

/** Reads the local hub's run records and the refusals in its store; never starts or contacts the hub. `fail` ends the command for arguments (`args`) it can't take. */
export async function inspectLocalHub(args, fail) {
  let since;
  try {
    since = refusalsSince(args);
  } catch (error) {
    return fail(error.message, 2);
  }
  try {
    const { descriptorDatabasePath, localBackendRoot } = await import("./local-backend.mjs");
    const backendRoot = localBackendRoot();
    const hub = inspectHubRuns({ backendRoot });
    const descriptorPid = processId(
      readOwnerJson(join(backendRoot, "control-plane.json"))?.processId,
    );
    const backendProcessId =
      hub.current?.processId ??
      (descriptorPid !== null && processExists(descriptorPid) ? descriptorPid : null);
    return {
      hub,
      backendIdentity: {
        backendProcessId,
        backendRunning: hub.state === "not_running" ? false : undefined,
      },
      refusals: await inspectLocalRefusals({ storePath: descriptorDatabasePath(dirname(backendRoot)), since }),
    };
  } catch {
    return { hub: { state: "unavailable" }, backendIdentity: {}, refusals: null };
  }
}
