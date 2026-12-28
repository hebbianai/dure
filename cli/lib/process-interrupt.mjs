// Each way a person or a program ends the command while it waits.
const ENDING_SIGNALS = ["SIGINT", "SIGTERM", "SIGHUP"];
// Signals whose default action ends this process without giving Node's normal
// teardown a chance to run; SIGALRM is Unix-only (alarm-based CLI timeouts).
const CLEANUP_SIGNALS = process.platform === "win32" ? ENDING_SIGNALS : [...ENDING_SIGNALS, "SIGALRM"];
const SIGNAL_EXIT_CODES = Object.freeze({ SIGHUP: 129, SIGINT: 130, SIGALRM: 142, SIGTERM: 143 });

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
// other while still yielding to an explicit interruption handler. Owned child
// process groups are always terminated before other cleanups run.
const ownedChildren = new Set();
const signalCleanUps = new Set();
let signalListenersAttached = false;
let exitListenerAttached = false;

function syncExitListener() {
  if (ownedChildren.size > 0) {
    if (!exitListenerAttached) {
      exitListenerAttached = true;
      process.prependListener("exit", killOwnedChildren);
    }
  } else if (exitListenerAttached) {
    exitListenerAttached = false;
    process.off("exit", killOwnedChildren);
  }
}

function syncSignalListeners() {
  if (ownedChildren.size > 0 || signalCleanUps.size > 0) {
    if (!signalListenersAttached) {
      signalListenersAttached = true;
      for (const signal of CLEANUP_SIGNALS) process.prependListener(signal, endOnSignal);
    }
  } else if (signalListenersAttached) {
    signalListenersAttached = false;
    for (const signal of CLEANUP_SIGNALS) process.off(signal, endOnSignal);
  }
}

function killOwnedChildren() {
  for (const entry of [...ownedChildren]) {
    killOwnedChild(entry.child, entry.grouped);
  }
  ownedChildren.clear();
  syncExitListener();
}

function endOnSignal(signal) {
  // First in line, so a `once` handler that takes this signal still counts.
  if (process.listenerCount(signal) > 1) return;
  // End owned child process groups before removing temporary files they use.
  killOwnedChildren();
  for (const entry of [...signalCleanUps]) {
    try {
      entry.cleanUp();
    } catch {}
  }
  signalCleanUps.clear();
  syncSignalListeners();
  try {
    process.kill(process.pid, signal);
  } catch {
    process.exit(SIGNAL_EXIT_CODES[signal] ?? 129);
  }
}

/** Calls `cleanUp` when a termination signal ends this process, which it still
 * does. A signal that something else here handles is left to it: that ends the
 * process its own way, or not at all. Returns what stops listening. */
export function beforeSignalEnds(cleanUp) {
  let active = true;
  const entry = { cleanUp };
  signalCleanUps.add(entry);
  syncSignalListeners();
  return () => {
    if (!active) return;
    active = false;
    signalCleanUps.delete(entry);
    syncSignalListeners();
  };
}

/** Forcefully terminates a child process, and on Unix its whole owned process
 * group when `grouped` is true, so descendants cannot survive as orphans. */
export function killOwnedChild(child, grouped = false) {
  if (!child) return;
  const alive = child.exitCode === null && child.signalCode === null;
  if (grouped && process.platform !== "win32" && Number.isInteger(child.pid) && child.pid > 0) {
    try {
      process.kill(-child.pid, "SIGKILL");
    } catch {}
  }
  if (alive) {
    try {
      child.kill("SIGKILL");
    } catch {}
  }
}

/** Tracks an owned child process so it (and its process group when `grouped`
 * is true) is killed if this CLI exits or is terminated by a signal. Returns
 * an idempotent release function to call once the child closes. */
export function trackOwnedChild(child, grouped = false) {
  if (!child) return () => {};
  const entry = { child, grouped };
  ownedChildren.add(entry);
  syncExitListener();
  syncSignalListeners();
  let active = true;
  return () => {
    if (!active) return;
    active = false;
    ownedChildren.delete(entry);
    syncExitListener();
    syncSignalListeners();
  };
}
