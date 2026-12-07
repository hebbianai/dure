// The phone of scripts/qa/phone-hub-backend-smoke.sh, in the app data of the
// version that paired it.
import { execFileSync } from "node:child_process";
import { mkdirSync } from "node:fs";
import path from "node:path";

/** Where the app keeps its data in this run's home. */
export const appDataDirectory = (environment = process.env) => process.platform === "darwin"
  ? path.join(environment.HOME, "Library/Application Support/io.hebbian.ade")
  : path.join(environment.XDG_DATA_HOME, "io.hebbian.ade");

/** Leave the app data as an app that hosted its hub and paired a phone does,
 * and return that phone, as `qa-phone ask` takes it. */
export function pairedByAnEarlierVersion(environment = process.env) {
  const appData = appDataDirectory(environment);
  mkdirSync(appData, { recursive: true });
  return execFileSync(environment.DURE_QA_PHONE, ["pair", appData, environment.DURE_QA_PHONE_RELAY, "127.0.0.1"],
    { encoding: "utf8" }).trim();
}
