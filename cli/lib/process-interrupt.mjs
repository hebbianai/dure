// Each way a person or a program ends the command while it waits.
const ENDING_SIGNALS = ["SIGINT", "SIGTERM", "SIGHUP"];

/** Calls `handler` with the first signal that would end this process, in
 * place of ending it. Returns what stops listening. */
export function processInterrupt(handler) {
  for (const signal of ENDING_SIGNALS) process.once(signal, handler);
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
