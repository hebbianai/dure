import {
  copyFileSync, lstatSync, readdirSync, readFileSync, renameSync, rmSync, symlinkSync,
} from "node:fs";
import { basename, dirname, join, resolve } from "node:path";

/** Whether the installation is one for Windows. A person has no right to make
 * a symbolic link there, a name in use can't be replaced, and a virus scanner
 * holds new files open for a moment. */
export const WINDOWS = process.platform === "win32";

/** The file name of a program. */
export const programName = (name) => (WINDOWS ? `${name}.exe` : name);

const HELD = new Set(["EACCES", "EBUSY", "EPERM"]);
const HELD_WAIT_MS = 5_000;

function present(pathname) {
  try {
    return lstatSync(pathname);
  } catch (error) {
    if (error?.code === "ENOENT") return null;
    throw error;
  }
}

/** `renameSync`, which on Windows waits for a program that still looks at the
 * files, as a virus scanner does. */
export function moveInstalled(from, to) {
  const deadline = Date.now() + HELD_WAIT_MS;
  for (;;) {
    try {
      renameSync(from, to);
      return;
    } catch (error) {
      if (!WINDOWS || !HELD.has(error?.code) || Date.now() >= deadline) throw error;
      Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 50);
    }
  }
}

/** Moves `next` to `pathname` after what stands there went to `aside`, if that
 * is given. A move that fails leaves what stood there. */
function replaceMovedAside(next, pathname, aside) {
  if (aside) moveInstalled(pathname, aside);
  try {
    moveInstalled(next, pathname);
  } catch (error) {
    if (aside) moveInstalled(aside, pathname);
    throw error;
  }
}

const previousPointer = (pointer) => join(dirname(pointer), `.${basename(pointer)}-previous`);

/** Points `pointer` at the folder `target`, which is relative to it. macOS and
 * Linux replace the link in one step. Windows has junctions, and one of those
 * is moved aside first: `restoreFolderPointer` undoes a change that stopped in
 * between, and `dure.exe` waits for one that is under way. */
export function pointAtFolder(target, pointer) {
  const next = join(dirname(pointer), `.dure-link-${process.pid}-${basename(pointer)}`);
  rmSync(next, { force: true });
  if (!WINDOWS) {
    symlinkSync(target, next);
    renameSync(next, pointer);
    return;
  }
  const previous = previousPointer(pointer);
  symlinkSync(resolve(dirname(pointer), target), next, "junction");
  const installed = present(pointer);
  if (installed && !installed.isSymbolicLink()) throw new Error("refusing unsafe Dure CLI pointer");
  if (installed) rmSync(previous, { force: true });
  replaceMovedAside(next, pointer, installed && previous);
  rmSync(previous, { force: true });
}

/** Puts back what `pointAtFolder` had moved aside when it was stopped. */
export function restoreFolderPointer(pointer) {
  const previous = previousPointer(pointer);
  if (WINDOWS && !present(pointer) && present(previous)) moveInstalled(previous, pointer);
}

const ASIDE = /^\.dure-old-\d+-(\d+)\.exe$/u;

/** The programs `installProgram` moved aside in `directory`, latest first. */
const movedAside = (directory) =>
  readdirSync(directory)
    .filter((name) => ASIDE.test(name))
    .sort((a, b) => Number(ASIDE.exec(b)[1]) - Number(ASIDE.exec(a)[1]))
    .map((name) => join(directory, name));

/** Puts the program `source` at `pathname` on Windows. One that runs, as an
 * agent's `dure` may for hours, is moved aside and goes with a later update.
 * An update that stopped in between is undone first. */
export function installProgram(source, pathname) {
  const directory = dirname(pathname);
  const [latest] = movedAside(directory);
  if (latest && !present(pathname)) moveInstalled(latest, pathname);
  for (const old of movedAside(directory)) {
    try {
      rmSync(old);
    } catch {
      // It still runs.
    }
  }
  const installed = present(pathname);
  if (installed) {
    if (!installed.isFile()) throw new Error("refusing unsafe Dure CLI command");
    if (readFileSync(pathname).equals(readFileSync(source))) return;
  }
  const next = join(directory, `.dure-command-${process.pid}.tmp`);
  copyFileSync(source, next);
  const aside = join(directory, `.dure-old-${process.pid}-${Date.now()}.exe`);
  replaceMovedAside(next, pathname, installed && aside);
}
