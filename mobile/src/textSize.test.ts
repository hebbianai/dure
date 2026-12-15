import { afterEach, describe, expect, it, vi } from "vitest";
import { watchTextSize } from "./textSize";

/** jsdom has no system fonts: stand in the size a probe would read. */
function bodyText(px: string) {
  const real = window.getComputedStyle;
  return vi.spyOn(window, "getComputedStyle").mockImplementation((element, pseudo) => {
    const style = real(element, pseudo);
    return element.textContent === "M" ? ({ ...style, fontSize: px } as CSSStyleDeclaration) : style;
  });
}

afterEach(() => {
  vi.restoreAllMocks();
  delete document.documentElement.dataset.textSize;
});

describe("the text size band", () => {
  it("names the accessibility sizes, from the first of them", () => {
    for (const [px, band] of [
      ["17px", undefined],
      ["23px", undefined],
      ["28px", "accessibility"],
      ["53px", "accessibility"],
    ] as const) {
      bodyText(px);
      const stop = watchTextSize();
      expect(document.documentElement.dataset.textSize, px).toBe(band);
      stop();
      vi.restoreAllMocks();
    }
  });

  it("leaves no probe behind once stopped", () => {
    bodyText("17px");
    const stop = watchTextSize();
    stop();
    expect(document.body.querySelector("[aria-hidden]")).toBeNull();
  });
});
