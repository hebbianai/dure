export function writeCliActionError(
  error,
  opts,
  apiVersion,
  kind,
  fallbackCode = "client_action_failed",
) {
  const code = typeof error?.code === "string" ? error.code : fallbackCode;
  const message = error instanceof Error ? error.message : String(error);
  if (opts.json) {
    process.stderr.write(
      `${JSON.stringify({
        schemaVersion: 1,
        apiVersion,
        kind,
        error: { code, message },
      })}\n`,
    );
  } else {
    process.stderr.write(`\x1b[31m${code}: ${message}\x1b[0m\n`);
  }
  process.exitCode = 2;
}
