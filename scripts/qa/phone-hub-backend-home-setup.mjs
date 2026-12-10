// Native QA for #1246 on macOS (sh scripts/qa/phone-hub-backend-smoke.sh): the
// home of an app whose earlier version paired a phone, before the app starts.
import { realpathSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { pairedByAnEarlierVersion } from "./lib/phone-hub-phone.mjs";

const stateRoot = realpathSync(process.env.DURE_QA_STATE_ROOT);
if (realpathSync(process.env.HOME) !== path.join(stateRoot, "home")) {
  throw new Error("QA HOME escaped its isolated root");
}
writeFileSync(path.join(stateRoot, "qa-phone.json"), JSON.stringify(pairedByAnEarlierVersion()), { mode: 0o600 });
// The backend takes PATH from the login shell: the fake provider, and the
// installed CLI's node for the chat agent's stand-in.
const provider = fileURLToPath(new URL("fake-provider", import.meta.url));
writeFileSync(path.join(stateRoot, "home/.zprofile"),
  `export PATH='${provider}':"$HOME/.local/share/hebbian-ide-cli/current/bin:$PATH"\n`, { mode: 0o600 });
