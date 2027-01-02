import { createInterface } from "node:readline/promises";
import { AGENT_REMOVE_HELP, agentEndRequest, collectAgentRemoval, formatAgentRemovalReport, parseAgentRemoveCommand, unsentRemovalNotice }
  from "./agent-remove-command.mjs";
import { AGENT_STOP_HELP, collectAgentStop, formatAgentStopReport, parseAgentStopCommand } from "./agent-stop-command.mjs";

const COMMANDS = {
  remove: { help: AGENT_REMOVE_HELP, parse: parseAgentRemoveCommand, collect: collectAgentRemoval, format: formatAgentRemovalReport },
  stop: { help: AGENT_STOP_HELP, parse: parseAgentStopCommand, collect: collectAgentStop, format: formatAgentStopReport },
};

/** Removal is for good, so a script passes --yes and an interactive terminal
 * asks here first. Whether it went ahead. */
async function confirmed(selector, warnings) {
  const rl = createInterface({ input: process.stdin, output: process.stdout });
  // Ctrl-D (close) never settles the question and readline swallows Ctrl-C
  // without a listener, so both read as an empty answer, which cancels.
  const answer = await new Promise((resolve) => {
    rl.on("close", () => resolve(""));
    rl.on("SIGINT", () => {
      rl.close();
      resolve("");
    });
    void rl.question(warnings + `Stop and remove '${selector}' for good? dure stop ends only its session, and ` +
      "dure runs switch-account changes its account. [y/N] ").then(resolve);
  });
  rl.close();
  return /^y(es)?$/i.test(String(answer).trim());
}

/** `dure stop` and `dure remove`, and `dure hmux stop` as another name for the
 * first. `resolveBackend` takes the --backend given and where the app's list
 * places the Agent. */
export async function runAgentEndCommand(command, args, { loadServer, loadRegistry, resolveBackend, fail }) {
  const { help, parse, collect, format } = COMMANDS[command];
  let options;
  try {
    options = parse(args);
  } catch (error) {
    fail(error.message);
  }
  if (options.help) {
    process.stdout.write(`${help}\n`);
    return;
  }
  const requests = options.ids?.map((agentId) => ({ agentId })) ?? [agentEndRequest(options)];
  const confirmation = options.ids?.join(", ") ?? requests[0].selector;
  const removes = command === "remove";
  const asking = removes && !options.yes;
  if (asking && (!process.stdin.isTTY || !process.stdout.isTTY)) {
    fail("Removing an Agent is destructive. Non-interactive execution requires --yes.");
  }
  const appServer = removes ? loadServer() : undefined;
  const collectRequest = (request, extra) => collect({ ...request, ...extra, appServer, loadRegistry,
    registry: request.agentId ? undefined : loadRegistry(),
    backendId: options.backend, resolveBackend: (placed) => resolveBackend(options.backend ?? placed) });
  const previews = new Map();
  if (asking) {
    let warnings = "";
    for (const request of requests) {
      const preview = await collectRequest(request, { preview: true });
      previews.set(request, preview);
      if (!preview.ok) continue;
      const notice = unsentRemovalNotice(preview.unsent, true);
      if (notice) warnings += (request.agentId ? `${request.agentId}: ` : "") + notice + "\n";
    }
    if ([...previews.values()].some((item) => item.ok) && !await confirmed(confirmation, warnings)) {
      fail("Nothing was stopped or removed.");
    }
  }
  const receipts = [];
  for (const request of requests) {
    const preview = previews.get(request);
    const report = preview && !preview.ok ? preview : await collectRequest(request, { expected: preview?.preview });
    if (!report.ok) process.exitCode = 1;
    if (options.json) {
      receipts.push(request.agentId ? { ...report, agentId: request.agentId } : report);
    } else {
      const prefix = request.agentId ? `${request.agentId}: ` : "";
      const output = format(report, request.agentId ?? request.selector);
      (report.ok ? process.stdout : process.stderr).write(`${prefix}${output}\n`);
    }
  }
  if (options.json) process.stdout.write(JSON.stringify(options.ids ? receipts : receipts[0]) + "\n");
}
