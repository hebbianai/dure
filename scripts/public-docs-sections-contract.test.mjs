import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

// The app links to docs headings by their anchors in each docs language
// (src/lib/platform/publicDocsSections.json). A heading that is renamed or
// translated again moves its anchor, and the link then lands at the top of
// the page.

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), "utf8");
const sections = JSON.parse(read("src/lib/platform/publicDocsSections.json"));
const languages = JSON.parse(read("docs/public/docs.json")).navigation.languages.map(
  (entry) => entry.language,
);

/** The docs derive a heading's anchor from its text: lower case, spaces as
 * hyphens. */
function headingAnchors(language, page) {
  return read(`docs/public/${language}/${page}.mdx`)
    .split("\n")
    .filter((line) => /^#{2,6} /.test(line))
    .map((line) => line.replace(/^#+ /, "").trim().toLowerCase().replace(/ /g, "-"));
}

describe("docs sections the app links to", () => {
  for (const [id, { page, anchors }] of Object.entries(sections)) {
    it(`${id} names a heading in every docs language`, () => {
      expect(Object.keys(anchors).sort()).toEqual([...languages].sort());
      for (const language of languages) {
        expect(headingAnchors(language, page)).toContain(anchors[language]);
      }
    });
  }
});
