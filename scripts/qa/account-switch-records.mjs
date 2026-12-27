// The weekly table of a backend's real account switches (#2675): switches by
// kind of agent and final state, the time from request to result, each switch
// that didn't commit with the reason its record holds, and whether a Chat
// finished a turn on its new account. Read-only: the store is opened with
// `mode=ro` and never copied. The output names no agent, account, path or
// message text, so it can be posted as it is.
//
// Usage: node scripts/qa/account-switch-records.mjs <application-state.sqlite3> [days]
//   The store is the backend's, as ~/.dure/backend/application-state.sqlite3
//   on a desktop. days: 1 to 90, 7 when left out.
import { openStoreReadOnly } from "../../cli/lib/backend-records.mjs";
import { switchReport } from "./lib/account-switch-records.mjs";
import { readSwitchRecords } from "./lib/account-switch-store.mjs";

const USAGE = "usage: node scripts/qa/account-switch-records.mjs <application-state.sqlite3> [days]";
const [file, daysText = "7"] = process.argv.slice(2);
const days = Number(daysText);
if (!file || !Number.isInteger(days) || days < 1 || days > 90) {
  console.error(USAGE);
  process.exit(2);
}
const untilMs = Date.now();
const store = await openStoreReadOnly(file);
try {
  const records = readSwitchRecords(store, untilMs - days * 86_400_000);
  process.stdout.write(switchReport({ ...records, days, untilMs }));
} finally {
  store.close();
}
