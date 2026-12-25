import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import {
  buildPromptWithAttachments,
  openWorkMessage,
  splitPromptAttachments,
  WORK_MESSAGE_FORMS,
  writeWorkMessage,
} from "../cli/lib/contracts/prompt-attachments.mjs";

// The Rust copy (dure-provider-transcript's prompt_attachments) reads the same
// table: the backend's phone hub writes a phone's pictures in the format the
// desktop composers, the CLI and the phone read, and names a message's
// attached pictures by it (#1749).
const vectors = JSON.parse(
  readFileSync(new URL("../crates/dure-app/testdata/prompt-attachments-v1.json", import.meta.url), "utf8"),
);

// The reader every phone and server ran before it took both words (#3910), as
// it was written then: one word, the lines from the last one up.
function earlierReader(prompt) {
  const taken = [];
  for (const line of prompt.split("\n").reverse()) {
    const match = /^Read the attached image \d+ before starting: ((?:\/|[A-Za-z]:[\\/]|\\\\).+)$/.exec(line);
    if (!match) break;
    taken.unshift(match[1]);
  }
  return taken;
}

describe("a prompt with attached files", () => {
  it("reads the shared table", () => {
    expect(vectors.schemaVersion).toBe(1);
    expect(vectors.cases.length).toBeGreaterThan(0);
  });

  it.each(vectors.cases)("$case", ({ text, paths, prompt, written = paths, earlierReader: takes }) => {
    expect(buildPromptWithAttachments(text, paths)).toBe(prompt);
    const split = splitPromptAttachments(prompt);
    expect(split.attachments.map(({ path }) => path)).toEqual(written);
    expect(split.body).toBe(paths.length === 0 ? prompt : text.trim());
    // A reader that has not updated takes every line of a message or none.
    expect(["all", "none"]).toContain(takes);
    expect(earlierReader(prompt)).toEqual(takes === "all" ? written : []);
  });

  it.each(vectors.splits)("reads: $case", ({ prompt, body, paths }) => {
    const split = splitPromptAttachments(prompt);
    expect(split.body).toBe(body);
    expect(split.attachments.map(({ path }) => path)).toEqual(paths);
  });

  it("extracts file names from Windows drive, UNC, and Unix paths", () => {
    const prompt = buildPromptWithAttachments("look", [
      "C:\\Users\\a b\\.dure\\chat-attachments\\s1\\shot 1.png",
      "\\\\server\\share\\.dure\\shot 2.jpg",
      "/home/a/my\\shot 3.png",
    ]);
    expect(splitPromptAttachments(prompt).attachments.map(({ fileName }) => fileName)).toEqual([
      "shot 1.png",
      "shot 2.jpg",
      "my\\shot 3.png",
    ]);
  });
});

// A message the person wrote in Work reaches a Chat agent with Dure's
// instructions around it (#3559). The backend's own reader of it
// (`dure_app::work_message_preview`) is held to the same table.
const work = JSON.parse(
  readFileSync(new URL("../crates/dure-app/testdata/work-message-v1.json", import.meta.url), "utf8"),
);

describe("a message the person wrote in Work", () => {
  it("reads the shared table", () => {
    expect(work.schemaVersion).toBe(1);
    expect(work.messages.length).toBeGreaterThan(0);
    expect(work.whole.length).toBeGreaterThan(0);
  });

  it("knows every form the backend knows", () => {
    const forms = readFileSync(
      new URL("../crates/dure-app/src/work_message_forms.txt", import.meta.url),
      "utf8",
    );
    expect(WORK_MESSAGE_FORMS).toEqual(forms.trimEnd().split("\n"));
  });

  it.each(work.messages)("is the person's words and files: $case", ({ prompt, body, files }) => {
    const split = splitPromptAttachments(prompt);
    expect(split.body).toBe(body);
    expect(split.attachments.map(({ path }) => path)).toEqual(files);
    expect(split.attachments.every(({ received }) => received === true)).toBe(true);
  });

  // The backend ends its last line and writes none after it; the others are
  // previews, cut short.
  it.each(work.messages.filter(({ prompt }) => /[^\n]\n$/.test(prompt)))(
    "opens and is written back word for word: $case",
    ({ prompt }) => {
      const message = openWorkMessage(prompt);
      const paths = message.attachments.map(({ path }) => path);
      expect(writeWorkMessage({ ...message, paths })).toBe(prompt);
    },
  );

  it("extracts the quoted reply target while preserving instructions round-trip", () => {
    const agentReply = work.messages.find(({ prompt }) =>
      prompt.includes('In reply to your "The release can go out tomorrow":\n'),
    );
    expect(openWorkMessage(agentReply.prompt)?.replyTo).toEqual({
      whose: "agent",
      words: "The release can go out tomorrow",
    });
    const userReply = work.messages.find(({ prompt }) =>
      prompt.includes('In reply to their own "Wait":\n'),
    );
    expect(openWorkMessage(userReply.prompt)?.replyTo).toEqual({
      whose: "user",
      words: "Wait",
    });
    const plain = work.messages.find(({ prompt }) => !prompt.includes("In reply to "));
    expect(openWorkMessage(plain.prompt)?.replyTo).toBeUndefined();
  });

  it.each(work.whole)("stays whole: $case", ({ prompt }) => {
    expect(splitPromptAttachments(prompt)).toEqual({ body: prompt, attachments: [] });
  });
});
