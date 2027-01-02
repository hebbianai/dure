// Keeps what every helper program of the command line answers. For the probe only.
import child_process from "node:child_process";
import fs from "node:fs";
const first = child_process.ChildProcess.prototype.spawn, file = process.env.PROBE_TAP;
child_process.ChildProcess.prototype.spawn = function (options) {
  const code = first.call(this, options), all = { out: [], err: [] };
  this.stdout?.on("data", (bytes) => all.out.push(bytes)); this.stderr?.on("data", (bytes) => all.err.push(bytes));
  this.on("exit", (status) => setTimeout(() => fs.appendFileSync(file, `${JSON.stringify({ args: (options.args ?? []).slice(0, 2), status, out: Buffer.concat(all.out).toString().slice(-900), bytes: Buffer.concat(all.out).length, err: Buffer.concat(all.err).toString().slice(0, 600) })}\n`), 30));
  return code;
};
