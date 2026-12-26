import type { SpaceRowDetail } from "@/lib/spaces/spaceRowDetail";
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
