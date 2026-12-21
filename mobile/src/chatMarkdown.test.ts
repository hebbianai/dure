import { describe, expect, it } from "vitest";
import { chatBlocks, chatInline } from "./chatMarkdown";

describe("chatBlocks", () => {
  it("splits paragraphs on blank lines and keeps line breaks inside one", () => {
    expect(chatBlocks("First line\nsecond line\n\nNext paragraph")).toEqual([
      { kind: "paragraph", inline: [{ kind: "text", text: "First line\nsecond line" }] },
      { kind: "paragraph", inline: [{ kind: "text", text: "Next paragraph" }] },
    ]);
  });

  // The desktop reads this as a link to a file (#2908); the body is the same
  // text for every reader, and a reader without the link shows it as written.
  it("leaves a Markdown link to a file the text it was written as", () => {
    const written = "Changed [the parser](src/lib/parser.ts#L12) and [README.md](README.md).";
    expect(chatBlocks(written)).toEqual([{ kind: "paragraph", inline: [{ kind: "text", text: written }] }]);
  });

  it("reads fenced code as code, language and all, without parsing inside it", () => {
    expect(chatBlocks("Run:\n```sh\npnpm test\n- not a list\n```\nDone")).toEqual([
      { kind: "paragraph", inline: [{ kind: "text", text: "Run:" }] },
      { kind: "code", language: "sh", text: "pnpm test\n- not a list" },
      { kind: "paragraph", inline: [{ kind: "text", text: "Done" }] },
    ]);
  });

  it("opens a fence whose info string has more than a language", () => {
    expect(chatBlocks('```ts title="a.ts"\nconst a = 1;\n```\nAfter')).toEqual([
      { kind: "code", language: "ts", text: "const a = 1;" },
      { kind: "paragraph", inline: [{ kind: "text", text: "After" }] },
    ]);
  });

  it("closes a fence only on a line of fence characters", () => {
    const message = [
      "````md",
      "Example:",
      "```python",
      "print(1)",
      "```",
      "````",
      "Done",
    ].join("\n");
    expect(chatBlocks(message)).toEqual([
      { kind: "code", language: "md", text: "Example:\n```python\nprint(1)\n```" },
      { kind: "paragraph", inline: [{ kind: "text", text: "Done" }] },
    ]);
    expect(chatBlocks("```\na\n```python\nb\n```")).toEqual([
      { kind: "code", text: "a\n```python\nb" },
    ]);
  });

  it("closes a tilde fence with tildes, and leaves inline triple backticks as text", () => {
    expect(chatBlocks("~~~\n```\n~~~~")).toEqual([{ kind: "code", text: "```" }]);
    expect(chatBlocks("```inline``` text")).toEqual([
      { kind: "paragraph", inline: [{ kind: "code", text: "inline" }, { kind: "text", text: " text" }] },
    ]);
  });

  it("keeps an unclosed fence as code to the end", () => {
    expect(chatBlocks("```\nhalf")).toEqual([{ kind: "code", text: "half" }]);
  });

  it("groups list items, ordered or not, with indented continuations", () => {
    expect(chatBlocks("- one\n- two\n  more\n\n3. three\n4) four")).toEqual([
      {
        kind: "list",
        ordered: false,
        start: 1,
        items: [[{ kind: "text", text: "one" }], [{ kind: "text", text: "two\nmore" }]],
      },
      {
        kind: "list",
        ordered: true,
        start: 3,
        items: [[{ kind: "text", text: "three" }], [{ kind: "text", text: "four" }]],
      },
    ]);
  });

  it("draws a heading as a bold line", () => {
    expect(chatBlocks("## Summary\nAll good")).toEqual([
      { kind: "paragraph", inline: [{ kind: "strong", text: "Summary" }] },
      { kind: "paragraph", inline: [{ kind: "text", text: "All good" }] },
    ]);
  });

  it("leaves HTML as the text it is", () => {
    expect(chatBlocks("<img src=x onerror=alert(1)>")).toEqual([
      { kind: "paragraph", inline: [{ kind: "text", text: "<img src=x onerror=alert(1)>" }] },
    ]);
  });
});

describe("chatInline", () => {
  it("reads inline code and bold", () => {
    expect(chatInline("Use `pnpm test` and **then** lint")).toEqual([
      { kind: "text", text: "Use " },
      { kind: "code", text: "pnpm test" },
      { kind: "text", text: " and " },
      { kind: "strong", text: "then" },
      { kind: "text", text: " lint" },
    ]);
  });

  it("reads emphasis, but never inside a word", () => {
    expect(chatInline("It is _done_ and *checked*.")).toEqual([
      { kind: "text", text: "It is " },
      { kind: "em", text: "done" },
      { kind: "text", text: " and " },
      { kind: "em", text: "checked" },
      { kind: "text", text: "." },
    ]);
    expect(chatInline("call snake_case_name or 2 * 3 * 4")).toEqual([
      { kind: "text", text: "call snake_case_name or 2 * 3 * 4" },
    ]);
  });

  it("reads a link to the web, and leaves any other address as text", () => {
    expect(chatInline("See [the policy](https://example.com/policy).")).toEqual([
      { kind: "text", text: "See " },
      { kind: "link", text: "the policy", url: "https://example.com/policy" },
      { kind: "text", text: "." },
    ]);
    for (const other of ["[x](javascript:alert(1))", "[mail](mailto:a@b.c)", "[file](/etc/passwd)", "[x]( https://a.b)"]) {
      expect(chatInline(other)).toEqual([{ kind: "text", text: other }]);
    }
  });

  it("keeps unmatched markers and dunder names as text", () => {
    expect(chatInline("a `b and **c")).toEqual([{ kind: "text", text: "a `b and **c" }]);
    expect(chatInline("call __init__ here")).toEqual([
      { kind: "text", text: "call __init__ here" },
    ]);
  });
});
