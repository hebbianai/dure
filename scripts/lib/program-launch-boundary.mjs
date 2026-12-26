import { existsSync, readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import * as ts from "typescript/ast";
import { moduleSpecifiers } from "./module-import-closure.mjs";
import { forEachChild, isStringLiteralLike, parseSource } from "./typescript-source.mjs";

// Each shipped JavaScript package starts every program through its one owner:
// the CLI's runs every program by its full path, the Claude driver's only by
// an absolute path it names. Tests do not ship and are not read.
const PACKAGES = [
  { folder: "cli", owner: "cli/lib/program-launch.mjs" },
  {
    folder: "crates/dure-app/control-plane/provider-drivers/claude",
    owner: "crates/dure-app/control-plane/provider-drivers/claude/program-launch.mjs",
  },
];
const PROCESS_MODULES = new Set(["child_process", "node:child_process"]);
const NODE_MODULE = new Set(["module", "node:module"]);
const NODE_PROCESS = new Set(["process", "node:process"]);
// Members of `process` that load Node's built-ins or native code around an import.
const PROCESS_LOADERS = new Set(["binding", "_linkedBinding", "getBuiltinModule", "dlopen"]);
// Of those, the names that count wherever they appear.
const LOADER_NAMES = new Set(["_linkedBinding", "getBuiltinModule", "dlopen"]);
const MODULE = /\.[cm]?js$/u;
const TEST = /\.test\.[cm]?js$/u;

/** The modules below `folder`, tests left out; none where a repository has no such folder. */
function modulesBelow(root, folder) {
  if (!existsSync(path.join(root, folder))) return [];
  const pending = [folder];
  const modules = [];
  while (pending.length > 0) {
    const current = pending.pop();
    for (const entry of readdirSync(path.join(root, current), { withFileTypes: true })) {
      const relativePath = path.posix.join(current, entry.name);
      if (entry.isDirectory() && entry.name !== "node_modules") pending.push(relativePath);
      else if (entry.isFile() && MODULE.test(entry.name) && !TEST.test(entry.name)) {
        modules.push(relativePath);
      }
    }
  }
  return modules.sort();
}

const literalText = (node) => (node && isStringLiteralLike(node) ? node.text : undefined);

/**
 * How a module reaches child_process, or Node's built-ins around an import,
 * if it does:
 * - an import, re-export, `require` or literal dynamic import of
 *   child_process;
 * - `node:module` other than `createRequire`, whose result may only resolve
 *   (`require.resolve`), never load;
 * - `process.binding`, `_linkedBinding`, `getBuiltinModule` or `dlopen`, by a
 *   property, an index, destructuring or a `node:process` import, and any
 *   computed index of `process`.
 */
function processReach(relativePath, source) {
  if (moduleSpecifiers(relativePath, source).some((specifier) => PROCESS_MODULES.has(specifier))) {
    return "child_process";
  }
  const file = parseSource(relativePath, source, ts.ScriptKind.JS);
  const processNames = new Set(["process"]);
  const resolvers = new Set();
  const isProcess = (node) =>
    (ts.isIdentifier(node) && processNames.has(node.text)) ||
    (ts.isPropertyAccessExpression(node) &&
      node.name.text === "process" &&
      ts.isIdentifier(node.expression) &&
      ["globalThis", "global"].includes(node.expression.text));
  let reach = null;

  const importReach = (node) => {
    const specifier = literalText(node.moduleSpecifier);
    if (!NODE_MODULE.has(specifier) && !NODE_PROCESS.has(specifier)) return null;
    const clause = ts.isImportDeclaration(node) ? node.importClause : undefined;
    const named = clause?.namedBindings && ts.isNamedImports(clause.namedBindings) ? clause.namedBindings : null;
    if (NODE_MODULE.has(specifier)) {
      // Only `createRequire` under its own name, whose result is checked below.
      const onlyCreateRequire =
        clause &&
        !clause.name &&
        named?.elements.every((element) => !element.propertyName && element.name.text === "createRequire");
      return onlyCreateRequire ? null : "node:module";
    }
    if (!clause) return "node:process";
    if (clause.name) processNames.add(clause.name.text);
    if (clause.namedBindings && ts.isNamespaceImport(clause.namedBindings)) {
      processNames.add(clause.namedBindings.name.text);
    }
    const loader = named?.elements
      .map((element) => (element.propertyName ?? element.name).text)
      .find((name) => PROCESS_LOADERS.has(name));
    return loader ? `process.${loader}` : null;
  };

  const visit = (node) => {
    if (reach) return;
    if (ts.isImportDeclaration(node) || ts.isExportDeclaration(node)) {
      reach = importReach(node);
      return;
    }
    if (ts.isCallExpression(node) && node.expression.kind === ts.SyntaxKind.ImportKeyword) {
      const specifier = literalText(node.arguments[0]);
      if (NODE_MODULE.has(specifier)) reach = "node:module";
      else if (NODE_PROCESS.has(specifier)) reach = "node:process";
    } else if (ts.isCallExpression(node) && ts.isIdentifier(node.expression) && node.expression.text === "require") {
      if (PROCESS_MODULES.has(literalText(node.arguments[0]))) reach = "child_process";
    } else if (ts.isIdentifier(node) && LOADER_NAMES.has(node.text)) {
      reach = node.text;
    } else if (ts.isIdentifier(node) && node.text === "createRequire") {
      const call = node.parent;
      const declaration = call?.parent;
      if (
        ts.isCallExpression(call) &&
        call.expression === node &&
        ts.isVariableDeclaration(declaration) &&
        ts.isIdentifier(declaration.name)
      ) {
        resolvers.add(declaration.name.text);
      } else if (!ts.isImportSpecifier(node.parent)) {
        reach = "createRequire";
      }
    } else if (ts.isPropertyAccessExpression(node) && isProcess(node.expression)) {
      if (PROCESS_LOADERS.has(node.name.text)) reach = `process.${node.name.text}`;
    } else if (ts.isElementAccessExpression(node) && isProcess(node.expression)) {
      const member = literalText(node.argumentExpression);
      if (member === undefined) reach = "process[…]";
      else if (PROCESS_LOADERS.has(member)) reach = `process.${member}`;
    } else if (
      ts.isVariableDeclaration(node) &&
      ts.isObjectBindingPattern(node.name) &&
      node.initializer &&
      isProcess(node.initializer)
    ) {
      const loader = node.name.elements
        .map((element) => element.propertyName ?? element.name)
        .map((name) => (ts.isIdentifier(name) || isStringLiteralLike(name) ? name.text : "[…]"))
        .find((name) => PROCESS_LOADERS.has(name) || name === "[…]");
      if (loader) reach = `process.${loader}`;
    }
    if (!reach) forEachChild(node, visit);
  };
  visit(file);
  if (reach || resolvers.size === 0) return reach;
  // A `createRequire` result may only resolve: `require.resolve(...)`.
  const loads = (node) => {
    if (
      ts.isIdentifier(node) &&
      resolvers.has(node.text) &&
      !(ts.isVariableDeclaration(node.parent) && node.parent.name === node) &&
      !(ts.isPropertyAccessExpression(node.parent) && node.parent.expression === node && node.parent.name.text === "resolve")
    ) {
      return true;
    }
    return forEachChild(node, loads) ?? false;
  };
  return loads(file) ? "createRequire" : null;
}

/** Shipped modules other than their package's owner that reach child_process,
 * or Node's built-ins around an import. A computed import specifier is not
 * read. */
export function programLaunchBoundaryViolations(root) {
  return PACKAGES.flatMap(({ folder, owner }) =>
    modulesBelow(root, folder)
      .filter((relativePath) => relativePath !== owner)
      .flatMap((relativePath) => {
        const reach = processReach(relativePath, readFileSync(path.join(root, relativePath), "utf8"));
        return reach ? [`${relativePath} uses ${reach}; start programs through ${owner}`] : [];
      }),
  );
}
