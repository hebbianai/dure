// `dure runs scope` — read, inspect history, and owner-edit a Run's versioned
// scope card (`agent_scope.v1`).
import { readFileSync } from "node:fs";
import { parseArgs } from "node:util";
import {
  formatScopeCard,
  formatScopeHistory,
  requestAgentScope,
  requestAgentScopeHistory,
  requestAgentScopePut,
} from "./agent-scope.mjs";
import { backendRequestFailure, isBackendRequestError } from "./backend-request-failure.mjs";
import { callerAgent } from "./caller-agent.mjs";
import { checkedIdempotencyKey } from "./cli-options.mjs";
import { formatCommandRows, rowsNamed } from "./command-help.mjs";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";
import { localBackend } from "./run-parent.mjs";
import { formatRunCandidates } from "./run-candidates.mjs";
import { resolveRunAgent } from "./run-agent-selection.mjs";
import { namedMessage, runReference, withAgentId } from "./run-reference.mjs";
import { RUNS_COMMANDS } from "./runs-commands-help.mjs";
import { SELECTOR } from "./runs-usage.mjs";

const SCOPE_OPTIONS = Object.freeze({
  backend: { type: "string" },
  json: { type: "boolean" },
  revision: { type: "string" },
  "before-revision": { type: "string" },
  limit: { type: "string" },
  file: { type: "string" },
  objective: { type: "string" },
  "may-decide": { type: "string", multiple: true },
  "add-may-decide": { type: "string", multiple: true },
  "remove-may-decide": { type: "string", multiple: true },
  "clear-may-decide": { type: "boolean" },
  "must-not-do": { type: "string", multiple: true },
  "add-must-not-do": { type: "string", multiple: true },
  "remove-must-not-do": { type: "string", multiple: true },
  "clear-must-not-do": { type: "boolean" },
  quote: { type: "string", multiple: true },
  "add-quote": { type: "string", multiple: true },
  "remove-quote": { type: "string", multiple: true },
  "clear-quotes": { type: "boolean" },
  "quote-context": { type: "string" },
  note: { type: "string" },
  "expected-revision": { type: "string" },
  "idempotency-key": { type: "string" },
});

const SET_ONLY_OPTIONS = new Set([
  "file",
  "objective",
  "may-decide",
  "add-may-decide",
  "remove-may-decide",
  "clear-may-decide",
  "must-not-do",
  "add-must-not-do",
  "remove-must-not-do",
  "clear-must-not-do",
  "quote",
  "add-quote",
  "remove-quote",
  "clear-quotes",
  "quote-context",
  "note",
  "expected-revision",
  "idempotency-key",
]);

const FIELD_SET_OPTIONS = new Set([
  "objective",
  "may-decide",
  "add-may-decide",
  "remove-may-decide",
  "clear-may-decide",
  "must-not-do",
  "add-must-not-do",
  "remove-must-not-do",
  "clear-must-not-do",
  "quote",
  "add-quote",
  "remove-quote",
  "clear-quotes",
  "quote-context",
]);

const INCREMENTAL_SET_OPTIONS = new Set([
  "add-may-decide",
  "remove-may-decide",
  "add-must-not-do",
  "remove-must-not-do",
  "add-quote",
  "remove-quote",
]);

function scopeUsageError(problem) {
  const forms = formatCommandRows(rowsNamed(RUNS_COMMANDS, "scope"));
  return Object.assign(
    new Error(`${problem}\n\nUsage:\n${forms}\n\nMore help: dure runs scope --help`),
    { code: "runs_request_invalid" },
  );
}

function parsePositiveInt(raw, flag) {
  if (!/^[1-9][0-9]*$/u.test(raw ?? "")) {
    throw scopeUsageError(`${flag} takes a positive integer.`);
  }
  const value = Number(raw);
  if (!Number.isSafeInteger(value)) throw scopeUsageError(`${flag} is out of range.`);
  return value;
}

function parseNonNegativeInt(raw, flag) {
  if (!/^\d+$/u.test(raw ?? "")) {
    throw scopeUsageError(`${flag} takes a nonnegative integer (0 for a new scope card).`);
  }
  const value = Number(raw);
  if (!Number.isSafeInteger(value)) throw scopeUsageError(`${flag} is out of range.`);
  return value;
}

function matchRunsOption(arg, runsOptions) {
  if (arg.startsWith("--")) {
    const eq = arg.indexOf("=");
    const name = eq === -1 ? arg.slice(2) : arg.slice(2, eq);
    if (!Object.hasOwn(runsOptions, name)) return null;
    return { name, takesValue: runsOptions[name].type === "string" && eq === -1 };
  }
  if (arg.length === 2 && arg.startsWith("-")) {
    const short = arg[1];
    const entry = Object.entries(runsOptions).find(([, spec]) => spec.short === short);
    if (!entry) return null;
    return { name: entry[0], takesValue: entry[1].type === "string" };
  }
  return null;
}

/** If `args` addresses `dure runs scope`, returns `{ scopeArgs }` when only
 * shared `--json`/`--backend` flags precede `scope`, or `{ stray }` when
 * another `RUNS_OPTIONS` flag precedes `scope` so usage errors name that flag
 * even when scope-specific options follow. Returns `null` for other actions. */
export function extractScopeArgs(args, runsOptions = {}) {
  const leading = [];
  let stray;
  let i = 0;
  while (i < args.length) {
    const arg = args[i];
    if (arg === "--") return null;
    if (arg === "scope") {
      return stray ? { stray } : { scopeArgs: [...leading, ...args.slice(i + 1)] };
    }
    if (arg === "--json" || arg.startsWith("--backend=")) {
      leading.push(arg);
      i += 1;
    } else if (arg === "--backend") {
      if (i + 1 >= args.length) return null;
      leading.push(arg, args[i + 1]);
      i += 2;
    } else if (arg.startsWith("-")) {
      const matched = matchRunsOption(arg, runsOptions);
      if (!matched) return null;
      stray ??= matched.name;
      if (matched.takesValue) {
        if (i + 1 >= args.length) return null;
        i += 2;
      } else {
        i += 1;
      }
    } else {
      return null;
    }
  }
  return null;
}

export function parseRunScopeOptions(args) {
  let values;
  let positionals;
  try {
    ({ values, positionals } = parseArgs({
      args,
      allowPositionals: true,
      strict: true,
      options: SCOPE_OPTIONS,
    }));
  } catch (error) {
    throw scopeUsageError(error.message);
  }
  let subaction = "show";
  let selector;
  if (positionals.length === 0) {
    subaction = "show";
  } else if (["show", "history", "set"].includes(positionals[0])) {
    subaction = positionals[0];
    if (positionals.length > 2) {
      throw scopeUsageError(`dure runs scope ${subaction} takes at most one agent selector.`);
    }
    selector = positionals[1];
  } else if (positionals.length === 1) {
    subaction = "show";
    selector = positionals[0];
  } else if (positionals.length === 2 && positionals[1] === "history") {
    subaction = "history";
    selector = positionals[0];
  } else {
    throw scopeUsageError(`Unknown dure runs scope form: ${positionals.join(" ")}.`);
  }

  if (selector !== undefined && !SELECTOR.test(selector)) {
    throw scopeUsageError("Agent selector must be 1 to 512 characters with no control characters.");
  }

  const given = (name) => values[name] !== undefined;
  const givenAny = (names) => [...names].find(given);

  if (subaction !== "set") {
    const stray = givenAny(SET_ONLY_OPTIONS);
    if (stray) throw scopeUsageError(`--${stray} goes only with dure runs scope set.`);
  }
  if (subaction !== "show" && given("revision")) {
    throw scopeUsageError("--revision goes only with dure runs scope show.");
  }
  if (subaction !== "history" && (given("before-revision") || given("limit"))) {
    throw scopeUsageError("--before-revision and --limit go only with dure runs scope history.");
  }

  const revision = given("revision") ? parsePositiveInt(values.revision, "--revision") : undefined;
  const beforeRevision = given("before-revision")
    ? parsePositiveInt(values["before-revision"], "--before-revision")
    : undefined;
  const limit = given("limit") ? parsePositiveInt(values.limit, "--limit") : undefined;
  if (limit !== undefined && limit > 100) {
    throw scopeUsageError("--limit takes an integer from 1 to 100.");
  }

  let expectedRevision;
  let idempotencyKey;
  if (subaction === "set") {
    if (!selector) throw scopeUsageError("dure runs scope set requires an agent name or ID.");
    if (given("expected-revision")) {
      expectedRevision = parseNonNegativeInt(values["expected-revision"], "--expected-revision");
    }
    idempotencyKey = checkedIdempotencyKey(values["idempotency-key"], (message) => {
      throw scopeUsageError(message);
    });
    if (idempotencyKey !== undefined) {
      if (expectedRevision === undefined) {
        throw scopeUsageError("--idempotency-key requires --expected-revision so retries send the same request.");
      }
      const incremental = givenAny(INCREMENTAL_SET_OPTIONS);
      if (incremental) {
        throw scopeUsageError(
          `--idempotency-key cannot be combined with --${incremental}; pass --file PATH or full replacement flags with --expected-revision.`,
        );
      }
    }
    if (given("file")) {
      if (!values.file) throw scopeUsageError("--file takes a path or - for stdin.");
      const conflict = givenAny(FIELD_SET_OPTIONS);
      if (conflict) {
        throw scopeUsageError(`--file cannot be combined with --${conflict}; put all fields in the JSON file (only --note may override changeNote).`);
      }
    } else {
      const hasAnyChange =
        given("objective") ||
        given("may-decide") ||
        given("add-may-decide") ||
        given("remove-may-decide") ||
        values["clear-may-decide"] === true ||
        given("must-not-do") ||
        given("add-must-not-do") ||
        given("remove-must-not-do") ||
        values["clear-must-not-do"] === true ||
        given("quote") ||
        given("add-quote") ||
        given("remove-quote") ||
        values["clear-quotes"] === true;
      if (!hasAnyChange) {
        throw scopeUsageError(
          "dure runs scope set needs --file PATH or at least one field flag (--objective, --may-decide, --must-not-do, --quote, or their --add/--remove/--clear variants).",
        );
      }
      for (const [replaceFlag, addFlag, removeFlag, clearFlag] of [
        ["may-decide", "add-may-decide", "remove-may-decide", "clear-may-decide"],
        ["must-not-do", "add-must-not-do", "remove-must-not-do", "clear-must-not-do"],
        ["quote", "add-quote", "remove-quote", "clear-quotes"],
      ]) {
        if (given(replaceFlag) && (given(addFlag) || given(removeFlag) || values[clearFlag])) {
          throw scopeUsageError(`--${replaceFlag} cannot be combined with --${addFlag}, --${removeFlag} or --${clearFlag}.`);
        }
        if (values[clearFlag] && (given(addFlag) || given(removeFlag))) {
          throw scopeUsageError(`--${clearFlag} cannot be combined with --${addFlag} or --${removeFlag}.`);
        }
      }
      if (given("quote-context")) {
        const quoteCount = (values.quote?.length ?? 0) + (values["add-quote"]?.length ?? 0);
        if (quoteCount !== 1) {
          throw scopeUsageError("--quote-context goes with exactly one --quote or --add-quote.");
        }
      }
    }
  }

  return {
    action: "scope",
    rest: ["scope", ...(selector ? [selector] : [])],
    scope: {
      subaction,
      selector,
      revision,
      beforeRevision,
      limit,
      file: values.file,
      objective: values.objective,
      mayDecide: values["may-decide"],
      addMayDecide: values["add-may-decide"],
      removeMayDecide: values["remove-may-decide"],
      clearMayDecide: values["clear-may-decide"] === true,
      mustNotDo: values["must-not-do"],
      addMustNotDo: values["add-must-not-do"],
      removeMustNotDo: values["remove-must-not-do"],
      clearMustNotDo: values["clear-must-not-do"] === true,
      quote: values.quote,
      addQuote: values["add-quote"],
      removeQuote: values["remove-quote"],
      clearQuotes: values["clear-quotes"] === true,
      quoteContext: values["quote-context"],
      note: values.note,
      expectedRevision,
      idempotencyKey,
    },
    backend: values.backend,
    backendSpecified: values.backend !== undefined,
    json: values.json === true,
  };
}

function loadScopeFile(filePath, readFile = readFileSync) {
  let raw;
  try {
    raw = filePath === "-" ? readFile(0, "utf8") : readFile(filePath, "utf8");
  } catch (error) {
    return {
      error: {
        code: "runs_request_invalid",
        message: `Could not read scope file ${filePath}: ${error.message}`,
      },
    };
  }
  let parsed;
  try {
    parsed = JSON.parse(raw);
  } catch (error) {
    return {
      error: {
        code: "runs_request_invalid",
        message: `Scope file ${filePath} is not valid JSON: ${error.message}`,
      },
    };
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    return { error: { code: "runs_request_invalid", message: "Scope JSON must be an object." } };
  }
  const allowedKeys = new Set(["objective", "mayDecide", "mustNotDo", "ownerQuotes", "changeNote"]);
  const unknown = Object.keys(parsed).find((key) => !allowedKeys.has(key));
  if (unknown) {
    return {
      error: {
        code: "runs_request_invalid",
        message: `Unknown field "${unknown}" in scope JSON.`,
      },
    };
  }
  if (typeof parsed.objective !== "string" || !parsed.objective.trim()) {
    return {
      error: {
        code: "runs_request_invalid",
        message: "Scope JSON requires a non-empty \"objective\" string.",
      },
    };
  }
  for (const field of ["mayDecide", "mustNotDo"]) {
    if (
      parsed[field] !== undefined &&
      (!Array.isArray(parsed[field]) || !parsed[field].every((item) => typeof item === "string" && item.trim()))
    ) {
      return {
        error: {
          code: "runs_request_invalid",
          message: `Scope JSON "${field}" must be an array of non-empty strings.`,
        },
      };
    }
  }
  const ownerQuotes = [];
  if (parsed.ownerQuotes !== undefined) {
    if (!Array.isArray(parsed.ownerQuotes)) {
      return {
        error: { code: "runs_request_invalid", message: "Scope JSON \"ownerQuotes\" must be an array." },
      };
    }
    for (const entry of parsed.ownerQuotes) {
      if (typeof entry === "string") {
        if (!entry.trim()) {
          return { error: { code: "runs_request_invalid", message: "Each owner quote must be non-empty." } };
        }
        ownerQuotes.push({ text: entry });
      } else if (entry && typeof entry === "object" && !Array.isArray(entry)) {
        const badKey = Object.keys(entry).find((k) => !["text", "context", "recordedAtMs"].includes(k));
        if (badKey || typeof entry.text !== "string" || !entry.text.trim()) {
          return {
            error: {
              code: "runs_request_invalid",
              message: "Each owner quote object must have a non-empty \"text\" and optional \"context\" / \"recordedAtMs\".",
            },
          };
        }
        if (entry.context !== undefined && (typeof entry.context !== "string" || !entry.context.trim())) {
          return { error: { code: "runs_request_invalid", message: "Quote \"context\" must be a non-empty string." } };
        }
        if (entry.recordedAtMs !== undefined && (!Number.isSafeInteger(entry.recordedAtMs) || entry.recordedAtMs < 0)) {
          return { error: { code: "runs_request_invalid", message: "Quote \"recordedAtMs\" must be a nonnegative integer." } };
        }
        ownerQuotes.push({
          text: entry.text,
          ...(entry.context !== undefined ? { context: entry.context } : {}),
          ...(entry.recordedAtMs !== undefined ? { recordedAtMs: entry.recordedAtMs } : {}),
        });
      } else {
        return { error: { code: "runs_request_invalid", message: "Invalid entry in \"ownerQuotes\"." } };
      }
    }
  }
  if (parsed.changeNote !== undefined && (typeof parsed.changeNote !== "string" || !parsed.changeNote.trim())) {
    return {
      error: { code: "runs_request_invalid", message: "Scope JSON \"changeNote\" must be a non-empty string." },
    };
  }
  return {
    card: {
      objective: parsed.objective,
      mayDecide: parsed.mayDecide ?? [],
      mustNotDo: parsed.mustNotDo ?? [],
      ownerQuotes,
      ...(parsed.changeNote !== undefined ? { changeNote: parsed.changeNote } : {}),
    },
  };
}

function applyStringListEdits(current, { replace, add, remove, clear, label }) {
  if (replace !== undefined) return [...replace];
  if (clear) return [];
  let next = [...current];
  if (remove) {
    for (const item of remove) {
      const index = next.indexOf(item);
      if (index === -1) {
        return {
          error: {
            code: "runs_request_invalid",
            message: `Cannot remove ${label} item not present in the current scope card: ${JSON.stringify(item)}.`,
          },
        };
      }
      next.splice(index, 1);
    }
  }
  if (add) next.push(...add);
  return next;
}

function applyQuoteEdits(current, { replace, add, remove, clear, context }) {
  const toInput = (quote) => ({
    text: quote.text,
    ...(quote.context !== undefined ? { context: quote.context } : {}),
    recordedAtMs: quote.recordedAtMs,
  });
  if (replace !== undefined) {
    return replace.map((text) => ({
      text,
      ...(context !== undefined ? { context } : {}),
    }));
  }
  if (clear) return [];
  let next = current.map(toInput);
  if (remove) {
    for (const text of remove) {
      const index = next.findIndex((entry) => entry.text === text);
      if (index === -1) {
        return {
          error: {
            code: "runs_request_invalid",
            message: `Cannot remove owner quote not present in the current scope card: ${JSON.stringify(text)}.`,
          },
        };
      }
      next.splice(index, 1);
    }
  }
  if (add) {
    for (const text of add) {
      next.push({ text, ...(context !== undefined ? { context } : {}) });
    }
  }
  return next;
}

function pushRepeated(args, flag, values) {
  if (!values) return;
  for (const value of values) args.push(flag, value);
}

function exactScopeRetry({ scope, agentId, backendId }) {
  const args = ["runs", "scope", scope.subaction, agentId];
  if (scope.revision !== undefined) args.push("--revision", String(scope.revision));
  if (scope.beforeRevision !== undefined) args.push("--before-revision", String(scope.beforeRevision));
  if (scope.limit !== undefined) args.push("--limit", String(scope.limit));
  if (scope.file !== undefined) args.push("--file", scope.file);
  if (scope.objective !== undefined) args.push("--objective", scope.objective);
  pushRepeated(args, "--may-decide", scope.mayDecide);
  pushRepeated(args, "--add-may-decide", scope.addMayDecide);
  pushRepeated(args, "--remove-may-decide", scope.removeMayDecide);
  if (scope.clearMayDecide) args.push("--clear-may-decide");
  pushRepeated(args, "--must-not-do", scope.mustNotDo);
  pushRepeated(args, "--add-must-not-do", scope.addMustNotDo);
  pushRepeated(args, "--remove-must-not-do", scope.removeMustNotDo);
  if (scope.clearMustNotDo) args.push("--clear-must-not-do");
  pushRepeated(args, "--quote", scope.quote);
  pushRepeated(args, "--add-quote", scope.addQuote);
  pushRepeated(args, "--remove-quote", scope.removeQuote);
  if (scope.clearQuotes) args.push("--clear-quotes");
  if (scope.quoteContext !== undefined) args.push("--quote-context", scope.quoteContext);
  if (scope.note !== undefined) args.push("--note", scope.note);
  if (scope.expectedRevision !== undefined) args.push("--expected-revision", String(scope.expectedRevision));
  if (scope.idempotencyKey !== undefined) args.push("--idempotency-key", scope.idempotencyKey);
  args.push("--backend", backendId);
  return args;
}

export async function collectRunScopeCommand({
  opts,
  base,
  chosenBackend,
  failure,
  resolveBackend,
  requestBackend,
  loadRegistry,
  callerBackend,
  environment = process.env,
  readFile = readFileSync,
}) {
  const scopeOpts = opts.scope;
  const sub = { ...base, ...chosenBackend, subaction: scopeOpts.subaction };
  let backend;
  try {
    backend = await resolveBackend();
    if (!backend?.profile || backend.error) {
      return failure(backendRequestFailure(backend?.error, backend?.profile), sub);
    }
    const registry = loadRegistry();
    let owner = {};
    let agentId;

    if (scopeOpts.selector !== undefined) {
      const resolved = await resolveRunAgent({
        selector: scopeOpts.selector,
        registry,
        backend,
        requestBackend,
        retry: (id) => exactScopeRetry({ scope: scopeOpts, agentId: id, backendId: backend.profile.id }),
      });
      if (resolved.error) return failure(resolved.error, { ...sub, selector: scopeOpts.selector });
      const selected = resolved.run ?? resolved.agent;
      agentId = selected.agentId;
      owner = {
        selector: scopeOpts.selector,
        ...(resolved.run ? { run: selected } : { agent: selected }),
      };
    } else {
      const caller = await callerAgent({
        loadRegistry: () => registry,
        environment,
        ...(callerBackend ? { callerBackend } : {}),
        requestBackend,
      });
      if (caller.agents.length === 1) {
        const self = caller.agents[0];
        agentId = self.id;
        owner = {
          agent: {
            agentId: self.id,
            name: self.name,
            ...(self.displayName ? { givenName: self.displayName } : {}),
            selector: self.displayName ?? self.name ?? self.id,
          },
        };
      } else if (callerClaim(environment) && localBackend(backend)) {
        // Let the local backend resolve the calling agent from its own Session/Agent claim.
        agentId = undefined;
      } else {
        return failure(
          {
            code: "runs_request_invalid",
            message: "Give an agent name or ID (outside an agent session, dure runs scope needs <agent>).",
          },
          sub,
        );
      }
    }

    if (scopeOpts.subaction === "show") {
      const read = await requestAgentScope({
        backend,
        requestBackend,
        agentId,
        revision: scopeOpts.revision,
        environment,
      });
      if (read.error) return failure(read.error, { ...sub, ...owner });
      const resolvedOwner = owner.agent || owner.run
        ? owner
        : { agent: { agentId: read.agentId, selector: read.agentId } };
      return {
        ...sub,
        ok: true,
        ...resolvedOwner,
        ...(scopeOpts.revision !== undefined ? { requestedRevision: scopeOpts.revision } : {}),
        scope: read.scope,
      };
    }

    if (scopeOpts.subaction === "history") {
      const read = await requestAgentScopeHistory({
        backend,
        requestBackend,
        agentId,
        beforeRevision: scopeOpts.beforeRevision,
        limit: scopeOpts.limit,
        environment,
      });
      if (read.error) return failure(read.error, { ...sub, ...owner });
      const resolvedOwner = owner.agent || owner.run
        ? owner
        : { agent: { agentId: read.agentId, selector: read.agentId } };
      return { ...sub, ok: true, ...resolvedOwner, history: read.history };
    }

    // subaction === "set"
    let payload;
    let currentScope;
    if (scopeOpts.file) {
      const loaded = loadScopeFile(scopeOpts.file, readFile);
      if (loaded.error) return failure(loaded.error, { ...sub, ...owner });
      payload = {
        ...loaded.card,
        ...(scopeOpts.note !== undefined ? { changeNote: scopeOpts.note } : {}),
      };
    }

    const needsRead = !scopeOpts.file || scopeOpts.expectedRevision === undefined;
    if (needsRead) {
      const read = await requestAgentScope({ backend, requestBackend, agentId, environment });
      if (read.error) return failure(read.error, { ...sub, ...owner });
      currentScope = read.scope;
    }

    if (!scopeOpts.file) {
      const objective = scopeOpts.objective ?? currentScope?.objective;
      if (!objective || !objective.trim()) {
        return failure(
          {
            code: "runs_request_invalid",
            message: "No scope card exists yet for this agent. Supply --objective TEXT (or --file PATH) to create revision 1.",
          },
          { ...sub, ...owner },
        );
      }
      const mayDecide = applyStringListEdits(currentScope?.mayDecide ?? [], {
        replace: scopeOpts.mayDecide,
        add: scopeOpts.addMayDecide,
        remove: scopeOpts.removeMayDecide,
        clear: scopeOpts.clearMayDecide,
        label: "may-decide",
      });
      if (mayDecide.error) return failure(mayDecide.error, { ...sub, ...owner });
      const mustNotDo = applyStringListEdits(currentScope?.mustNotDo ?? [], {
        replace: scopeOpts.mustNotDo,
        add: scopeOpts.addMustNotDo,
        remove: scopeOpts.removeMustNotDo,
        clear: scopeOpts.clearMustNotDo,
        label: "must-not-do",
      });
      if (mustNotDo.error) return failure(mustNotDo.error, { ...sub, ...owner });
      const ownerQuotes = applyQuoteEdits(currentScope?.ownerQuotes ?? [], {
        replace: scopeOpts.quote,
        add: scopeOpts.addQuote,
        remove: scopeOpts.removeQuote,
        clear: scopeOpts.clearQuotes,
        context: scopeOpts.quoteContext,
      });
      if (ownerQuotes.error) return failure(ownerQuotes.error, { ...sub, ...owner });
      payload = {
        objective,
        mayDecide,
        mustNotDo,
        ownerQuotes,
        ...(scopeOpts.note !== undefined ? { changeNote: scopeOpts.note } : {}),
      };
    }

    const expectedRevision = scopeOpts.expectedRevision ?? currentScope?.revision ?? 0;
    const saved = await requestAgentScopePut({
      backend,
      requestBackend,
      agentId,
      expectedRevision,
      ...(scopeOpts.idempotencyKey !== undefined ? { idempotencyKey: scopeOpts.idempotencyKey } : {}),
      ...payload,
      environment,
      loadRegistry,
      callerBackend,
    });
    if (saved.error) return failure(saved.error, { ...sub, ...owner });
    return { ...sub, ok: true, ...owner, scope: saved.scope };
  } catch (error) {
    return failure(
      isBackendRequestError(error) || !error?.code
        ? backendRequestFailure(error, backend?.profile)
        : { code: error.code, message: error.message },
      sub,
    );
  }
}

export function formatRunScopeCommand(report) {
  const reference = runReference(report);
  if (!report.ok) {
    return withAgentId([
      `${report.error.remoteCode ?? report.error.code}: ${namedMessage(report.error, reference, "Scope request failed")}`,
      ...formatRunCandidates(report.error.candidates, { short: true }),
    ], reference).join("\n");
  }
  if (report.subaction === "history") {
    return withAgentId(formatScopeHistory(report.history, reference), reference).join("\n");
  }
  return withAgentId(
    formatScopeCard(report.scope, reference, { requestedRevision: report.requestedRevision }),
    reference,
  ).join("\n");
}
