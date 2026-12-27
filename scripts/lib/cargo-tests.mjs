// Reads what Cargo and its test programs print about themselves.

/** The programs in what cargo prints with `--message-format=json`. */
export function builtPrograms(output) {
  return output.split("\n").flatMap((line) => {
    try { return [JSON.parse(line)]; } catch { return []; }
  }).filter((event) => event.reason === "compiler-artifact" && event.executable);
}

/** The test names in what `--list --format terse` prints. */
export function listedTests(output) {
  return output
    .split(/\r?\n/u)
    .filter((line) => line.endsWith(": test"))
    .map((line) => line.slice(0, -": test".length));
}
