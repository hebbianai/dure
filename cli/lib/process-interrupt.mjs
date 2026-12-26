// Each way a person or a program ends the command while it waits.
const ENDING_SIGNALS = ["SIGINT", "SIGTERM", "SIGHUP"];

/** Keep handling repeated signals during a protected cleanup when requested. */
export function processInterrupt(handler, { repeat = false } = {}) {
  for (const signal of ENDING_SIGNALS) {
    if (repeat) process.on(signal, handler);
    else process.once(signal, handler);
  }
  return () => { for (const signal of ENDING_SIGNALS) process.off(signal, handler); };
}

/** One interruption of a command that reads or waits: `signal` aborts at
 * Ctrl-C. A command that takes something back at its backend as it ends
 * (`takesBack`) hears each way it is ended, a closed terminal included, and
 * a repeated one does not cut the taking back short. `by` is the first
 * signal that came, and `dispose` stops listening. */
export function captureInterruption({ takesBack = false } = {}) {
  const controller = new AbortController();
  let by;
  const onInterrupt = (name) => {
    by ??= name;
    controller.abort();
  };
  if (!takesBack) process.once("SIGINT", onInterrupt);
  const dispose = takesBack ? processInterrupt(onInterrupt, { repeat: true }) : () => { process.off("SIGINT", onInterrupt); };
  return { dispose, interrupted: () => by !== undefined, by: () => by, signal: controller.signal };
}

/** Calls `cleanUp` when a signal ends this process, which it still does. A
 * signal that something else here handles is left to it: that ends the process
 * its own way, or not at all. For one caller at a time. Returns what stops
 * listening. */
export function beforeSignalEnds(cleanUp) {
  const end = (signal) => {
    // First in line, so a `once` handler that takes this signal still counts.
    if (process.listenerCount(signal) > 1) return;
    cleanUp();
    stop();
    process.kill(process.pid, signal);
  };
  const stop = () => { for (const signal of ENDING_SIGNALS) process.off(signal, end); };
  for (const signal of ENDING_SIGNALS) process.prependListener(signal, end);
  return stop;
}
