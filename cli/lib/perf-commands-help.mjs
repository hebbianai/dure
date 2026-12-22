// The `dure perf` commands, which read retained performance reports and
// input timing summaries from the running app, in the command-help.mjs shape.

/** The `dure perf` subcommands. */
export const PERF_COMMANDS = Object.freeze({
  command: "dure perf",
  title: "dure perf — read performance reports and input timing summaries from the running app",
  rows: [
    {
      name: "report",
      usage: ["dure perf report [--projection terminal-input] [--json]"],
      summary: ["Read a performance report from the running app"],
    },
    {
      name: "summary",
      usage: ["dure perf summary [--json]"],
      summary: ["One-shot input timing and page work summary"],
    },
  ],
  notes: [
    {
      about: ["report", "summary"],
      text: `Both subcommands read retained metrics from a running desktop app without
sampling CPU or disk I/O.`,
    },
    {
      about: ["report"],
      text: `Without --projection, report returns the full app report. --projection
terminal-input narrows it to retained input timings and page work.`,
    },
    {
      about: ["summary"],
      text: `summary always requests the terminal-input projection; --json prints the
raw terminal-input payload instead of the formatted summary.`,
    },
  ],
});
