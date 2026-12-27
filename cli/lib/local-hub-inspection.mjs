import { dirname } from "node:path";
import { inspectHubRuns } from "./hub-run-records.mjs";
import { inspectLocalRefusals, refusalsSince } from "./local-refusals.mjs";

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
    return {
      hub: inspectHubRuns({ backendRoot }),
      refusals: await inspectLocalRefusals({ storePath: descriptorDatabasePath(dirname(backendRoot)), since }),
    };
  } catch {
    return { hub: { state: "unavailable" }, refusals: null };
  }
}
