// Only a backend-confirmed cloud binding can supply a session link. Never
// interpret text pasted into the transcript as a Claude URL or a result.
export function claudeCloudSession(place, page) {
  const id = page?.binding?.providerConversationRef;
  if (place?.kind !== "cloud" || page?.binding?.providerId !== "claude" ||
      typeof id !== "string" || !/^(session|cse)_[A-Za-z0-9_-]{1,160}$/.test(id)) return;
  if (!Array.isArray(page.rows)) return;
  const bodies = page.rows.map((row) => row?.item?.body).filter(Boolean);
  const receipt = bodies.findLast((body) =>
    body.type === "provider_evidence" && body.namespace === "claude" && body.kind === "cloud_delivery");
  const answer = bodies.findLast((body) => body.type === "message");
  const result = !page.activeTurn && !page.latestFailure && answer?.role === "assistant" &&
    /^<(https:\/\/github\.com\/[\w.-]+\/[\w.-]+\/(?:pull\/[1-9]\d*|tree\/claude\/dure-[0-9a-f]{20}))>$/.exec(answer?.markdown)?.[1];
  return {
    provider: "claude",
    delivery: receipt?.value?.delivery === "queued" ? "queued" : "sent",
    status: result ? "result" : page.activeTurn ? "working" : "sent",
    url: "https://claude.ai/code/" + id,
    stop: "Open Claude to stop this cloud session.",
    ...(result ? { result } : {}),
  };
}
