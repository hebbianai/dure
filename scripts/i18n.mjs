#!/usr/bin/env node
// pnpm i18n:add [--phone] [--file <English file>] <id> "<English text>"
// pnpm i18n:remove [--phone] <id>
//
// A contributor adds UI text in English only. `add` writes the entry into the
// English file that holds the ID's nearest neighbours and lists the ID in
// pending-translations.json, which the coverage gate accepts in place of the
// other languages until a maintainer translates it. `remove` deletes an ID
// nothing uses any more from every language and from the pending list.
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join, relative, resolve, sep } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { parseArgs } from "node:util";
import { SEMANTIC_ID } from "../src/lib/ui/catalogMessage.ts";
import {
  DESKTOP_CATALOGS,
  englishFiles,
  inCatalogFile,
  PHONE_CATALOGS,
  pendingFile,
  pendingText,
  placeFor,
  readEnglishIds,
  readPending,
  translationFile,
  withEntry,
  withoutEntry,
} from "../src/test/catalogFiles.ts";

const USAGE = `Usage:
  pnpm i18n:add [--phone] [--file <English file>] <id> "<English text>"
  pnpm i18n:remove [--phone] <id>

add      Write <id> into the English file that holds its nearest neighbours
         and list it in pending-translations.json. The app shows the English
         text in every language until a maintainer translates it.
remove   Delete <id> from every language and from the pending list.
--phone  Edit the phone app's catalogs (mobile/src/locales).
--file   The English file for an ID whose first segment no file has yet.`;

function read(repo, file) {
  return readFileSync(join(repo, file), "utf8");
}

/** Writes every planned file, only once every edit has been worked out. */
function writeAll(repo, edits) {
  for (const [file, text] of edits) writeFileSync(join(repo, file), text);
}

/** A path as the catalogs name it: relative to the repository, with "/". */
function repoPath(repo, file) {
  return relative(repo, resolve(repo, file.replaceAll("\\", "/"))).split(sep).join("/");
}

/** Adds `id` in English and lists it as waiting for its translations. */
export function addText(repo, set, id, english, file) {
  if (!SEMANTIC_ID.test(id)) {
    throw new Error(
      `"${id}" is not a semantic ID. Use dotted lowerCamel segments named after the feature, such as agents.heldPrompts.send.`,
    );
  }
  if (!english.trim()) throw new Error("Give the English text after the ID.");
  const files = readEnglishIds(repo, set);
  for (const [path, ids] of files) {
    if (ids.includes(id)) {
      throw new Error(`${id} is already in ${path}. Change its English there.`);
    }
  }
  const choices = () => [...files.keys()].map((path) => `  ${path}`).join("\n");
  const named = file === undefined ? undefined : repoPath(repo, file);
  if (named !== undefined && !files.has(named)) {
    throw new Error(`${file} is not an English catalog file. Choose one of:\n${choices()}`);
  }
  // With one English file (the phone's), every ID belongs in it.
  const only = files.size === 1 ? [...files.keys()][0] : undefined;
  const chosen = named ?? only;
  const place = placeFor(
    id,
    chosen === undefined ? files : new Map([[chosen, files.get(chosen)]]),
  );
  const target = chosen ?? place?.file;
  if (target === undefined) {
    throw new Error(
      `No English file has an ID that starts with "${id.split(".")[0]}." yet. Name one with --file:\n${choices()}`,
    );
  }
  writeAll(repo, [
    [target, inCatalogFile(target, () => withEntry(read(repo, target), id, english, place?.after))],
    [pendingFile(set), pendingText([...readPending(repo, set), id])],
  ]);
  return `Added ${id} to ${target} and listed it in ${pendingFile(set)}. The app shows the English text in every language until a maintainer translates it.`;
}

/** Deletes `id` from every language's catalog and from the pending list. */
export function removeText(repo, set, id) {
  const edits = [];
  for (const english of englishFiles(repo, set)) {
    const copies = set.languages.map((language) => translationFile(set, english, language));
    for (const file of [english, ...copies]) {
      if (!existsSync(join(repo, file))) continue;
      const text = read(repo, file);
      const without = inCatalogFile(file, () => withoutEntry(text, id));
      if (without !== text) edits.push([file, without]);
    }
  }
  const pending = readPending(repo, set);
  if (pending.includes(id)) {
    edits.push([pendingFile(set), pendingText(pending.filter((other) => other !== id))]);
  }
  if (edits.length === 0) throw new Error(`No catalog has ${id}.`);
  writeAll(repo, edits);
  return `Removed ${id} from:\n${edits.map(([file]) => `  ${file}`).join("\n")}`;
}

/** Runs one command line against the catalogs under `repo`. */
export function runI18n(args, repo) {
  const { values, positionals } = parseArgs({
    args,
    allowPositionals: true,
    options: { phone: { type: "boolean" }, file: { type: "string" } },
  });
  const [command, id, english, ...extra] = positionals;
  const set = values.phone ? PHONE_CATALOGS : DESKTOP_CATALOGS;
  if (command === "add" && id !== undefined && english !== undefined && extra.length === 0) {
    return addText(repo, set, id, english, values.file);
  }
  if (command === "remove" && id !== undefined && english === undefined && !values.file) {
    return removeText(repo, set, id);
  }
  throw new Error(USAGE);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    console.log(runI18n(process.argv.slice(2), fileURLToPath(new URL("..", import.meta.url))));
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
