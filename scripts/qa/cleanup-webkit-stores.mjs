import { parseArgs } from "node:util";
import { cleanupStores } from "./lib/webkit-stores.mjs";

const usage = `Usage: pnpm qa:webkit:gc [--apply] [--library DIR] [--registry DIR] [--help]

Preview native QA WebKit stores, matching caches and interrupted removals.
  --apply          Recheck and remove eligible directories
  --library DIR    Use an absolute physical Library directory
  --registry DIR   Use an absolute private QA registry directory
  --help           Show this help`;

function main() {
  const { values } = parseArgs({
    options: {
      apply: { type: "boolean" },
      help: { type: "boolean" },
      library: { type: "string" },
      registry: { type: "string" },
    },
  });
  if (values.help) {
    console.log(usage);
    return;
  }
  const report = cleanupStores(values, { apply: values.apply });
  for (const { action, paths, reason } of report) {
    if (action === "failed") process.exitCode = 1;
    const detail = reason ? ` (${reason})` : "";
    for (const path of paths) console.log(`${action}  ${path}${detail}`);
  }
  if (!report.length) console.log("No QA WebKit stores found.");
  if (!values.apply) console.log("Dry run. Add --apply to remove the selected directories.");
}

try {
  main();
} catch (error) {
  // Keep absolute paths from filesystem errors out of public QA logs.
  const detail = error.code?.startsWith("ERR_PARSE_ARGS")
    ? `${error.message.split("\n")[0]} Run pnpm qa:webkit:gc --help.`
    : error.code
      ? `${error.code}. Check access to the Library and private registry.`
      : error.message;
  console.error(`WebKit cleanup refused. ${detail}`);
  process.exitCode = 1;
}
