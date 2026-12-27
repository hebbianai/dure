import { readText } from "@tauri-apps/plugin-clipboard-manager";
import {
  type DroppedFileLike,
  type DroppedFilePayload,
  externalFileDropErrorFromNative,
  needsNativeClipboardFiles,
  pastedFiles,
} from "@/lib/files/externalFileDrop";
import { readClipboardFiles } from "@/lib/ipc";
import {
  prepareTerminalFileDrop,
  quoteTerminalFilePath,
} from "./terminalFileDrop";

interface TerminalClipboardPasteOptions {
  /** Saves pasted files or pictures where the session's shell opens them and
   * answers their checked paths, as a drop does (`terminalFileDrop`). */
  prepareFiles: (files: DroppedFilePayload[]) => Promise<string[]>;
  canForwardText(): boolean;
  refreshControlState(): void;
  /** Structured terminals leave bracketed-paste encoding to the Host. */
  textPasteEncoding?: "client" | "host";
  bracketedPasteMode(): boolean;
  forwardUserInput(data: string): Promise<void>;
  onError(error: unknown): void;
}

/**
 * Normalize newlines to terminal carriage returns and wrap bracketed paste
 * payloads with the standard terminal control sequences.
 */
export function preparePasteText(
  text: string,
  bracketedPasteMode: boolean,
): string {
  const normalized = text.replace(/\r?\n/g, "\r");
  return bracketedPasteMode
    ? `\x1b[200~${normalized}\x1b[201~`
    : normalized;
}

function normalizePastedFile(file: File): DroppedFileLike {
  if (file.name || !file.type.startsWith("image/")) return file;
  const ext = (file.type.split("/")[1] ?? "png").split("+")[0] || "png";
  return {
    name: `pasted-image.${ext}`,
    size: file.size,
    arrayBuffer: () => file.arrayBuffer(),
  };
}

/**
 * Keep paste-event lifetime handling out of TerminalView. Copied files and
 * pictures follow the same `pastedFiles` intake as message boxes (with Linux
 * WebKitGTK falling back to `readClipboardFiles` when the event hides copied
 * files or screenshots). Plain text comes straight from the paste event,
 * falling back to `readText()` when the event carries no `text/plain` (such as
 * HTML-only spreadsheet cells on Linux WebKitGTK).
 */
export function createTerminalClipboardPasteHandler(
  options: TerminalClipboardPasteOptions,
) {
  const forwardText = async (text: string) => {
    if (!text || !options.canForwardText()) return;
    await options.forwardUserInput(
      options.textPasteEncoding === "host"
        ? text
        : preparePasteText(text, options.bracketedPasteMode()),
    );
  };

  const forwardSavedFiles = async (payloads: DroppedFilePayload[]) => {
    if (!options.canForwardText()) return;
    const paths = await options.prepareFiles(payloads);
    if (!options.canForwardText()) return;
    await options.forwardUserInput(
      `${paths.map(quoteTerminalFilePath).join(" ")} `,
    );
  };

  return (event: ClipboardEvent) => {
    const clipboard = event.clipboardData;
    if (!clipboard) return;
    event.preventDefault();
    event.stopImmediatePropagation();

    // clipboardData becomes invalid when the handler returns.
    const files = pastedFiles(clipboard);
    const nativeFiles = files.length === 0 && needsNativeClipboardFiles(clipboard);
    const eventText = clipboard.getData("text/plain");
    const forwardable = options.canForwardText();
    if (forwardable) options.refreshControlState();
    if (!forwardable) return;

    if (files.length > 0) {
      void prepareTerminalFileDrop(files.map(normalizePastedFile), {
        prepareFiles: options.prepareFiles,
      })
        .then(async (input) => {
          if (!options.canForwardText()) return;
          await options.forwardUserInput(input);
        })
        .catch(options.onError);
      return;
    }

    if (nativeFiles) {
      void readClipboardFiles()
        .then(
          async (payloads) => {
            if (payloads.length > 0) {
              await forwardSavedFiles(payloads);
              return;
            }
            const clipboardText =
              eventText || (await readText().catch(() => null));
            if (clipboardText) await forwardText(clipboardText);
          },
          (error) => {
            throw externalFileDropErrorFromNative(error);
          },
        )
        .catch(options.onError);
      return;
    }

    if (eventText) {
      void forwardText(eventText).catch(options.onError);
      return;
    }

    void readText()
      .catch(() => null)
      .then((clipboardText) => {
        if (clipboardText) return forwardText(clipboardText);
      })
      .catch(options.onError);
  };
}
