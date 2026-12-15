/**
 * Whether the person's iOS Text Size is one of the accessibility sizes
 * (#1749), for the few rules that change shape there rather than only grow:
 * a title that takes two lines instead of one. The sizes themselves reach CSS
 * on their own (`--type`, `styles.css`); this only names the band, as
 * `html[data-text-size="accessibility"]`, and keeps it current as the setting
 * changes, by watching a probe set in the system's body text.
 */

/** The body text of the first accessibility size (AX1), in px. */
const ACCESSIBILITY_BODY_PX = 28;

/** Name the text size band on `root` now and whenever it changes. Returns a stop. */
export function watchTextSize(root: HTMLElement = document.documentElement): () => void {
  const probe = document.createElement("span");
  probe.setAttribute("aria-hidden", "true");
  probe.textContent = "M";
  probe.style.cssText =
    "position:absolute;visibility:hidden;pointer-events:none;inset:0 auto auto 0;font:-apple-system-body";
  document.body.append(probe);
  const mark = () => {
    const body = Number.parseFloat(getComputedStyle(probe).fontSize);
    if (Number.isFinite(body) && body >= ACCESSIBILITY_BODY_PX) root.dataset.textSize = "accessibility";
    else delete root.dataset.textSize;
  };
  mark();
  // The probe's box follows its font, so a new setting resizes it.
  const observer = typeof ResizeObserver === "undefined" ? undefined : new ResizeObserver(mark);
  observer?.observe(probe);
  return () => {
    observer?.disconnect();
    probe.remove();
  };
}
