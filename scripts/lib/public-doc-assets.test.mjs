import { describe, expect, it } from "vitest";
import { publicDocAssetProblems } from "./public-doc-assets.mjs";

const mintignore = `# Only gradients are published from images/
images/*
!images/gradients
videos/*
internal/
*.draft.mdx
`;

function problems(documents) {
  const files = {
    ".mintignore": mintignore,
    "images/capture.png": "",
    "images/gradients/sky.png": "",
    "videos/demo.webm": "",
    "examples/lima/dure.environments.json": "",
    ...documents,
  };
  return publicDocAssetProblems({ files: Object.keys(files), read: (file) => files[file] });
}

describe("publicDocAssetProblems", () => {
  it("reports existing media omitted from a page and a nested JSX snippet", () => {
    expect(problems({
      "en/introduction.mdx": '# Welcome\n<img src="/images/capture.png" />',
      "snippets/media/demo.jsx": "<video src='/videos/demo.webm' />",
    })).toEqual([
      "docs/public/en/introduction.mdx:2: /images/capture.png is excluded by .mintignore.",
      "docs/public/snippets/media/demo.jsx:1: /videos/demo.webm is excluded by .mintignore.",
    ]);
  });

  it("reports missing Markdown images and downloads, including inside an exception", () => {
    expect(problems({
      "ko/start/setup.mdx": "![Sky](/images/gradients/lost.png) [Get it](/examples/lost.json#one)",
    })).toEqual([
      "docs/public/ko/start/setup.mdx:1: /images/gradients/lost.png is missing.",
      "docs/public/ko/start/setup.mdx:1: /examples/lost.json#one is missing.",
    ]);
  });

  it("checks wrapped references relative to their source and within the public root", () => {
    expect(problems({
      "en/setup.mdx": [
        "```mdx",
        "![Example](/example.png)",
        "```",
        '<img src={"/logo/missing.svg"} />',
        "[Download](",
        "  ../../outside(1).zip)",
        "![Capture](../images/old/capture.png)",
      ].join("\n"),
    })).toEqual([
      "docs/public/en/setup.mdx:4: /logo/missing.svg is missing.",
      "docs/public/en/setup.mdx:5: ../../outside(1).zip is missing.",
      "docs/public/en/setup.mdx:7: ../images/old/capture.png is excluded by .mintignore.",
    ]);
  });

  it("allows published files with titles, query strings and fragments", () => {
    expect(problems({
      "logo/light mark.svg": "",
      "en/setup.mdx": [
        '<img src="/images/gradients/sky.png?v=1" />',
        '<img src="/logo/light%20mark.svg" />',
        "![Mark](</logo/light mark.svg>)",
        '![Sky](../images/gradients/sky.png "Sky")',
        "[Manifest](/examples/lima/dure.environments.json#configuration)",
      ].join("\n"),
    })).toEqual([]);
  });

  it("applies later rules to descendants and skips unpublished sources", () => {
    expect(problems({
      ".mintignore": mintignore + "images/gradients/sky.png\n",
      "internal/plan.mdx": "[Draft](/missing.pdf)",
      "en/next.draft.mdx": "![Draft](/missing.png)",
      "en/start.mdx": "![Sky](/images/gradients/sky.png)",
    })).toEqual([
      "docs/public/en/start.mdx:1: /images/gradients/sky.png is excluded by .mintignore.",
    ]);
  });

  it("leaves page routes, external URLs, dynamic sources and code examples alone", () => {
    expect(problems({
      "en/intro.mdx": [
        "[Install](/en/install?from=page.png#here) [More](#more)",
        '<iframe src="/en/install" />',
        "![Remote](https://example.org/photo.png) [Email](mailto:docs@example.org)",
        '<img src="//example.org/photo.png" />',
        '<img src={`/images/gradients/${name}.png`} />',
        '<img src={"/images/" + name} />',
        'Try `<img src="/images/capture.png" />` or `![Test](/missing.png)`.',
        "```mdx",
        "![Test](/missing.png)",
        "```",
        "   ~~~html",
        '   <video src="/videos/demo.webm" />',
        "   ~~~",
      ].join("\n"),
    })).toEqual([]);
  });
});
