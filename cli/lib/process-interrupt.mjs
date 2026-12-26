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
