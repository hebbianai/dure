/**
 * Hysteresis for `ViewportFrame.contentReduced` on one terminal attachment (#2626).
 *
 * Fires `onShow` once frames have been reduced for a second, and arms again
 * only after frames have been whole for three seconds in between.
 */

export const CONTENT_REDUCED_AFTER_MS = 1_000;
export const CONTENT_WHOLE_AFTER_MS = 3_000;

export interface TerminalContentNotice {
  observe(contentReduced: boolean): void;
  dispose(): void;
}

export function createTerminalContentNotice(onShow: () => void): TerminalContentNotice {
  let reduced = false;
  let disposed = false;
  let timer: ReturnType<typeof setTimeout> | undefined;

  const cancel = () => {
    if (timer === undefined) return;
    clearTimeout(timer);
    timer = undefined;
  };

  return {
    observe(contentReduced) {
      if (disposed) return;
      if (contentReduced === reduced) {
        cancel();
        return;
      }
      if (timer !== undefined) return;
      timer = setTimeout(
        () => {
          timer = undefined;
          if (disposed) return;
          reduced = contentReduced;
          if (reduced) onShow();
        },
        contentReduced ? CONTENT_REDUCED_AFTER_MS : CONTENT_WHOLE_AFTER_MS,
      );
    },
    dispose() {
      disposed = true;
      cancel();
    },
  };
}
