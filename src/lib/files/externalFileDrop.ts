import { bytesToBase64 } from "@/lib/platform/base64";
import {
  type DesktopPlatform,
  detectDesktopPlatform,
} from "@/lib/workspace/desktop/desktopPlatform";

export const MAX_EXTERNAL_DROP_FILES = 5;
export const MAX_EXTERNAL_DROP_BYTES = 50 * 1024 * 1024;

export type ExternalFileDropErrorCode =
  | "too_many_files"
  | "file_too_large"
  | "total_too_large"
  | "invalid_file"
  | "invalid_backend_result";

export class ExternalFileDropError extends Error {
  constructor(
    readonly code: ExternalFileDropErrorCode,
    readonly fileName?: string,
  ) {
    super(code);
    this.name = "ExternalFileDropError";
  }
}

export interface DroppedFileLike {
  readonly name: string;
  readonly size: number;
  arrayBuffer(): Promise<ArrayBuffer>;
}

export interface DroppedFilePayload {
  fileName: string;
  dataB64: string;
}

function validateDroppedFiles(files: readonly DroppedFileLike[]): void {
  if (files.length === 0) throw new ExternalFileDropError("invalid_file");
  if (files.length > MAX_EXTERNAL_DROP_FILES) {
    throw new ExternalFileDropError("too_many_files");
  }

  let totalBytes = 0;
  for (const file of files) {
    if (!file.name || !Number.isSafeInteger(file.size) || file.size < 0) {
      throw new ExternalFileDropError("invalid_file", file.name);
    }
    if (file.size > MAX_EXTERNAL_DROP_BYTES) {
      throw new ExternalFileDropError("file_too_large", file.name);
    }
    totalBytes += file.size;
    if (totalBytes > MAX_EXTERNAL_DROP_BYTES) {
      throw new ExternalFileDropError("total_too_large");
    }
  }
}

export async function prepareDroppedFilePayloads(
  filesLike: ArrayLike<DroppedFileLike>,
): Promise<DroppedFilePayload[]> {
  const files = Array.from(filesLike);
  validateDroppedFiles(files);
  const payloads: DroppedFilePayload[] = [];
  let totalBytes = 0;

  for (const file of files) {
    // A pasted file can name one the system has removed since, such as one
    // in its shared clipboard folder.
    const bytes = new Uint8Array(
      await file.arrayBuffer().catch(() => {
        throw new ExternalFileDropError("invalid_file", file.name);
      }),
    );
    if (bytes.byteLength > MAX_EXTERNAL_DROP_BYTES) {
      throw new ExternalFileDropError("file_too_large", file.name);
    }
    totalBytes += bytes.byteLength;
    if (totalBytes > MAX_EXTERNAL_DROP_BYTES) {
      throw new ExternalFileDropError("total_too_large");
    }
    payloads.push({ fileName: file.name, dataB64: bytesToBase64(bytes) });
  }

  return payloads;
}

/** A file a draft holds, counted by its size (`bytes`) where it says one,
 * else by its bytes read in (`dataB64`). A file sent already, which goes
 * again as it is, says only its size. */
export type DraftFile = { fileName: string } & (
  | { dataB64: string }
  | { bytes: number }
);

/** The files a draft that already holds `current` takes from `added`. One
 * send saves the whole draft at once, so the draft as a whole stays within
 * what one save takes (MAX_EXTERNAL_DROP_FILES, MAX_EXTERNAL_DROP_BYTES),
 * however many pastes and drops built it. Each added file gets a name no
 * other file in the draft has, ignoring case (`notes-2.txt`): one message's
 * files are saved in one directory, which refuses two with one name, and on
 * a case-insensitive volume `Notes.txt` and `notes.txt` are one name. */
export function draftFilesToAdd<Added extends DraftFile>(
  current: readonly DraftFile[],
  added: readonly Added[],
): Added[] {
  if (current.length + added.length > MAX_EXTERNAL_DROP_FILES) {
    throw new ExternalFileDropError("too_many_files");
  }
  const bytes = [...current, ...added].reduce(
    (total, file) => total + draftFileBytes(file),
    0,
  );
  if (bytes > MAX_EXTERNAL_DROP_BYTES) {
    throw new ExternalFileDropError("total_too_large");
  }
  const names = new Set(current.map((file) => file.fileName.toLowerCase()));
  return added.map((file) => {
    const fileName = unusedFileName(file.fileName, names);
    names.add(fileName.toLowerCase());
    return fileName === file.fileName ? file : { ...file, fileName };
  });
}

/** A draft file's size: as it says, or its read bytes as decoded. */
export function draftFileBytes(file: DraftFile): number {
  if ("bytes" in file) return file.bytes;
  const { dataB64 } = file;
  const padding = dataB64.endsWith("==") ? 2 : dataB64.endsWith("=") ? 1 : 0;
  return (dataB64.length / 4) * 3 - padding;
}

/** `name`, or the first `name-N` (the number before its last extension)
 * that `taken`, a set of lowercased names, does not hold. */
function unusedFileName(name: string, taken: ReadonlySet<string>): string {
  if (!taken.has(name.toLowerCase())) return name;
  const dot = name.lastIndexOf(".");
  const [stem, extension] =
    dot > 0 ? [name.slice(0, dot), name.slice(dot)] : [name, ""];
  for (let number = 2; ; number++) {
    const candidate = `${stem}-${number}${extension}`;
    if (!taken.has(candidate.toLowerCase())) return candidate;
  }
}

export function isExternalFileDrag(dataTransfer: DataTransfer | null): boolean {
  return Boolean(dataTransfer && Array.from(dataTransfer.types).includes("Files"));
}

/** The files a paste brings, as a drop of them would: the clipboard's files,
 * unless it carries words too. A spreadsheet cell or a web page is copied
 * with a picture of its words, and is words. A picture copied from a web
 * page carries its own address as its words, and is a picture. None for a
 * paste of words, which the field inserts itself. WebKit lists a copied
 * file only as `Files`, its contents in `files`; the text it would insert
 * in its place is the file's name or its path, which can be in a folder the
 * system empties on its own. */
export function pastedFiles(
  clipboard: {
    readonly files?: ArrayLike<File>;
    readonly types?: readonly string[];
    getData(format: string): string;
  } | null,
): File[] {
  if (!clipboard?.files || clipboard.files.length === 0) return [];
  const words = clipboard.types?.includes("text/plain")
    ? clipboard.getData("text/plain").trim()
    : "";
  if (words && words !== clipboard.getData("text/uri-list").trim()) return [];
  return Array.from(clipboard.files);
}

/** Whether a paste event on Linux WebKitGTK hid copied files or a screenshot
 * from `clipboardData.files`, so the app reads them from GTK's clipboard
 * instead (#3031). Measured on webkit2gtk-4.1 2.50.6: copied files leave
 * `text/uri-list` in `types` with stripped empty `getData("text/uri-list")`,
 * and image-only clipboards (screenshots) leave `types` empty. Plain text,
 * links and spreadsheet cells carry non-empty types/data and stay untouched. */
export function needsNativeClipboardFiles(
  clipboard: {
    readonly files?: ArrayLike<File>;
    readonly types?: readonly string[];
    getData(format: string): string;
  } | null,
  platform: DesktopPlatform = detectDesktopPlatform(),
): boolean {
  if (platform !== "linux" || !clipboard?.types) return false;
  if (clipboard.files && clipboard.files.length > 0) return false;
  const types = Array.from(clipboard.types);
  // Check stripped file:// URI lists before text/plain: Linux file managers
  // often populate both text/uri-list and text/plain with the file path.
  if (
    types.includes("text/uri-list") &&
    !clipboard.getData("text/uri-list").trim()
  ) {
    return true;
  }
  if (clipboard.getData("text/plain")) return false;
  return types.length === 0;
}

/** Maps a native clipboard file-read failure (`read_clipboard_files`) into an
 * `ExternalFileDropError` so callers show the same translated reason as a
 * dropped file. */
export function externalFileDropErrorFromNative(
  error: unknown,
): ExternalFileDropError {
  if (error instanceof ExternalFileDropError) return error;
  const text = error instanceof Error ? error.message : String(error);
  if (text === "too_many_files") {
    return new ExternalFileDropError("too_many_files");
  }
  if (text === "total_too_large") {
    return new ExternalFileDropError("total_too_large");
  }
  if (text.startsWith("file_too_large:")) {
    return new ExternalFileDropError(
      "file_too_large",
      text.slice("file_too_large:".length) || undefined,
    );
  }
  if (text.startsWith("invalid_file:")) {
    return new ExternalFileDropError(
      "invalid_file",
      text.slice("invalid_file:".length) || undefined,
    );
  }
  return new ExternalFileDropError("invalid_file");
}

const FILE_MEDIA_TYPES: ReadonlyMap<string, string> = new Map([
  ["png", "image/png"],
  ["jpg", "image/jpeg"],
  ["jpeg", "image/jpeg"],
  ["gif", "image/gif"],
  ["webp", "image/webp"],
  ["svg", "image/svg+xml"],
  ["bmp", "image/bmp"],
  ["pdf", "application/pdf"],
  ["txt", "text/plain"],
  ["md", "text/markdown"],
  ["json", "application/json"],
  ["csv", "text/csv"],
]);

/** Best-effort MIME type from a file's extension for native clipboard payloads
 * that arrive without a browser `File` wrapper. */
export function mediaTypeForFileName(fileName: string): string {
  const dot = fileName.lastIndexOf(".");
  if (dot < 0 || dot === fileName.length - 1) return "";
  return FILE_MEDIA_TYPES.get(fileName.slice(dot + 1).toLowerCase()) ?? "";
}

export function describeExternalFileDropError(
  error: unknown,
  t: (
    key: string,
    vars?: Record<string, string | number>,
  ) => string,
): string {
  if (!(error instanceof ExternalFileDropError))
    return error instanceof Error ? error.message : String(error);
  switch (error.code) {
    case "too_many_files":
      return t("files.transfer.tooManyFiles");
    case "file_too_large":
      return t("files.transfer.fileTooLarge", {
        name: error.fileName || "-",
      });
    case "total_too_large":
      return t("files.transfer.totalTooLarge");
    case "invalid_file":
      return t("files.transfer.infoUnreadable");
    case "invalid_backend_result":
      return t("files.transfer.prepareInvalid");
  }
}

/** Who answers with the paths of saved files. This computer names them in its
 * own form, and also names the copies its Hmux made on the server its
 * terminal runs SSH to, which are POSIX paths. A server is a POSIX computer:
 * an SSH Host, or the computer a phone reaches. */
type SavedPathsFrom = "this_computer" | "server";

/** An absolute Windows path in a form Windows saves a file under: on a drive
 * (`C:\…`) or a share (`\\server\share\…`), each also in its long form
 * (`\\?\C:\…`, `\\?\UNC\server\share\…`). */
const WINDOWS_ABSOLUTE_PATH =
  /^(?:(?:\\\\\?\\)?[A-Za-z]:\\|\\\\\?\\UNC\\[^\\]+\\[^\\]+|\\\\[^\\?.][^\\]*\\[^\\]+)/i;

/** Whether `path` is an absolute Windows path rather than a POSIX one. */
export function isWindowsFilePath(path: string): boolean {
  return WINDOWS_ABSOLUTE_PATH.test(path);
}

/** Whether `path` stays one literal file reference when typed into a
 * terminal or appended to an agent's prompt. A server's path must start with
 * `/`. This computer's may also be a Windows one without a `"`: Windows
 * allows none in a name, and no quoting that both Windows shells read could
 * keep one. */
function isLiteralFilePath(path: unknown, from: SavedPathsFrom): boolean {
  return (
    typeof path === "string" &&
    (path.startsWith("/") ||
      (from === "this_computer" &&
        isWindowsFilePath(path) &&
        !path.includes('"'))) &&
    path.length <= 4096 &&
    Array.from(path).every(
      (character) =>
        character.charCodeAt(0) > 0x1f && character.charCodeAt(0) !== 0x7f,
    )
  );
}

/** The paths a save answered, `count` of them, one per file it was given,
 * each a literal file reference (`isLiteralFilePath`). */
export function preparedFilePaths(
  value: unknown,
  count: number,
  from: SavedPathsFrom,
): string[] {
  if (
    !Array.isArray(value) ||
    value.length !== count ||
    !value.every((path) => isLiteralFilePath(path, from))
  )
    throw new ExternalFileDropError("invalid_backend_result");
  return value;
}
