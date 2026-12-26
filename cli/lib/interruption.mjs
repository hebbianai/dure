// One interruption of a command that reads or waits.

/** Aborts `signal` at Ctrl-C. A command that takes something back at its
 * backend as it ends (`takesBack`) hears every request to end, a closed
 * terminal included, and a repeated one does not cut the taking back short.
 * `dispose` stops listening. */
export function captureInterruption({ takesBack = false, source = process } = {}) {
  const controller = new AbortController();
  let interrupted = false;
  const onInterrupt = () => {
    interrupted = true;
    controller.abort();
  };
  const signals = takesBack ? ["SIGINT", "SIGTERM", "SIGHUP"] : ["SIGINT"];
  for (const signal of signals) {
    if (takesBack) source.on(signal, onInterrupt);
    else source.once(signal, onInterrupt);
  }
  return {
    dispose: () => signals.forEach((signal) => source.removeListener(signal, onInterrupt)),
    interrupted: () => interrupted,
    signal: controller.signal,
  };
}
