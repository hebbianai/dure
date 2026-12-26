import { thisWindowShows } from "@/lib/workspace/window/spaceWindow";
import type { Space } from "@/types";

/**
 * The Space this window displays: the active one or, when that is not a Space
 * it can show (`thisWindowShows`) — removed in another window, or not set yet
 * after a start — the first one it can show. The WorkspaceDeck render in App
 * and the pane reveal gate read this same value, so a Space is never on
 * screen while its gate says it is not.
 */
export function visibleActiveDesktopId(
  spaces: readonly Pick<Space, "id" | "kind">[],
  activeSpaceId: string | undefined,
): string | undefined {
  let first: string | undefined;
  for (const space of spaces) {
    if (!thisWindowShows(space)) continue;
    if (space.id === activeSpaceId) return space.id;
    first ??= space.id;
  }
  return first;
}
