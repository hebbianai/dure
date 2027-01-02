/** Count the queue without passing message previews to the removal prompt.
 * A partial read is an unknown count, never evidence that the queue is empty. */
export async function countQueuedMessages(read, interactionSessionId) {
  let count = 0;
  let after = 0;
  try {
    for (;;) {
      const page = await read(after);
      if (page?.interactionSessionId !== interactionSessionId || !Array.isArray(page.inputs) || page.inputs.length > 64) return null;
      for (const input of page.inputs) {
        if (!Number.isSafeInteger(input?.sequence) || input.sequence <= after) return null;
        after = input.sequence;
      }
      count += page.inputs.length;
      if (page.nextAfter === null) return count;
      if (page.inputs.length !== 64 || page.nextAfter !== after) return null;
    }
  } catch {
    return null;
  }
}

/** Re-resolving a name or a Run after confirmation may find another Agent,
 * route or conversation, or new unsent work. Compare the same facts we showed. */
export function sameRemovalPreview(expected, current) {
  return expected && current && ["source", "backendProfileId", "agentId", "operationId", "sessionId",
    "interactionSessionId", "queued", "draft"].every((field) => expected[field] === current[field]);
}
