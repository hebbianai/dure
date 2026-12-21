import { describe, expect, it } from "vitest";
import {
  ignoreRules,
  isCheckedDocument,
  isIgnored,
  localFileReferences,
  publicDocAssetProblems,
} from "./public-doc-assets.mjs";

const fence = "```";

// The rules docs/public/.mintignore holds today.
const mintignore = `# This directory is the complete public publishing boundary.
README.md
drafts/
internal/
*.draft.mdx
# Product figures use HTML. Keep historical captures out of the published site.
images/*
!images/gradients
videos/*
`;

const files = [
  "README.md",
  "docs.json",
  "en/introduction.mdx",
  "en/install.mdx",
  "drafts/next.mdx",
  "en/plan.draft.mdx",
  "images/workspace-overview.png",
  "images/gradients/brix-01.png",
  "images/gradients/brix-02.png",
  "videos/worktree-launch.webm",
  "logo/dure-light.svg",
  "files/guide.pdf",
  "en/diagram.svg",
  "snippets/app-capture.jsx",
  "snippets/captures/README.md",
];

const problemsFor = (documents) => publicDocAssetProblems({ documents, files, mintignore });

describe("ignoreRules and isIgnored", () => {
  const rules = ignoreRules(mintignore);

  it("leaves out the files .mintignore names at any depth or under its anchor", () => {
    expect(isIgnored(rules, "README.md")).toBe(true);
    expect(isIgnored(rules, "snippets/captures/README.md")).toBe(true);
    expect(isIgnored(rules, "drafts/next.mdx")).toBe(true);
    expect(isIgnored(rules, "en/drafts/next.mdx")).toBe(true);
    expect(isIgnored(rules, "en/plan.draft.mdx")).toBe(true);
    expect(isIgnored(rules, "images/workspace-overview.png")).toBe(true);
    expect(isIgnored(rules, "videos/worktree-launch.webm")).toBe(true);
  });

  it("publishes a negated exception and files the rules do not name", () => {
    expect(isIgnored(rules, "images/gradients/brix-01.png")).toBe(false);
    expect(isIgnored(rules, "logo/dure-light.svg")).toBe(false);
    expect(isIgnored(rules, "en/images/local.png")).toBe(false);
    expect(isIgnored(rules, "en/introduction.mdx")).toBe(false);
  });

  it("keeps a file in an ignored directory ignored, as git does", () => {
    const nested = ignoreRules("assets/\n!assets/keep.png\n");
    expect(isIgnored(nested, "assets/keep.png")).toBe(true);
    // A directory-only rule does not match a file of the same name.
    expect(isIgnored(ignoreRules("assets/\n"), "assets")).toBe(false);
    expect(isIgnored(ignoreRules("/top.png\n"), "en/top.png")).toBe(false);
    expect(isIgnored(ignoreRules("**/raw/**\n"), "en/raw/a/b.png")).toBe(true);
  });
});

describe("localFileReferences", () => {
  it("finds src attributes, Markdown images and file links, and imports", () => {
    const page = `---
title: Intro
---
import { ProductFigure } from "/snippets/app-capture.jsx";

<img src="/images/workspace-overview.png" alt="" />
<video src={"/videos/worktree-launch.webm"} poster='/logo/dure-light.svg' />

![Diagram](./diagram.svg "The diagram")
Read [the guide](/files/guide.pdf#page=2) or ![](</images/a%20b.png>).
`;
    expect(localFileReferences(page).map(({ target, line }) => [target, line])).toEqual([
      ["/snippets/app-capture.jsx", 4],
      ["/images/workspace-overview.png", 6],
      ["/videos/worktree-launch.webm", 7],
      ["/logo/dure-light.svg", 7],
      ["./diagram.svg", 9],
      ["/files/guide.pdf", 10],
      ["/images/a b.png", 10],
    ]);
  });

  it("skips page routes, anchors, external URLs and code samples", () => {
    const page = `See [Install](/en/install), [the setting](/en/settings#use-dure-from-your-phone),
[releases](https://github.com/hebbianai/dure/releases), [mail](mailto:a@b.c),
[CDN](//cdn.example.com/x.png), [section](#top) and ![remote](https://example.com/a.png).

${fence}mdx
<img src="/images/workspace-overview.png" />
![](/images/missing.png)
${fence}

~~~
import { X } from "/snippets/missing.jsx";
~~~

Inline \`<img src="/images/inline.png">\` and \`\`![](/images/double.png)\`\` are samples.
`;
    expect(localFileReferences(page)).toEqual([]);
  });

  it("keeps the static prefix of a JSX template literal", () => {
    const snippet = "const img = <img src={`/images/gradients/brix-${background}.png`} />;";
    expect(localFileReferences(snippet, { markdown: false })).toEqual([
      expect.objectContaining({
        target: "/images/gradients/brix-",
        dynamic: true,
        line: 1,
      }),
    ]);
  });
});

describe("publicDocAssetProblems", () => {
  it("accepts published files, exceptions to .mintignore and routes", () => {
    expect(
      problemsFor({
        "en/introduction.mdx": `import { ProductFigure } from "/snippets/app-capture.jsx";

<img src="/images/gradients/brix-01.png" />
![Logo](/logo/dure-light.svg) ![Diagram](./diagram.svg) [PDF](../files/guide.pdf)
[Install](/en/install)
`,
        "snippets/app-capture.jsx": "<img src={`/images/gradients/brix-${n}.png`} />",
      }),
    ).toEqual([]);
  });

  it("reports an existing file that .mintignore leaves out (#3148)", () => {
    expect(
      problemsFor({
        "en/introduction.mdx": `# Intro

<img src="/images/workspace-overview.png" />
![Launch](/videos/worktree-launch.webm)
`,
      }),
    ).toEqual([
      "docs/public/en/introduction.mdx:3: /images/workspace-overview.png is left out of the docs site by docs/public/.mintignore, so the page would show a broken file.",
      "docs/public/en/introduction.mdx:4: /videos/worktree-launch.webm is left out of the docs site by docs/public/.mintignore, so the page would show a broken file.",
    ]);
  });

  it("reports missing files, files outside the docs root and unpublished prefixes", () => {
    expect(
      problemsFor({
        "en/install.mdx": `![Missing](/images/gradients/missing.png)
[Gone](./gone.pdf)
![Outside](../../README.png)
`,
        "snippets/app-capture.jsx": [
          "<img src={`/images/shot-${n}.png`} />",
          "<img src={`/pictures/${n}.png`} />",
        ].join("\n"),
      }),
    ).toEqual([
      "docs/public/en/install.mdx:1: /images/gradients/missing.png is missing: docs/public/images/gradients/missing.png does not exist.",
      "docs/public/en/install.mdx:2: ./gone.pdf is missing: docs/public/en/gone.pdf does not exist.",
      "docs/public/en/install.mdx:3: ../../README.png points outside docs/public/, which the docs site does not publish.",
      "docs/public/snippets/app-capture.jsx:1: /images/shot-${n}.png names no published file: no file under docs/public/ starts with images/shot-.",
      "docs/public/snippets/app-capture.jsx:2: /pictures/${n}.png names no published file: no file under docs/public/ starts with pictures/.",
    ]);
    expect(
      problemsFor({
        "snippets/app-capture.jsx": "<video src={`/videos/${name}.webm`} />",
      }),
    ).toEqual([
      "docs/public/snippets/app-capture.jsx:1: /videos/${name}.webm names no published file: docs/public/.mintignore leaves out every file it can name.",
    ]);
  });

  it("skips pages the site leaves out and files that are not pages or snippets", () => {
    const broken = "![](/images/workspace-overview.png)";
    expect(
      problemsFor({
        "drafts/next.mdx": broken,
        "en/plan.draft.mdx": broken,
        "README.md": broken,
        "docs.json": broken,
      }),
    ).toEqual([]);
    expect(isCheckedDocument("en/install.mdx")).toBe(true);
    expect(isCheckedDocument("snippets/app-capture.jsx")).toBe(true);
    expect(isCheckedDocument("en/helper.jsx")).toBe(false);
    expect(isCheckedDocument("style.css")).toBe(false);
  });
});
