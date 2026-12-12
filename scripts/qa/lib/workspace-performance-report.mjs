/** Reads the native QA app's performance report and its QA status. Throws
 * with `beforeReady` while the WebView's CLI listener is not up yet, so a
 * client can wait for startup without hiding a later transport failure. */
export async function readWorkspacePerformanceReport(descriptor) {
  const response = await fetch(`http://127.0.0.1:${descriptor.port}/perf/report`, {
    method: "POST", headers: { Authorization: `Bearer ${descriptor.token}`, "Content-Type": "application/json" },
    body: "{}", signal: AbortSignal.timeout(10_000),
  });
  const receipt = await response.json();
  if (!response.ok || !receipt.ok || !receipt.report) {
    throw Object.assign(new Error(`performance report unavailable (${response.status}): ${receipt.error?.code ?? "unknown"}: ${receipt.error?.message ?? "no report"}`), {
      beforeReady: response.status === 504 && receipt.error?.code === "frontend_timeout",
    });
  }
  return { ...receipt.report, qaStatus: receipt.qaStatus, multiWindow: receipt.multiWindow };
}
