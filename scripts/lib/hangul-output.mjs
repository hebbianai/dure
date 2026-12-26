// Finds Korean where a contributor reads it in the repository's tooling.
//
// Tooling source (scripts and the CLI) holds no Korean string at all, so
// whatever it prints, throws or passes to a helper is English. Tests and QA
// clients send and compare Korean on purpose (IME input, pasted text, file
// names), so in them only what a person reads counts: printed output, thrown
// error text, test titles and assertion messages. Comments are never read.
//
// `OUTPUT_ONLY` says which files are tests or QA clients. In them, the places
// that count as output are the rows of JS_SINKS and the statement starts of
// LINE_SINK. To cover another kind of output, add a row there.
//
// The architecture fitness gate reads Korean test titles in src/ and mobile/src/
// through koreanTestTitles, so both trees share one idea of a test title.

import fs from "node:fs";
import path from "node:path";
import * as ts from "typescript/ast";
import { forEachChild, isStringLiteralLike, parseSource } from "./typescript-source.mjs";

/** Hangul syllables, jamo and compatibility jamo. */
const HANGUL = /[\u1100-\u11FF\u3130-\u318F\uA960-\uA97F\uAC00-\uD7FF]/u;

/** Directories that are checked, relative to the repository root. */
export const HANGUL_OUTPUT_ROOTS = Object.freeze(["scripts", "cli"]);

/** Path segments whose files are data: test fixtures and translation catalogs. */
const DATA_DIRECTORIES = new Set(["fixtures", "locales", "node_modules"]);

/** Tests and QA clients, whose Korean may be data. */
const OUTPUT_ONLY = /(?:^|\/)scripts\/qa\/|\.test\.[^/]+$/;

const TOOLING_STRING = "string in tooling source";
const TEST_TITLE_SINK = "test title";

const ALL = Symbol("all arguments");

const TEST_FUNCTIONS = new Set(["describe", "it", "suite", "test"]);

// A test runner modifier that takes an argument returns the titled function:
// `test.each(table)("title", fn)`. The bare modifiers chain on the name.
const TEST_TITLE =
  /^(?:describe|it|suite|test)(?:\.(?:concurrent|fails|only|sequential|shuffle|skip|todo)|\.(?:each|extend|for|runIf|skipIf)\(\))*$/;

/**
 * Calls whose arguments a person reads, in tests and QA clients. `callee`
 * matches the call's dotted name (`test.each(...)` reads as `test.each()`),
 * `arguments` lists the argument positions that are output. An error a test
 * builds as input (`mockRejectedValue(new Error(...))`) is data; one it
 * throws is output, through the `throw` statement.
 */
const JS_SINKS = Object.freeze([
  { sink: "console output", callee: /^console\.(?:debug|error|info|log|trace|warn)$/, arguments: ALL },
  { sink: "stream write", callee: /(?:^|\.)(?:stderr|stdout)\.write$/, arguments: ALL },
  // Only a title written in the call is read, not one held in a variable or
  // filled in from a table row (`it.each(rows)("$name")`).
  { sink: TEST_TITLE_SINK, callee: TEST_TITLE, arguments: [0] },
  // node:assert's message comes after the value(s) it checks.
  { sink: "assertion message", callee: /^assert(?:\.ok)?$/, arguments: [1] },
  { sink: "assertion message", callee: /^expect(?:\.soft)?$/, arguments: [1] },
  { sink: "assertion message", callee: /^assert\.fail$/, arguments: [0] },
  {
    sink: "assertion message",
    callee:
      /^assert\.(?:deepEqual|deepStrictEqual|doesNotMatch|equal|match|notDeepEqual|notDeepStrictEqual|notEqual|notStrictEqual|partialDeepStrictEqual|strictEqual)$/,
    arguments: [2],
  },
  // `assert.throws(fn, [expected], [message])`: a string in the second place
  // is the message, anything else there is what the error must match.
  {
    sink: "assertion message",
    callee: /^assert\.(?:doesNotReject|doesNotThrow|rejects|throws)$/,
    arguments: [1, 2],
    stringsOnly: true,
  },
]);

function dottedName(expression) {
  if (ts.isIdentifier(expression)) return expression.text;
  if (ts.isPropertyAccessExpression(expression)) {
    return `${dottedName(expression.expression)}.${expression.name.text}`;
  }
  if (ts.isCallExpression(expression)) return `${dottedName(expression.expression)}()`;
  if (ts.isTaggedTemplateExpression(expression)) return `${dottedName(expression.tag)}()`;
  return "";
}

function isText(node) {
  return (
    isStringLiteralLike(node) ||
    ts.isTemplateHead(node) ||
    ts.isTemplateMiddle(node) ||
    ts.isTemplateTail(node)
  );
}

function isStringExpression(node) {
  return isStringLiteralLike(node) || ts.isTemplateExpression(node);
}

function bindingNames(name) {
  if (ts.isIdentifier(name)) return [name.text];
  return name.elements.flatMap((element) =>
    ts.isOmittedExpression(element) ? [] : bindingNames(element.name),
  );
}

/**
 * Names in this file that stand for a test function: `const macosTest =
 * it.skipIf(...)`, or what a helper that is handed `test` returns
 * (`const { fixtureTest } = concurrentTests(test, 2)`).
 */
function testAliases(tree) {
  const aliases = new Set();
  const visit = (node) => {
    const value = ts.isVariableDeclaration(node) ? node.initializer : undefined;
    if (
      value &&
      (TEST_TITLE.test(dottedName(value)) ||
        (ts.isCallExpression(value) &&
          value.arguments.some((argument) => ts.isIdentifier(argument) && TEST_FUNCTIONS.has(argument.text))))
    ) {
      for (const name of bindingNames(node.name)) aliases.add(name);
    }
    forEachChild(node, visit);
  };
  visit(tree);
  return aliases;
}

function calleeName(expression, aliases) {
  const name = dottedName(expression);
  const root = name.match(/^[^.(]+/)?.[0];
  return root && aliases.has(root) ? `test${name.slice(root.length)}` : name;
}

function outputArguments(node, aliases) {
  if (ts.isThrowStatement(node)) return { sink: "error text", nodes: [node.expression] };
  if (!ts.isCallExpression(node)) return null;
  const name = calleeName(node.expression, aliases);
  const rule = JS_SINKS.find(({ callee }) => callee.test(name));
  if (!rule) return null;
  const given = node.arguments;
  const nodes = (rule.arguments === ALL ? given : rule.arguments.map((index) => given[index]))
    .filter(Boolean)
    .filter((argument) => !rule.stringsOnly || isStringExpression(argument));
  return { sink: rule.sink, nodes };
}

function javascriptFindings(source, file, kind) {
  const tree = parseSource(file, source, kind);
  // Position -> { sink, text }. A literal inside two sinks counts once.
  const texts = new Map();
  // In a test, what a callback inside the output compares is not itself
  // output, so the walk stops at functions there.
  const collect = (node, sink, enters = (child) => !ts.isFunctionLike(child)) => {
    if (isText(node) && HANGUL.test(node.text)) {
      const position = node.getStart(tree);
      if (!texts.has(position)) texts.set(position, { sink, text: node.text });
    }
    forEachChild(node, (child) => {
      if (enters(child)) collect(child, sink, enters);
    });
  };
  if (OUTPUT_ONLY.test(file)) {
    const aliases = testAliases(tree);
    const visit = (node) => {
      const output = outputArguments(node, aliases);
      if (output) for (const argument of output.nodes) collect(argument, output.sink);
      forEachChild(node, visit);
    };
    visit(tree);
  } else {
    collect(tree, TOOLING_STRING, () => true);
  }
  // One finding per line and sink: a template's pieces read as one message.
  const findings = new Map();
  for (const [position, { sink, text }] of [...texts].sort(([left], [right]) => left - right)) {
    const line = tree.getLineAndCharacterOfPosition(position).line + 1;
    const key = `${line} ${sink}`;
    const finding = findings.get(key);
    if (finding) finding.text += ` … ${text}`;
    else findings.set(key, { file, line, sink, text });
  }
  return [...findings.values()];
}

/**
 * Shell, Python and PowerShell output: a statement that starts, or follows a
 * `;`, `&&`, `||`, `{`, `(`, `then`, `do` or `else`, with one of these.
 */
const LINE_SINK =
  /(?:^|[;&|{(]|\b(?:do|else|then)\b)\s*(?:assert|die|echo|fail|print|printf|raise|sys\.exit|(?:sys\.)?std(?:err|out)\.write|throw|Write-(?:Error|Host|Output|Warning))\b/m;

/**
 * One line without its `#` comment, and how far it opens parentheses and
 * square brackets (braces open shell blocks, not continued statements). Quotes
 * are followed within the line only, which is enough to keep a `#` or a
 * bracket inside a string from counting.
 */
function scanLine(line) {
  let quote = null;
  let depth = 0;
  for (let index = 0; index < line.length; index += 1) {
    const character = line[index];
    if (quote) {
      if (character === "\\") index += 1;
      else if (character === quote) quote = null;
    } else if (character === '"' || character === "'") {
      quote = character;
    } else if (character === "#" && (index === 0 || /\s/.test(line[index - 1]))) {
      return { code: line.slice(0, index), depth };
    } else if (character === "(" || character === "[") {
      depth += 1;
    } else if (character === ")" || character === "]") {
      depth -= 1;
    }
  }
  return { code: line, depth };
}

/** Logical statements: a line continued by a trailing `\` or an open bracket. */
function statements(source) {
  const result = [];
  let current = null;
  source.split("\n").forEach((line, index) => {
    const { code, depth } = scanLine(line);
    if (current) {
      current.code += `\n${code}`;
      current.depth += depth;
    } else {
      current = { line: index + 1, code, depth };
    }
    if (current.depth <= 0 && !/\\\s*$/.test(code)) {
      result.push(current);
      current = null;
    }
  });
  if (current) result.push(current);
  return result;
}

function lineFindings(source, file) {
  if (!HANGUL.test(source)) return [];
  const outputOnly = OUTPUT_ONLY.test(file);
  return statements(source).flatMap(({ line, code }) =>
    HANGUL.test(code) && (!outputOnly || LINE_SINK.test(code))
      ? [{
          file,
          line,
          sink: outputOnly ? "shell or Python output" : TOOLING_STRING,
          text: code.trim().replace(/\s*\n\s*/g, " "),
        }]
      : [],
  );
}

// A string holds Korean only through a Korean character or a `\u` escape, so a
// file with neither is not parsed.
const javascript = (kind) => (source, file) =>
  HANGUL.test(source) || source.includes("\\u") ? javascriptFindings(source, file, kind) : [];

/** How each kind of source file is read, by extension. */
const READERS = Object.freeze({
  ".cjs": javascript(ts.ScriptKind.JS),
  ".js": javascript(ts.ScriptKind.JS),
  ".jsx": javascript(ts.ScriptKind.JSX),
  ".mjs": javascript(ts.ScriptKind.JS),
  ".cts": javascript(ts.ScriptKind.TS),
  ".mts": javascript(ts.ScriptKind.TS),
  ".ts": javascript(ts.ScriptKind.TS),
  ".tsx": javascript(ts.ScriptKind.TSX),
  ".ps1": lineFindings,
  ".py": lineFindings,
  ".sh": lineFindings,
});

function readerFor(file) {
  const extension = path.extname(file);
  return Object.hasOwn(READERS, extension) ? READERS[extension] : null;
}

/** The Korean a contributor would read in one source file. */
export function hangulOutputFindings(source, file) {
  return readerFor(file)?.(source, file) ?? [];
}

/** The Korean test titles in one source file, one finding per title line. */
export function koreanTestTitles(source, file) {
  return hangulOutputFindings(source, file).filter(({ sink }) => sink === TEST_TITLE_SINK);
}

function* sourceFiles(directory) {
  for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
    if (DATA_DIRECTORIES.has(entry.name)) continue;
    const full = path.join(directory, entry.name);
    if (entry.isDirectory()) yield* sourceFiles(full);
    else if (entry.isFile()) yield full;
  }
}

/** Every finding under HANGUL_OUTPUT_ROOTS, with repository-relative paths. */
export function scanHangulOutput(repositoryRoot) {
  let files = 0;
  const findings = [];
  for (const root of HANGUL_OUTPUT_ROOTS) {
    for (const full of sourceFiles(path.join(repositoryRoot, root))) {
      const file = path.relative(repositoryRoot, full).split(path.sep).join("/");
      const read = readerFor(file);
      if (!read) continue;
      files += 1;
      findings.push(...read(fs.readFileSync(full, "utf8"), file));
    }
  }
  return { files, findings };
}
