/** What a compact `orchestration_events_read` keeps of a full read: what a
 * reader acts on, at the same paths. The routing identifiers it leaves out
 * (Event targets and actors, deliveries, audiences, authors, capabilities and
 * who recorded an answer) are what make a busy inbox fill a model's context;
 * `orchestration_interaction_get` still returns a whole record.
 *
 * A shape of `true` keeps the value whole, an object keeps only the keys it
 * names, and a one-element array applies its shape to each item. */
const COMPACT_EVENT_READ = Object.freeze({
  receipt: {
    events: [{ cursor: true, kind: true, recordedAtMs: true }],
    nextCursor: true,
    acknowledgement: { through: true, idempotent: true },
    selection: true,
  },
  interactions: [
    {
      interactionId: true,
      error: true,
      interaction: {
        kind: true,
        purpose: true,
        response: true,
        common: {
          id: true,
          title: true,
          descriptionMarkdown: true,
          sender: true,
          createdAtMs: true,
          revision: true,
        },
        state: { state: true, receipt: { answer: true, sender: true, answeredAtMs: true } },
      },
    },
  ],
});

function project(value, shape) {
  if (shape === true) return value;
  if (Array.isArray(shape)) {
    return Array.isArray(value) ? value.map((item) => project(item, shape[0])) : undefined;
  }
  if (!value || typeof value !== "object" || Array.isArray(value)) return undefined;
  const kept = {};
  for (const [key, inner] of Object.entries(shape)) {
    if (!Object.hasOwn(value, key)) continue;
    const projected = project(value[key], inner);
    if (projected !== undefined) kept[key] = projected;
  }
  return kept;
}

/** The compact form of a full Event read result. */
export function compactEventRead(read) {
  return project(read, COMPACT_EVENT_READ) ?? {};
}
