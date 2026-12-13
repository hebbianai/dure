import type { SpaceRowDetail } from "@/lib/spaces/spaceRowDetail";
import type { SpacesRowMetadataValue } from "@/lib/spaces/spacesViewProjection";

// A row's second line lists values and words beside each other. Every client
// sets the values a person could paste, a branch or a path, in mono, and the
// names and messages they read in the UI font (design/TYPE.md).

/** Whether one of the line's optional fields is such a value. */
export function isMonoRowField(field: SpacesRowMetadataValue["field"]): boolean {
	return field === "branch";
}

const WORDS: ReadonlySet<string> = new Set<SpaceRowDetail["source"]>([
	"activity",
	"conversation",
]);

/** Whether the line's detail is such a value, by where it came from: a path
 * is; what the agent was last told and its conversation's title are words. A
 * source this client doesn't know stays mono. */
export function isMonoRowDetail(source: string | undefined): boolean {
	return source === undefined || !WORDS.has(source);
}
