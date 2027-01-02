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

export const QUOTE_HELP = `dure quote — verify or create a single-message quote of a person's words

Usage:
  dure quote <quote-id> [--backend ID] [--json]
  dure quote show <quote-id> [--backend ID] [--json]
  dure quote create <message-ref> [--backend ID] [--json]

Options:
  --backend ID   Resolve or create the quote on that backend profile
  --json         Output structured JSON
  -h, --help     Show this help

A quote reference (quo-...) resolves directly against the authoritative
workspace store to verify that a person wrote the message, when they wrote it,
and its exact live text—without granting access to the rest of that
conversation. When the message directly answered a question (such as one asked
with dure notify --permission), the resolved quote includes both the question
and the person's answer. In a team space it also shows which person spoke.

For create, <message-ref> is a message number from your Work conversation (e.g.
12), <conversation>:<seq>, or an existing quote ID. You can also attach quotes
directly when messaging another agent with:
  dure send NAME --quote 12 "Owner approved deploying staging."`;

export function parseQuoteCommand(args) {
  if (!args.length || args.includes("--help") || args.includes("-h") || args[0] === "help") {
    return { action: "help" };
  }
  let action = "show";
  let start = 0;
  if (args[0] === "show" || args[0] === "create") {
    action = args[0];
    start = 1;
  }
  let backend;
  let json = false;
  const positionals = [];
  for (let index = start; index < args.length; index += 1) {
    const arg = args[index];
    if (arg === "--json") {
      json = true;
      continue;
    }
    if (arg === "--backend") {
      const value = args[++index];
      if (!value || value.startsWith("-")) throw new Error(missingOptionValue("--backend"));
      if (backend !== undefined) throw new Error("Choose --backend once.");
      backend = value;
      continue;
    }
    if (arg.startsWith("-")) {
      throw new Error(`Unknown option ${arg} for dure quote. See dure quote --help.`);
    }
    positionals.push(arg);
  }
  if (positionals.length !== 1) {
    throw new Error(
      action === "create"
        ? "dure quote create requires one message reference (e.g. 12 or <conversation>:<seq>)."
        : "dure quote requires one quote ID (quo-...). See dure quote --help.",
    );
  }
  const target = positionals[0];
  if (action === "show" && !isQuoteId(target)) {
    throw new Error(
      `Invalid quote ID '${target}'. Pass a quote ID beginning with quo-, or use dure quote create <message-ref> to mint one.`,
    );
  }
  if (action === "create") {
    parseQuoteReference(target);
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
  const command = parseQuoteCommand(args);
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
    const { quote } = await resolveQuote({
      id: command.target,
      backend,
      requestBackend,
      environment,
    });
    output(formatResolvedQuote(quote, { json: command.json }));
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
