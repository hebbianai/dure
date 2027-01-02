/**
 * `dure quote`: create or verify a single-message quote of a person's words (#5695).
 */

import { missingOptionValue } from "./option-value.mjs";
import { backendRequestErrorReport } from "./backend-request-failure.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import {
  createQuote,
  formatCreatedQuote,
  formatResolvedQuote,
  isQuoteId,
  parseQuoteReference,
  resolveQuote,
} from "./quote.mjs";

const QUOTE_HELP = `dure quote — verify or create a single-message quote of a person's words

Usage:
  dure quote <quote-id> [--backend ID] [--json]
  dure quote show <quote-id> [--backend ID] [--json]
  dure quote create <message-ref> [--backend ID] [--json]

Options:
  --backend ID   Resolve or create the quote on that backend profile
  --json         Output structured JSON
  -h, --help     Show this help

A quote reference (quo-...) resolves directly against the authoritative
workspace store on that computer to show the person's exact words, when they
said them, and to whom—without granting access to the rest of that
conversation. Only messages proved to come from the Dure app or a paired phone
can be quoted. An answered permission question counts for exactly what it asked
at that time, also when another agent carries it out; any other quoted message
is no approval for money, limits, credentials, or wider permissions.

For create, <message-ref> is a message number from your Work conversation (e.g.
12), <conversation>:<seq>, or an existing quote ID. You can also attach quotes
directly when messaging another agent with:
  dure send NAME --quote 12 "Please handle what the owner asked."`;

function usageError(code, message) {
  return Object.assign(new Error(message), { code, usage: true });
}

function wantsJson(args) {
  for (let index = 0; index < args.length; index += 1) {
    if (args[index] === "--") break;
    if (args[index] === "--backend") {
      if (args[index + 1] && !args[index + 1].startsWith("-")) index += 1;
      continue;
    }
    if (args[index] === "--json") return true;
  }
  return false;
}

export function parseQuoteCommand(args) {
  if (!args.length) return { action: "help" };
  let backend;
  let json = false;
  let afterTerminator = false;
  const positionals = [];
  for (let index = 0; index < args.length; index += 1) {
    const arg = args[index];
    if (!afterTerminator && arg === "--") {
      afterTerminator = true;
      continue;
    }
    if (!afterTerminator && (arg === "--help" || arg === "-h")) {
      return { action: "help" };
    }
    if (!afterTerminator && arg === "--json") {
      json = true;
      continue;
    }
    if (!afterTerminator && arg === "--backend") {
      const value = args[++index];
      if (!value || value.startsWith("-")) throw usageError("quote_usage", missingOptionValue("--backend"));
      if (backend !== undefined) throw usageError("quote_usage", "Choose --backend once.");
      backend = value;
      continue;
    }
    if (!afterTerminator && arg.startsWith("-")) {
      throw usageError("quote_usage", `Unknown option ${arg} for dure quote. See dure quote --help.`);
    }
    positionals.push({ value: arg, afterTerminator });
  }
  if (!positionals.length) return { action: "help" };
  let action = "show";
  let targets = positionals;
  if (!positionals[0].afterTerminator && positionals[0].value === "help") {
    return { action: "help" };
  }
  if (
    !positionals[0].afterTerminator &&
    (positionals[0].value === "show" || positionals[0].value === "create")
  ) {
    action = positionals[0].value;
    targets = positionals.slice(1);
  }
  if (targets.length !== 1) {
    throw usageError(
      "quote_usage",
      action === "create"
        ? "dure quote create requires one message reference (e.g. 12 or <conversation>:<seq>)."
        : "dure quote requires one quote ID (quo-...). See dure quote --help.",
    );
  }
  const target = targets[0].value;
  if (action === "show" && !isQuoteId(target)) {
    throw usageError(
      "quote_id_invalid",
      `Invalid quote ID '${target}'. Pass a quote ID beginning with quo-, or use dure quote create <message-ref> to mint one.`,
    );
  }
  if (action === "create") {
    try {
      parseQuoteReference(target);
    } catch (error) {
      throw usageError(error?.code ?? "quote_ref_invalid", error.message);
    }
  }
  return { action, target, backend, json };
}

export async function runQuoteCommand(
  args,
  {
    resolveBackend,
    requestBackend = performBackendProfileRequest,
    output = (text) => process.stdout.write(text),
    errorOutput = (text) => process.stderr.write(`${text}\n`),
    environment = process.env,
  },
) {
  let command;
  try {
    command = parseQuoteCommand(args);
  } catch (error) {
    if (wantsJson(args)) {
      output(
        `${JSON.stringify({
          schemaVersion: 1,
          ok: false,
          error: { code: error?.code ?? "quote_usage", message: error.message },
        })}\n`,
      );
      return 2;
    }
    throw error;
  }
  if (command.action === "help") {
    output(`${QUOTE_HELP}\n`);
    return 0;
  }
  try {
    const backend = await resolveBackend({
      backend: command.backend,
      backendSpecified: command.backend !== undefined,
    });
    if (backend.error) throw backend.error;
    if (command.action === "create") {
      const { id } = await createQuote({
        ref: command.target,
        backend,
        requestBackend,
        environment,
      });
      output(formatCreatedQuote(id, { json: command.json, backendId: command.backend }));
      return 0;
    }
    const { quote, recordOn } = await resolveQuote({
      id: command.target,
      backend,
      requestBackend,
      environment,
    });
    output(formatResolvedQuote(quote, { json: command.json, recordOn }));
    return 0;
  } catch (error) {
    if (command.json) {
      const report = error?.code?.startsWith("quote_")
        ? { schemaVersion: 1, ok: false, error: { code: error.code, message: error.message } }
        : { schemaVersion: 1, ok: false, error: backendRequestErrorReport(error) };
      output(`${JSON.stringify(report)}\n`);
    } else {
      errorOutput(error.message);
    }
    return 1;
  }
}
