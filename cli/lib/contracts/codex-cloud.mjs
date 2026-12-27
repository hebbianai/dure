/** What Dure added to a Codex Cloud agent's first message about its changes
 * (dure-app `AgentCloudPushRequestV1`), when the page holds it. */
export function codexCloudSession(place, page) {
  if (place?.kind !== "cloud" || page?.binding?.providerId !== "codex" || !Array.isArray(page.rows)) return;
  const value = page.rows.map((row) => row?.item?.body).find((body) => body?.type === "provider_evidence" &&
    body.namespace === "dure" && body.kind === "cloud_push_request")?.value;
  if (typeof value?.branch !== "string" || !/^codex\/dure-[0-9a-f]{20}$/.test(value.branch) ||
      typeof value.byDefault !== "boolean") return;
  const { branch, byDefault } = value;
  return { provider: "codex", pushRequest: { branch, byDefault, message: byDefault
    ? `Dure asked it to push its changes to ${branch}, unless the task says not to publish them.`
    : `Dure asked it to publish only what the task asks for, to ${branch}.` } };
}
