import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  CONTENT_REDUCED_AFTER_MS,
  CONTENT_WHOLE_AFTER_MS,
  createTerminalContentNotice,
} from "./terminalContentNotice";

describe("createTerminalContentNotice", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("ignores a short burst of reduced frames", () => {
    const onShow = vi.fn();
    const notice = createTerminalContentNotice(onShow);

    notice.observe(true);
    vi.advanceTimersByTime(CONTENT_REDUCED_AFTER_MS - 100);
    notice.observe(true);
    notice.observe(false);
    vi.advanceTimersByTime(10_000);

    expect(onShow).not.toHaveBeenCalled();
  });

  it("fires once after reduced frames last for a second, even while they continue", () => {
    const onShow = vi.fn();
    const notice = createTerminalContentNotice(onShow);

    notice.observe(true);
    vi.advanceTimersByTime(CONTENT_REDUCED_AFTER_MS - 1);
    expect(onShow).not.toHaveBeenCalled();

    vi.advanceTimersByTime(1);
    expect(onShow).toHaveBeenCalledTimes(1);

    for (let index = 0; index < 20; index += 1) {
      notice.observe(true);
      vi.advanceTimersByTime(1_000);
    }
    expect(onShow).toHaveBeenCalledTimes(1);
  });

  it("does not fire again until frames have been whole for three seconds in between", () => {
    const onShow = vi.fn();
    const notice = createTerminalContentNotice(onShow);

    notice.observe(true);
    vi.advanceTimersByTime(CONTENT_REDUCED_AFTER_MS);
    expect(onShow).toHaveBeenCalledTimes(1);

    // A brief whole stretch under 3 seconds does not re-arm the notice.
    notice.observe(false);
    vi.advanceTimersByTime(CONTENT_WHOLE_AFTER_MS - 100);
    notice.observe(true);
    vi.advanceTimersByTime(5_000);
    expect(onShow).toHaveBeenCalledTimes(1);

    // Whole for 3 seconds re-arms it for the next reduced stretch.
    notice.observe(false);
    vi.advanceTimersByTime(CONTENT_WHOLE_AFTER_MS);
    notice.observe(true);
    vi.advanceTimersByTime(CONTENT_REDUCED_AFTER_MS - 1);
    expect(onShow).toHaveBeenCalledTimes(1);
    vi.advanceTimersByTime(1);
    expect(onShow).toHaveBeenCalledTimes(2);
  });

  it("never fires after dispose", () => {
    const onShow = vi.fn();
    const notice = createTerminalContentNotice(onShow);

    notice.observe(true);
    vi.advanceTimersByTime(CONTENT_REDUCED_AFTER_MS / 2);
    notice.dispose();
    vi.advanceTimersByTime(10_000);
    notice.observe(true);
    vi.advanceTimersByTime(10_000);

    expect(onShow).not.toHaveBeenCalled();
  });
});
