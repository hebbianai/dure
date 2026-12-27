import { readText } from "@tauri-apps/plugin-clipboard-manager";
import {
  type DroppedFileLike,
  type DroppedFilePayload,
  pastedFiles,
} from "@/lib/files/externalFileDrop";
import { readClipboardImage } from "@/lib/ipc";
import { bytesToBase64 } from "@/lib/platform/base64";
import {
  preparePasteText,
  resolvePaste,
} from "@/lib/platform/clipboardImagePaste";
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
 * Keep native clipboard resolution and paste-event lifetime handling out of
 * TerminalView. Copied files follow the same `pastedFiles` intake as message
 * boxes so the file itself (not its icon or bare name) is saved and typed;
 * otherwise WKWebView's event snapshot can be stale, so the app-process
 * pasteboard remains authoritative while the event bytes are a fallback.
 */
export function createTerminalClipboardPasteHandler(
  options: TerminalClipboardPasteOptions,
) {
  return (event: ClipboardEvent) => {
    const clipboard = event.clipboardData;
    if (!clipboard) return;
    event.preventDefault();
    event.stopImmediatePropagation();

    // clipboardData becomes invalid when the handler returns.
    const files = pastedFiles(clipboard);
    const rejectedFilesAsWords =
      Boolean(clipboard.files?.length) && files.length === 0;
    const imageItem = Array.from(clipboard.items).find((item) =>
      item.type.startsWith("image/"),
    );
    const eventImage = imageItem?.getAsFile() ?? null;
    const eventExt = (imageItem?.type.split("/")[1] ?? "png").split("+")[0];
    const eventText = clipboard.getData("text/plain");
    const forwardable = options.canForwardText();
    if (forwardable) options.refreshControlState();

    if (files.length > 0) {
      if (!forwardable) return;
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

    void resolvePaste({
      readClipboardImage: rejectedFilesAsWords
        ? async () => null
        : readClipboardImage,
      readClipboardText: () => readText(),
      readEventImage:
        !rejectedFilesAsWords && eventImage
          ? async () => ({
              dataB64: bytesToBase64(
                new Uint8Array(await eventImage.arrayBuffer()),
              ),
              ext: eventExt,
            })
          : null,
      eventText,
    })
      .then(async (resolved) => {
        if (!resolved) return;
        if (resolved.kind === "text") {
          if (!forwardable) return;
          await options.forwardUserInput(
            options.textPasteEncoding === "host"
              ? resolved.text
              : preparePasteText(
                  resolved.text,
                  options.bracketedPasteMode(),
                ),
          );
          return;
        }
        const { dataB64, ext } = resolved;
        if (!forwardable) return;
        const paths = await options.prepareFiles([
          { fileName: `pasted-image.${ext}`, dataB64 },
        ]);
        await options.forwardUserInput(
          `${paths.map(quoteTerminalFilePath).join(" ")} `,
        );
      })
      .catch(options.onError);
  };
}
