import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

const here = join(__dirname);

/** Each rule's selector and body, comments kept in the body. */
function rules(css: string): Array<{ selector: string; body: string }> {
  return [...css.matchAll(/([^{}]*)\{([^{}]*)\}/g)].map(([, selector, body]) => ({
    selector: selector.replace(/\/\*[\s\S]*?\*\//g, "").trim(),
    body,
  }));
}

const PX_TYPE = /(?:font-size:\s*[0-9.]+px|font:\s*(?:[0-9]{3}\s+)?[0-9.]+px|line-height:\s*[0-9.]+px)/;

describe("the phone's type follows iOS Text Size (#1749)", () => {
  it("sets no font size or line height in fixed pixels, unless the rule says why", () => {
    const fixed = readdirSync(here)
      .filter((name) => name.endsWith(".css"))
      .flatMap((name) =>
        rules(readFileSync(join(here, name), "utf8"))
          // Text that keeps its size says so ("at every Text Size"); the root's 17px is
          // the scale's own base, where the system size is not a value.
          .filter(
            ({ body }) =>
              PX_TYPE.test(body) &&
              !body.includes("at every Text Size") &&
              !body.includes("-apple-system-body"),
          )
          .map(({ selector }) => `${name}: ${selector}`),
      );
    expect(fixed).toEqual([]);
  });

  it("scales every size from the person's body text, chrome capped at the largest standard size", () => {
    const styles = readFileSync(join(here, "styles.css"), "utf8");
    expect(styles).toContain("font: -apple-system-body;");
    // `rem`: the property is not registered, and only `rem` means the root's
    // size wherever the property is used.
    expect(styles).toContain("--type: calc(1rem / 17);");
    expect(styles).not.toMatch(/@property\s+--type/);
    expect(styles).toContain("--type-chrome: min(var(--type), 1.35px);");
  });
});
