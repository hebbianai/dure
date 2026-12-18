// Each way a person or a program ends the command while it waits.
const ENDING_SIGNALS = ["SIGINT", "SIGTERM", "SIGHUP"];

/** Calls `handler` with the first signal that would end this process, in
 * place of ending it. Returns what stops listening. */
export function processInterrupt(handler) {
  for (const signal of ENDING_SIGNALS) process.once(signal, handler);
  return () => { for (const signal of ENDING_SIGNALS) process.off(signal, handler); };
}
