// Each way a person or a program ends the command while it waits.
const ENDING_SIGNALS = ["SIGINT", "SIGTERM", "SIGHUP"];
// Signals whose default action ends this process without giving Node's normal
// teardown a chance to run; SIGALRM is Unix-only (alarm-based CLI timeouts).
const CLEANUP_SIGNALS = process.platform === "win32" ? ENDING_SIGNALS : [...ENDING_SIGNALS, "SIGALRM"];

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

// Multiple independent cleanup owners (such as temporary SSH material and live
// child process groups) share one listener per signal so they never mask each
// other while still yielding to an explicit interruption handler.
const signalCleanUps = new Set();

function endOnSignal(signal) {
  // First in line, so a `once` handler that takes this signal still counts.
  if (process.listenerCount(signal) > 1) return;
  for (const cleanUp of [...signalCleanUps]) {
    try {
      cleanUp();
    } catch {}
  }
  for (const name of CLEANUP_SIGNALS) process.off(name, endOnSignal);
  signalCleanUps.clear();
  process.kill(process.pid, signal);
}

/** Calls `cleanUp` when a termination signal ends this process, which it still
 * does. A signal that something else here handles is left to it: that ends the
 * process its own way, or not at all. Returns what stops listening. */
export function beforeSignalEnds(cleanUp) {
  let active = true;
  if (signalCleanUps.size === 0) {
    for (const signal of CLEANUP_SIGNALS) process.prependListener(signal, endOnSignal);
  }
  signalCleanUps.add(cleanUp);
  return () => {
    if (!active) return;
    active = false;
    if (!signalCleanUps.delete(cleanUp) || signalCleanUps.size > 0) return;
    for (const signal of CLEANUP_SIGNALS) process.off(signal, endOnSignal);
  };
}

/** Forcefully terminates a child process, and on Unix its whole owned process
 * group when `grouped` is true, so descendants cannot survive as orphans. */
export function killOwnedChild(child, grouped = false) {
  if (!child) return;
  if (grouped && Number.isInteger(child.pid) && child.pid > 0) {
    try {
      process.kill(-child.pid, "SIGKILL");
      return;
    } catch (error) {
      if (error?.code === "ESRCH") return;
    }
  }
  if (child.exitCode === null && child.signalCode === null) {
    try {
      child.kill("SIGKILL");
    } catch {}
  }
}

const ownedChildren = new Set();
let stopOwnedChildSignals;

function killOwnedChildren() {
  for (const entry of [...ownedChildren]) {
    killOwnedChild(entry.child, entry.grouped);
  }
  ownedChildren.clear();
}

/** Tracks an owned child process so it (and its process group when `grouped`
 * is true) is killed if this CLI exits or is terminated by a signal. Returns
 * an idempotent release function to call once the child closes. */
export function trackOwnedChild(child, grouped = false) {
  if (!child) return () => {};
  const entry = { child, grouped };
  if (ownedChildren.size === 0) {
    process.on("exit", killOwnedChildren);
    stopOwnedChildSignals = beforeSignalEnds(killOwnedChildren);
  }
  ownedChildren.add(entry);
  let active = true;
  return () => {
    if (!active) return;
    active = false;
    if (!ownedChildren.delete(entry) || ownedChildren.size > 0) return;
    process.off("exit", killOwnedChildren);
    stopOwnedChildSignals?.();
    stopOwnedChildSignals = undefined;
  };
}
