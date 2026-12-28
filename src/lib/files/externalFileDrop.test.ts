import { describe, expect, it, vi } from "vitest";
import {
  draftFilesToAdd,
  externalFileDropErrorFromNative,
  isWindowsFilePath,
  MAX_EXTERNAL_DROP_BYTES,
  mediaTypeForFileName,
  needsNativeClipboardFiles,
  pastedFiles,
  preparedFilePaths,
  prepareDroppedFilePayloads,
  type ExternalFileDropError,
} from "./externalFileDrop";

function file(name: string, bytes: number[]): File {
  return new File([new Uint8Array(bytes)], name);
}

describe("external file drop", () => {
  it("encodes files in order without changing their names", async () => {
    await expect(
      prepareDroppedFilePayloads([
        file("hello world.txt", [1, 2]),
        file("한글's.png", [3]),
      ]),
    ).resolves.toEqual([
      { fileName: "hello world.txt", dataB64: "AQI=" },
      { fileName: "한글's.png", dataB64: "Aw==" },
    ]);
  });

  it("rejects an oversized batch before reading any file", async () => {
    const arrayBuffer = vi.fn(async () => new ArrayBuffer(0));
    const files = [
      { name: "first.bin", size: MAX_EXTERNAL_DROP_BYTES, arrayBuffer },
      { name: "second.bin", size: 1, arrayBuffer },
    ];

    await expect(prepareDroppedFilePayloads(files)).rejects.toMatchObject({
      code: "total_too_large",
    } satisfies Partial<ExternalFileDropError>);
    expect(arrayBuffer).not.toHaveBeenCalled();
  });

  it("says a file whose bytes can no longer be read could not be read", async () => {
    const gone = {
      name: "copied.pdf",
      size: 1,
      arrayBuffer: () => Promise.reject(new DOMException("The I/O read operation failed.", "NotReadableError")),
    };
    await expect(prepareDroppedFilePayloads([gone])).rejects.toMatchObject({
      code: "invalid_file",
      fileName: "copied.pdf",
    } satisfies Partial<ExternalFileDropError>);
  });
});

// What the system WebKit puts on a paste event, read on macOS 27 (#2871).
describe("files a paste brings", () => {
  const pdf = file("report.pdf", [1]);
  const picture = file("image.png", [2]);
  const clipboard = (types: string[], files: File[], data: Record<string, string> = {}) => ({
    types,
    files,
    getData: (format: string) => data[format] ?? "",
  });

  it("are the copied files, which WebKit lists only as Files", () => {
    const notes = file("notes.txt", [3]);
    expect(pastedFiles(clipboard(["Files"], [pdf, notes]))).toEqual([pdf, notes]);
    // A picture copied alone, such as a screenshot.
    expect(pastedFiles(clipboard(["Files"], [picture]))).toEqual([picture]);
  });

  it("are a picture copied from a web page, whose only words are its address", () => {
    const address = "https://example.test/shot.png";
    expect(
      pastedFiles(
        clipboard(["Files", "text/uri-list", "text/plain", "text/html"], [picture], {
          "text/uri-list": address,
          "text/plain": address,
          "text/html": `<img src="${address}">`,
        }),
      ),
    ).toEqual([picture]);
  });

  it("are none for words, also when a cell or a web page copies a picture of them", () => {
    expect(pastedFiles(clipboard(["text/plain"], [], { "text/plain": "words" }))).toEqual([]);
    expect(
      pastedFiles(
        clipboard(["Files", "text/plain", "text/html"], [picture], {
          "text/plain": "42",
          "text/html": "<table><tr><td>42</td></tr></table>",
        }),
      ),
    ).toEqual([]);
    expect(pastedFiles(null)).toEqual([]);
  });
});

// What WebKitGTK 2.50.6 puts on a paste event, measured under Xvfb (#3031).
describe("Linux native clipboard fallback", () => {
  const picture = file("image.png", [2]);
  const clipboard = (
    types: string[] | undefined,
    files: File[] = [],
    data: Record<string, string> = {},
  ) => ({
    types,
    files,
    getData: (format: string) => data[format] ?? "",
  });

  it("triggers on Linux for stripped file:// URI lists and image-only clipboards", () => {
    // Nautilus / Dolphin copied file(s): WebKitGTK lists text/uri-list with empty
    // data, and file managers may also expose text/plain with the file path.
    expect(
      needsNativeClipboardFiles(clipboard(["text/uri-list"]), "linux"),
    ).toBe(true);
    expect(
      needsNativeClipboardFiles(
        clipboard(["text/uri-list", "text/plain"], [], {
          "text/plain": "/tmp/report.pdf",
        }),
        "linux",
      ),
    ).toBe(true);
    // Screenshot: WebKitGTK exposes an empty types list.
    expect(needsNativeClipboardFiles(clipboard([]), "linux")).toBe(true);
  });

  it("stays off for words, cells, web links, populated files, and non-Linux desktops", () => {
    expect(
      needsNativeClipboardFiles(
        clipboard(["text/plain"], [], { "text/plain": "hello" }),
        "linux",
      ),
    ).toBe(false);
    expect(
      needsNativeClipboardFiles(
        clipboard(["text/html"], [], { "text/html": "<table><tr><td>42</td></tr></table>" }),
        "linux",
      ),
    ).toBe(false);
    expect(
      needsNativeClipboardFiles(
        clipboard(["text/uri-list", "text/html"], [], {
          "text/uri-list": "https://example.test/shot.png",
        }),
        "linux",
      ),
    ).toBe(false);
    expect(
      needsNativeClipboardFiles(clipboard(["Files"], [picture]), "linux"),
    ).toBe(false);
    expect(
      needsNativeClipboardFiles(clipboard(undefined), "linux"),
    ).toBe(false);
    expect(
      needsNativeClipboardFiles(clipboard(["text/uri-list"]), "macos"),
    ).toBe(false);
    expect(needsNativeClipboardFiles(clipboard([]), "windows")).toBe(false);
  });

  it("maps native clipboard errors and infers media types", () => {
    expect(externalFileDropErrorFromNative("too_many_files")).toMatchObject({
      code: "too_many_files",
    });
    expect(externalFileDropErrorFromNative("total_too_large")).toMatchObject({
      code: "total_too_large",
    });
    expect(
      externalFileDropErrorFromNative("file_too_large:big.pdf"),
    ).toMatchObject({ code: "file_too_large", fileName: "big.pdf" });
    expect(
      externalFileDropErrorFromNative("invalid_file:gone.pdf"),
    ).toMatchObject({ code: "invalid_file", fileName: "gone.pdf" });
    expect(externalFileDropErrorFromNative("unexpected")).toMatchObject({
      code: "invalid_file",
    });
    expect(mediaTypeForFileName("image.png")).toBe("image/png");
    expect(mediaTypeForFileName("report.PDF")).toBe("application/pdf");
    expect(mediaTypeForFileName("README")).toBe("");
    expect(mediaTypeForFileName("foo.constructor")).toBe("");
    expect(mediaTypeForFileName("foo.__proto__")).toBe("");
  });
});

describe("files added to a draft", () => {
  const payload = (fileName: string, bytes = 3) => ({
    fileName,
    dataB64: Buffer.from(new Uint8Array(bytes)).toString("base64"),
  });

  it("keeps the whole draft within what one save takes", () => {
    const four = ["a", "b", "c", "d"].map((name) => payload(`${name}.png`));
    expect(draftFilesToAdd(four, [payload("e.png")])).toHaveLength(1);
    expect(() =>
      draftFilesToAdd(four, [payload("e.png"), payload("f.png")]),
    ).toThrow(
      expect.objectContaining({ code: "too_many_files" }) as unknown as Error,
    );
    // Bytes count as decoded: 50 MiB in all, across pastes.
    const half = MAX_EXTERNAL_DROP_BYTES / 2;
    expect(() =>
      draftFilesToAdd([payload("big.bin", half)], [payload("big2.bin", half + 1)]),
    ).toThrow(
      expect.objectContaining({ code: "total_too_large" }) as unknown as Error,
    );
    expect(
      draftFilesToAdd([payload("big.bin", half)], [payload("big2.bin", half)]),
    ).toHaveLength(1);
    // A file sent already, which goes again as it is, counts by its size.
    expect(() =>
      draftFilesToAdd([{ fileName: "sent.bin", bytes: half }], [payload("big2.bin", half + 1)]),
    ).toThrow(
      expect.objectContaining({ code: "total_too_large" }) as unknown as Error,
    );
    // A file that says its size counts by it, whatever it holds besides.
    const kept = { ...payload("photo.png"), mediaType: "image/png", bytes: 3 };
    expect(draftFilesToAdd([kept], [kept])).toEqual([{ ...kept, fileName: "photo-2.png" }]);
  });

  it("names each added file apart from the draft's others, since a remote save refuses two with one name", () => {
    const added = draftFilesToAdd(
      [payload("pasted-image.png"), payload("pasted-image-2.png")],
      [payload("pasted-image.png"), payload("pasted-image.png"), payload("notes")],
    );
    expect(added.map((file) => file.fileName)).toEqual([
      "pasted-image-3.png",
      "pasted-image-4.png",
      "notes",
    ]);
    // A case-insensitive volume holds one of Notes.txt and notes.txt.
    expect(
      draftFilesToAdd([payload("Notes.txt")], [payload("notes.txt"), payload("NOTES-2.TXT")])
        .map((file) => file.fileName),
    ).toEqual(["notes-2.txt", "NOTES-2-2.TXT"]);
    // Only the last extension moves behind the number.
    expect(
      draftFilesToAdd([payload("logs.tar.gz")], [payload("logs.tar.gz")])[0]
        ?.fileName,
    ).toBe("logs.tar-2.gz");
  });
});

describe("the paths a save answers", () => {
  const windowsPaths = [
    "C:\\Users\\a b\\AppData\\Local\\Temp\\agent-ide-drop-1\\0-shot.png",
    "\\\\?\\C:\\Users\\a\\.dure\\chat-attachments\\native-1\\shot.png",
    "\\\\fileserver\\home\\a\\0-shot.png",
    "\\\\?\\UNC\\fileserver\\home\\a\\0-shot.png",
  ];
  const refused = (value: unknown, from: "this_computer" | "server") => () =>
    preparedFilePaths(value, 1, from);
  const invalid = expect.objectContaining({
    code: "invalid_backend_result",
  }) as unknown as Error;

  it("are this computer's own, a Windows one included (#2521)", () => {
    for (const path of windowsPaths) {
      expect(isWindowsFilePath(path)).toBe(true);
      expect(preparedFilePaths([path], 1, "this_computer")).toEqual([path]);
    }
    expect(preparedFilePaths(["/tmp/a b.png"], 1, "this_computer")).toEqual([
      "/tmp/a b.png",
    ]);
  });

  it("start with / when a server answers", () => {
    expect(preparedFilePaths(["/tmp/a.png"], 1, "server")).toEqual(["/tmp/a.png"]);
    for (const path of windowsPaths) expect(refused([path], "server")).toThrow(invalid);
  });

  it("are refused unless each is one literal absolute path, one per file", () => {
    for (const from of ["this_computer", "server"] as const) {
      for (const value of [
        ["relative/a.png"],
        ["C:relative.png"],
        ["\\\\.\\pipe\\name"],
        ["/tmp/a.png\nexit"],
        ["C:\\a\u007f.png"],
        ["C:\\a\"b.png"],
        [`/${"a".repeat(4096)}`],
        [42],
        [],
        ["/tmp/a.png", "/tmp/b.png"],
        "/tmp/a.png",
      ])
        expect(refused(value, from)).toThrow(invalid);
    }
  });
});
