import { describe, expect, it, vi } from "vitest";
import {
  draftFilesToAdd,
  MAX_EXTERNAL_DROP_BYTES,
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
