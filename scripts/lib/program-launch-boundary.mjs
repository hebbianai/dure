import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import ts from "typescript";
import { moduleSpecifiers } from "./module-import-closure.mjs";

// The CLI payload starts every program through one module, which runs every
// program by its full path on Windows.
const OWNER = "cli/lib/program-launch.mjs";
const PROCESS_MODULES = new Set(["child_process", "node:child_process"]);
// Ways to reach Node's built-ins, or its process bindings, around an import.
const BUILTIN_LOADERS = new Set(["createRequire", "getBuiltinModule", "_linkedBinding"]);
const MODULE = /\.[cm]?js$/u;

function modulesBelow(root, folder) {
  const pending = [folder];
  const modules = [];
  while (pending.length > 0) {
    const current = pending.pop();
    for (const entry of readdirSync(path.join(root, current), { withFileTypes: true })) {
      const relativePath = path.posix.join(current, entry.name);
      if (entry.isDirectory() && entry.name !== "node_modules") pending.push(relativePath);
      else if (entry.isFile() && MODULE.test(entry.name)) modules.push(relativePath);
    }
  }
  return modules.sort();
}

function isProcessBinding(node) {
  return (
    ts.isPropertyAccessExpression(node) &&
    node.name.text === "binding" &&
    ts.isIdentifier(node.expression) &&
    node.expression.text === "process"
  );
}

function isRequireOfProcessModule(node) {
  if (!ts.isCallExpression(node) || !ts.isIdentifier(node.expression)) return false;
  const [specifier] = node.arguments;
  return (
    node.expression.text === "require" &&
    specifier !== undefined &&
    ts.isStringLiteralLike(specifier) &&
    PROCESS_MODULES.has(specifier.text)
  );
}

/** How a module reaches child_process other than through the owner, if it does. */
function processReach(relativePath, source) {
  if (moduleSpecifiers(relativePath, source).some((specifier) => PROCESS_MODULES.has(specifier))) {
    return "child_process";
  }
  let reach = null;
  const visit = (node) => {
    if (reach) return;
    if (ts.isIdentifier(node) && BUILTIN_LOADERS.has(node.text)) reach = node.text;
    else if (isProcessBinding(node)) reach = "process.binding";
    else if (isRequireOfProcessModule(node)) reach = "child_process";
    else ts.forEachChild(node, visit);
  };
  visit(ts.createSourceFile(relativePath, source, ts.ScriptTarget.Latest, true, ts.ScriptKind.JS));
  return reach;
}

/** CLI modules other than the owner that load child_process or reach Node's
 * built-ins around an import. A computed import specifier is not read. */
export function programLaunchBoundaryViolations(root) {
  return modulesBelow(root, "cli")
    .filter((relativePath) => relativePath !== OWNER)
    .flatMap((relativePath) => {
      const reach = processReach(relativePath, readFileSync(path.join(root, relativePath), "utf8"));
      return reach ? [`${relativePath} uses ${reach}; start programs through ${OWNER}`] : [];
    });
}
