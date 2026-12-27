import { dirname } from "node:path";
import { inspectHubRuns } from "./hub-run-records.mjs";
import { inspectLocalRefusals } from "./local-refusals.mjs";

/** Reads the local hub's run records and the refusals in its store; never starts or contacts the hub. */
export async function inspectLocalHub() {
  try {
    const { descriptorDatabasePath, localBackendRoot } = await import("./local-backend.mjs");
    const backendRoot = localBackendRoot();
    return {
      hub: inspectHubRuns({ backendRoot }),
      refusals: await inspectLocalRefusals({ storePath: descriptorDatabasePath(dirname(backendRoot)) }),
    };
  } catch {
    return { hub: { state: "unavailable" }, refusals: null };
  }
}
