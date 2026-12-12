/** What `dure sessions show` prints below a failed session's row: the
 * failure's summary and, when its provider said, how the provider's program
 * ended and the last lines that program wrote to stderr. Takes a projected
 * session (session-runtime-projection.mjs). */
export function sessionFailureDetail({ failure, provider }) {
  if (!failure) return [];
  const lines = [`Failure: ${failure.summary}`];
  const diagnostic = failure.providerDiagnostic;
  if (!diagnostic) return lines;
  const program = `The ${provider.id} program`;
  if (diagnostic.signal) {
    lines.push(`${program} was ended by ${diagnostic.signal}.`);
  } else if (diagnostic.exitCode !== null) {
    lines.push(`${program} exited with code ${diagnostic.exitCode}.`);
  }
  if (!diagnostic.stderrTail) {
    lines.push("It wrote nothing to stderr.");
    return lines;
  }
  lines.push(diagnostic.stderrTruncated
    ? "Its last stderr lines (earlier ones left out):"
    : "Its stderr:");
  lines.push(...diagnostic.stderrTail.split("\n").map((line) => `  ${line}`));
  return lines;
}
