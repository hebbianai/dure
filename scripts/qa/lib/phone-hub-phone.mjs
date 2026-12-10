// The phone of scripts/qa/phone-hub-backend-smoke.sh, in the app data of the
// version that paired it.
import path from "node:path";
import { hostedByAnApp, pairScriptedPhone, readHubIdentity } from "./phone-hub-harness.mjs";

/** Where the app keeps its data in this run's home. */
export const appDataDirectory = (environment = process.env) => process.platform === "darwin"
  ? path.join(environment.HOME, "Library/Application Support/io.hebbian.ade")
  : path.join(environment.XDG_DATA_HOME, "io.hebbian.ade");

/** Leave the app data as an app that hosted its hub and paired a phone does,
 * and return that phone, as `runPhoneScript` takes it. */
export function pairedByAnEarlierVersion(environment = process.env) {
  const appData = appDataDirectory(environment);
  const relay = environment.DURE_QA_PHONE_RELAY;
  hostedByAnApp(appData, { relay });
  const { token } = pairScriptedPhone(appData, { label: "QA phone" });
  return { relay, token, identity: readHubIdentity(appData) };
}
