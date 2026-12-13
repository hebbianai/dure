import { readFileSync, statSync } from "node:fs";
import path from "node:path";
import ts from "typescript";

const MODULE_SUFFIXES = Object.freeze([".mjs", ".js", ".cjs"]);

function isModulePath(relativePath) {
  return MODULE_SUFFIXES.some((suffix) => relativePath.endsWith(suffix));
}

function isRelativeSpecifier(specifier) {
  return specifier.startsWith("./") || specifier.startsWith("../");
}

function isImportMetaUrl(node) {
  return (
    node !== undefined &&
    ts.isPropertyAccessExpression(node) &&
    ts.isMetaProperty(node.expression) &&
    node.expression.keywordToken === ts.SyntaxKind.ImportKeyword &&
    node.name.text === "url"
  );
}

function literalSpecifier(node) {
  return node !== undefined && ts.isStringLiteralLike(node) ? node.text : null;
}

function specifierOf(node) {
  if (
    (ts.isImportDeclaration(node) || ts.isExportDeclaration(node)) &&
    node.moduleSpecifier
  ) {
    return literalSpecifier(node.moduleSpecifier);
  }
  if (
    ts.isCallExpression(node) &&
    node.expression.kind === ts.SyntaxKind.ImportKeyword
  ) {
    return literalSpecifier(node.arguments[0]);
  }
  if (
    ts.isNewExpression(node) &&
    ts.isIdentifier(node.expression) &&
    node.expression.text === "URL" &&
    isImportMetaUrl(node.arguments?.[1])
  ) {
    return literalSpecifier(node.arguments[0]);
  }
  return null;
}

/**
 * Every literal specifier a module names in a static or dynamic import, a
 * re-export or `new URL(<specifier>, import.meta.url)`, as written. Computed
 * specifiers, comments and string contents are not specifiers.
 */
export function moduleSpecifiers(relativePath, source) {
  const parsed = ts.createSourceFile(
    relativePath,
    source,
    ts.ScriptTarget.Latest,
    true,
    ts.ScriptKind.JS,
  );
  if (parsed.parseDiagnostics.length > 0) {
    throw new Error(
      `module syntax invalid: ${relativePath}: ${ts.flattenDiagnosticMessageText(
        parsed.parseDiagnostics[0].messageText,
        " ",
      )}`,
    );
  }
  const specifiers = new Set();
  const visit = (node) => {
    const specifier = specifierOf(node);
    if (specifier !== null) specifiers.add(specifier);
    ts.forEachChild(node, visit);
  };
  visit(parsed);
  return [...specifiers];
}

/**
 * Root-relative files a module loads from its own location: the relative
 * `moduleSpecifiers`. Bare package specifiers are not references.
 */
export function localModuleReferences(relativePath, source) {
  const references = new Set(
    moduleSpecifiers(relativePath, source)
      .filter(isRelativeSpecifier)
      .map((specifier) =>
        path.posix.normalize(
          path.posix.join(path.posix.dirname(relativePath), specifier),
        ),
      ),
  );
  return [...references].sort();
}

function fileKind(root, relativePath) {
  if (relativePath === ".." || relativePath.startsWith("../")) return "missing";
  try {
    return statSync(path.join(root, relativePath)).isDirectory()
      ? "directory"
      : "file";
  } catch (error) {
    if (error?.code === "ENOENT" || error?.code === "ENOTDIR") return "missing";
    throw error;
  }
}

/**
 * Every file under `root` that `roots` load through their local module graph,
 * each with the module that first imports it (`null` for a root). Module
 * roots are followed through `localModuleReferences`; any other root (a JSON
 * contract, a native source) is a file read by path. Directory URLs such as a
 * source root are not files. A reference to a file that does not exist is
 * reported in `missing` with the module naming it.
 */
export function moduleImportClosure(root, roots) {
  const importers = new Map();
  const missing = [];
  const pending = roots.map((relativePath) => ({
    path: relativePath,
    importer: null,
  }));
  while (pending.length > 0) {
    const reference = pending.shift();
    if (importers.has(reference.path)) continue;
    const kind = fileKind(root, reference.path);
    if (kind === "directory") continue;
    if (kind === "missing") {
      missing.push(reference);
      continue;
    }
    importers.set(reference.path, reference.importer);
    if (!isModulePath(reference.path)) continue;
    const source = readFileSync(path.join(root, reference.path), "utf8");
    for (const dependency of localModuleReferences(reference.path, source)) {
      pending.push({ path: dependency, importer: reference.path });
    }
  }
  return { importers, missing };
}

/**
 * Compares a hand-kept payload file list with the import closure of its
 * roots and returns only what disagrees: `missing` references, `unlisted`
 * files the roots load (with their importer), listed files no root reaches
 * (`unreachable`) and `duplicated` list entries. An exact list yields `{}`.
 */
export function payloadClosureDrift(root, { roots, listed }) {
  const { importers, missing } = moduleImportClosure(root, roots);
  const listedSet = new Set(listed);
  const drift = {
    missing,
    unlisted: [...importers.keys()]
      .filter((relativePath) => !listedSet.has(relativePath))
      .sort()
      .map((relativePath) => ({
        path: relativePath,
        importer: importers.get(relativePath),
      })),
    unreachable: [...listedSet]
      .filter((relativePath) => !importers.has(relativePath))
      .sort(),
    duplicated: listed.filter(
      (relativePath, index) => listed.indexOf(relativePath) !== index,
    ),
  };
  return Object.fromEntries(
    Object.entries(drift).filter(([, entries]) => entries.length > 0),
  );
}
