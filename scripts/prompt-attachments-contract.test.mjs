import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import {
  buildPromptWithAttachments,
  splitPromptAttachments,
} from "../cli/lib/contracts/prompt-attachments.mjs";

// The Rust copy (dure-provider-transcript's prompt_attachments) reads the same
// table: the backend's phone hub writes a phone's pictures in the format the
// desktop composers, the CLI and the phone read, and names a message's
// attached pictures by it (#1749).
const vectors = JSON.parse(
  readFileSync(new URL("../crates/dure-app/testdata/prompt-attachments-v1.json", import.meta.url), "utf8"),
);

describe("a prompt with attached files", () => {
  it("reads the shared table", () => {
    expect(vectors.schemaVersion).toBe(1);
    expect(vectors.cases.length).toBeGreaterThan(0);
  });

  it.each(vectors.cases)("$case", ({ text, paths, prompt }) => {
    expect(buildPromptWithAttachments(text, paths)).toBe(prompt);
    const split = splitPromptAttachments(prompt);
    expect(split.attachments.map(({ path }) => path)).toEqual(paths);
    expect(split.body).toBe(paths.length === 0 ? prompt : text.trim());
  });

  it.each(vectors.splits)("reads: $case", ({ prompt, body, paths }) => {
    const split = splitPromptAttachments(prompt);
    expect(split.body).toBe(body);
    expect(split.attachments.map(({ path }) => path)).toEqual(paths);
  });
});
