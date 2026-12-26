import type { Node, NoSubstitutionTemplateLiteral, ScriptKind, SourceFile, StringLiteral } from "typescript/ast";

/** The node types and their guards. */
export * as ts from "typescript/ast";

/** The syntax tree of `text`, in the language of `fileName`'s extension unless `scriptKind` says otherwise. */
export function parseSource(fileName: string, text: string, scriptKind?: ScriptKind): SourceFile;
/** Visits the children of `node` until `visit` returns something truthy, without the nodes made from JSDoc. */
export function forEachChild<T>(node: Node, visit: (child: Node) => T): T | undefined;
export function isStringLiteralLike(node: Node): node is StringLiteral | NoSubstitutionTemplateLiteral;
/** What is wrong with the syntax of a JavaScript file, on one line, or null when it parses. */
export function syntaxErrorOf(fileName: string, text: string): string | null;
/** `text` as an ES2022 module without its types. */
export function transpileSource(fileName: string, text: string): string;
