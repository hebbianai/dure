import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import {
  buildPromptWithAttachments,
  cutNoticeMessages,
  openWorkMessage,
  splitPromptAttachments,
  WORK_MESSAGE_FORMS,
  withoutCutNotice,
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
    expect(splitPromptAttachments(agentReply.prompt).replyTo).toEqual(openWorkMessage(agentReply.prompt).replyTo);
    const userReply = work.messages.find(({ prompt }) =>
      prompt.includes('In reply to their own "Wait":\n'),
    );
    expect(openWorkMessage(userReply.prompt)?.replyTo).toEqual({
      whose: "user",
      words: "Wait",
    });
    expect(splitPromptAttachments(userReply.prompt).replyTo).toEqual(openWorkMessage(userReply.prompt).replyTo);
    const plain = work.messages.find(({ prompt }) => !prompt.includes("In reply to "));
    expect(openWorkMessage(plain.prompt)?.replyTo).toBeUndefined();
  });

  it("keeps a redacted quote apart from the reply and its file", () => {
    const own = work.messages.find((message) => message.case === "a reply that quotes the agent's person");
    const prompt = own.prompt.replace('"Wait"', '"The key is [redacted]"') +
      "\nFiles sent with it, on this computer:\n\n- /received/notes.md\n";
    expect(splitPromptAttachments(prompt)).toEqual({
      replyTo: { whose: "user", words: "The key is [redacted]" },
      body: "Hello",
      attachments: [{ path: "/received/notes.md", fileName: "notes.md", received: true }],
    });
  });

  it("recognizes a reply without an excerpt only when the instructions say it answers a message", () => {
    const reply = work.messages.find((message) => message.case === "a reply to a message that cannot be quoted");
    expect(splitPromptAttachments(reply.prompt)).toEqual({
      replyTo: { whose: "unknown", words: null },
      body: "Hello",
      attachments: [],
    });
    const literal = 'In reply to your "Wait":\n> Hello';
    expect(splitPromptAttachments(literal)).toEqual({ body: literal, attachments: [] });
    const direct = work.messages[0].prompt.replace("> Which one?", '> In reply to your "Wait":\n> > Hello');
    expect(splitPromptAttachments(direct)).toEqual({ body: literal, attachments: [] });
  });

  it.each(work.whole)("stays whole: $case", ({ prompt }) => {
    expect(splitPromptAttachments(prompt)).toEqual({ body: prompt, attachments: [] });
  });
});

// Dure's notice of a cut turn that gives the turn's message again (#3633): its
// words are the agent's. The backend's reader of it
// (`dure_app::without_cut_notice`) is held with this one to the table of input
// shown once, which `src/lib/agents/chat/showInputOnce.test.ts` reads.
describe("a message Dure's notice of a cut turn gives again", () => {
  const notice = (message) =>
    `Your last turn was cut off before it finished: Dure restarted this conversation's runtime. Nothing shows that you began on this message, so here it is again:\n\n${message}\n\nIf you had begun on it, check what already happened before you repeat a step that changes something.`;

  it("reads as the message alone, with the files it names", () => {
    expect(withoutCutNotice(notice("Run the tests."))).toBe("Run the tests.");
    const paths = ["/home/ada/before.png", "/home/ada/notes.pdf"];
    const split = splitPromptAttachments(notice(buildPromptWithAttachments("Compare these.", paths)));
    expect(split.body).toBe("Compare these.");
    expect(split.attachments.map(({ path }) => path)).toEqual(paths);
  });

  // Conversations hold the words Dure wrote before one message until #4937.
  it("reads the words written before as the message alone too", () => {
    const before =
      "Your last turn was cut off before it finished: Dure restarted this conversation's runtime. Nothing shows that you began on the message that started it, so here it is again:\n\nRun the tests.\n\nIf you had begun on it, check what already happened before you repeat a step that changes something.";
    expect(withoutCutNotice(before)).toBe("Run the tests.");
    expect(cutNoticeMessages(before)).toEqual(["Run the tests."]);
  });

  const notices = (messages) =>
    `Your last turn was cut off before it finished: Dure restarted this conversation's runtime. Nothing shows that you began on the messages of that turn, so here they are again:\n\n${messages.join("\n\nThe message sent after it:\n\n")}\n\nIf you had begun on them, check what already happened before you repeat a step that changes something.`;

  it("reads the messages of a turn in the order sent, a blank line between two", () => {
    expect(withoutCutNotice(notices(["Run the tests.", "one\n\ntwo", "Then push."]))).toBe(
      "Run the tests.\n\none\n\ntwo\n\nThen push.",
    );
    // The files the last message names are the row's.
    const paths = ["/home/ada/before.png", "/home/ada/notes.pdf"];
    const split = splitPromptAttachments(
      notices(["Run the tests.", buildPromptWithAttachments("Compare these.", paths)]),
    );
    expect(split.body).toBe("Run the tests.\n\nCompare these.");
    expect(split.attachments.map(({ path }) => path)).toEqual(paths);
  });

  // One input is one row, which a view opens as one message: among the
  // messages of a turn, one written in Work stands as its words, as
  // `dure_app::work_message_preview` reads them.
  it.each(work.messages)("reads a message written in Work among them as its words: $case", ({ prompt, preview }) => {
    expect(withoutCutNotice(notices(["Run the tests.", prompt, "Then push."]))).toBe(
      `Run the tests.\n\n${preview}\n\nThen push.`,
    );
    // The notice that gives one message leaves it as it was given.
    expect(withoutCutNotice(notice(prompt))).toBe(prompt);
    // Each as it was first given, for what gives them to an agent.
    expect(cutNoticeMessages(notices(["Run the tests.", prompt, "Then push."]))).toEqual([
      "Run the tests.",
      prompt,
      "Then push.",
    ]);
    expect(cutNoticeMessages(notice(prompt))).toEqual([prompt]);
    expect(cutNoticeMessages(prompt)).toEqual([prompt]);
  });

  it("reads a message the person wrote in Work as that message", () => {
    const { prompt } = work.messages[0];
    expect(splitPromptAttachments(notice(prompt))).toEqual(splitPromptAttachments(prompt));
    expect(openWorkMessage(notice(prompt))).toEqual(openWorkMessage(prompt));
  });

  it("reads a preview cut after the words before the message as far as it goes", () => {
    const whole = notice("Run the tests on every platform.");
    const cut = whole.slice(0, whole.indexOf("Run the tests") + "Run the tests".length);
    expect(withoutCutNotice(cut)).toBe("Run the tests");
    const both = notices(["Run the tests.", "Then push to the branch."]);
    expect(withoutCutNotice(both.slice(0, both.indexOf("Run the") + "Run the".length))).toBe("Run the");
    expect(withoutCutNotice(both.slice(0, both.indexOf("Then push") + "Then push".length))).toBe(
      "Run the tests.\n\nThen push",
    );
  });

  it("takes away only the words Dure writes", () => {
    const whole = notice("Run the tests.");
    const both = notices(["Run the tests.", "Then push."]);
    const line = "Run the tests.\n\nThe message sent after it:\n\nThen push.";
    const others = [
      "Run the tests.",
      // Not at the start.
      ` ${whole}`,
      ` ${both}`,
      // Another word in the words before.
      whole.replace("here it is again", "here it is once more"),
      both.replace("here they are again", "here they are once more"),
      // The words after alone.
      whole.slice(whole.indexOf("Run the tests.")),
      both.slice(both.indexOf("Then push.")),
      // Dure's line between two messages, with no notice around it.
      line,
    ];
    for (const other of others) {
      expect(withoutCutNotice(other)).toBe(other);
      expect(splitPromptAttachments(other).body).toBe(other);
    }
    // In the notice that gives one message, that line is the person's.
    expect(withoutCutNotice(notice(line))).toBe(line);
    // Among the messages of a turn it reads as Dure's, and is not shown.
    expect(withoutCutNotice(notices([line, "Then lint."]))).toBe("Run the tests.\n\nThen push.\n\nThen lint.");
  });
});
