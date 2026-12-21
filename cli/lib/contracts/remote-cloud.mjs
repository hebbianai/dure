const messages = {
  starting: "Checking the remote project and repository.",
  blocked: "The remote project could not be verified. No task was sent.",
  waiting_owner: "Review the prompt in the remote CLI. Dure did not answer it.",
  sent: "Sent to the remote terminal. Acceptance is unconfirmed.",
  working: "The remote agent is working.",
  stop_requested: "Stop requested. Waiting for remote confirmation.",
  unconfirmed: "Remote status is unknown. Check the conversation before sending again.",
  result: "The remote agent returned a result.",
  canceled: "The remote agent confirmed cancellation.",
};

// Read only the newest turn's structured evidence. A task, an assistant's
// text or an older turn cannot prove the status of this one.
export function remoteCloudSession(place, page) {
  if (place?.kind !== "cloud" || page?.binding?.providerId !== "antigravity" ||
      !Array.isArray(page.rows)) return;
  const items = page.rows.map((row) => row?.item).filter((item) => item?.turnId && item.body);
  const turn = page.activeTurn?.turnId ?? items.at(-1)?.turnId;
  const bodies = items.filter((item) => item.turnId === turn).map((item) => item.body);
  const evidence = bodies.findLast((body) => body.type === "provider_evidence" &&
    body.namespace === "antigravity" && body.kind === "cloud_delivery")?.value;
  const state = bodies.findLast((body) => body.type === "lifecycle")?.state;
  const answer = bodies.findLast((body) => body.type === "message" && body.role === "assistant")?.markdown;
  const delivery = evidence?.delivery;
  let status = "unconfirmed";
  if (delivery === "blocked" || delivery === "waiting_owner") status = delivery;
  else if (page.activeTurn && ["starting", "sent", "working", "stop_requested"].includes(delivery)) status = delivery;
  else if (!page.activeTurn && page.binding.providerConversationRef && evidence) {
    if (state === "turn_completed" && typeof answer === "string" && answer.trim()) status = "result";
    if (state === "turn_canceled") status = "canceled";
  }
  const projectName = evidence?.projectName;
  return {
    provider: "antigravity", status, message: messages[status],
    ...(typeof projectName === "string" && projectName.length <= 128 && !/\p{Cc}/u.test(projectName) ? { projectName } : {}),
  };
}
