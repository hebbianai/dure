import { parseArgs } from "node:util";
import { cleanupStores } from "./lib/webkit-stores.mjs";

try {
  const { values } = parseArgs({
    options: {
      apply: { type: "boolean" },
      library: { type: "string" },
      registry: { type: "string" },
    },
  });
  const report = cleanupStores(values, { apply: values.apply });
  for (const { action, paths, reason } of report) {
    const detail = reason ? ` (${reason})` : "";
    for (const path of paths) console.log(`${action}  ${path}${detail}`);
  }
  if (!report.length) console.log("No QA WebKit stores found.");
  if (!values.apply) console.log("Dry run. Add --apply to remove the selected directories.");
} catch {
  console.error("WebKit cleanup refused or incomplete. Check the roots and directory permissions.");
  process.exitCode = 1;
}
