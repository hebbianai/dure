const REASONS = {
  internal: "This repository is open to your whole company, so Dure asked it",
  public: "This repository is public, so Dure asked it",
  unknown: "Dure couldn't tell whether this repository is public, so it asked the agent",
};

/** What Dure added to a Codex Cloud agent's first message about its changes
 * (dure-app `AgentCloudPushRequestV1`), when the page holds it. */
export function codexCloudSession(place, page) {
  if (place?.kind !== "cloud" || page?.binding?.providerId !== "codex" || !Array.isArray(page.rows)) return;
  const value = page.rows.map((row) => row?.item?.body).find((body) => body?.type === "provider_evidence" &&
    body.namespace === "dure" && body.kind === "cloud_push_request")?.value;
  if (typeof value?.branch !== "string" || !/^codex\/dure-[0-9a-f]{20}$/.test(value.branch) ||
      typeof value.repository !== "string") return;
  const { branch, repository } = value;
  return { provider: "codex", pushRequest: { branch, repository, message: value.allowed === true
    ? `Dure asked it to push its changes to ${branch}, as you chose for this repository.`
    : repository === "private"
    ? `Dure asked it to push its changes to ${branch}, unless the task says not to publish them.`
    : `${REASONS[repository] ?? REASONS.unknown} to push to ${branch} only if the task asks for it.` } };
}
