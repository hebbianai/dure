// The one place scripts and tests ask the TypeScript compiler to parse or
// transpile a file. TypeScript 7 is a native program: `typescript/sync` starts
// it once per process and asks it, and `typescript/ast`, here as `ts`, has the
// node types and their guards. Scripts take both from here, so that one with
// older packages says what to do.
export const ts = await import("typescript/ast").catch(needsInstall);
const { NodeFlags, ScriptTarget, SyntaxKind } = ts;
const { API, flattenDiagnosticMessage, ModuleKind } = await import("typescript/sync").catch(needsInstall);

/** An older TypeScript has neither module, and Node's own error names no remedy. */
function needsInstall(cause) {
  if (!["ERR_MODULE_NOT_FOUND", "ERR_PACKAGE_PATH_NOT_EXPORTED"].includes(cause.code)) throw cause;
  throw new Error("This checkout has an older TypeScript or none: run `pnpm install --frozen-lockfile`.");
}

let started;
// The compiler ends with this process and does not keep it running.
const compiler = () => (started ??= new API());

/** The syntax tree of `text`, in the language of `fileName`'s extension unless `scriptKind` says otherwise. */
export function parseSource(fileName, text, scriptKind) {
  const retained = compiler().createSourceFile(fileName, text, { scriptKind });
  // The tree is already in this process; only the compiler's copy goes.
  retained.dispose();
  return retained.sourceFile;
}

/**
 * Visits the children of `node` until `visit` returns something truthy, and
 * returns that. In JavaScript the compiler also makes type nodes from JSDoc
 * comments. They are not code the file runs, so they are left out.
 */
export function forEachChild(node, visit) {
  return node.forEachChild((child) => (child.flags & NodeFlags.Reparsed ? undefined : visit(child)));
}

export function isStringLiteralLike(node) {
  return node.kind === SyntaxKind.StringLiteral || node.kind === SyntaxKind.NoSubstitutionTemplateLiteral;
}

/** What is wrong with the syntax of a JavaScript file, on one line, or null when it parses. */
export function syntaxErrorOf(fileName, text) {
  const { diagnostics } = compiler().transpileModule(text, {
    fileName,
    reportDiagnostics: true,
    compilerOptions: { allowJs: true },
  });
  return diagnostics?.length ? flattenDiagnosticMessage(diagnostics[0], " ") : null;
}

/** `text` as an ES2022 module without its types. */
export function transpileSource(fileName, text) {
  return compiler().transpileModule(text, {
    fileName,
    compilerOptions: { target: ScriptTarget.ES2022, module: ModuleKind.ESNext },
  }).outputText;
}
