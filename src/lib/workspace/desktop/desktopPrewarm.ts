/**
 * Asks WorkspaceDeck to mount a cold desktop, without gaining selection,
 * session, or layout authority. A request is for work that needs the desktop,
 * and the least recent one gives way to it; a hint only uses spare room.
 */
import { createBroadcast } from "@/lib/state/broadcast";

type PrewarmListener = (desktopId: string) => void;

const requests = createBroadcast<string>();
const hints = createBroadcast<string>();

export function requestDesktopPrewarm(desktopId: string) {
  requests.publish(desktopId);
}

export function onDesktopPrewarmRequest(listener: PrewarmListener) {
  return requests.subscribe(listener);
}

export function hintDesktopPrewarm(desktopId: string) {
  hints.publish(desktopId);
}

export function onDesktopPrewarmHint(listener: PrewarmListener) {
  return hints.subscribe(listener);
}

/** Longer than a pane command takes once its Space is mounted. */
const MOUNT_REQUEST_MS = 60_000;

/** The Spaces that commands asked this window to mount: each for as long as a
 * command may work in it, and the newest until another is asked for. */
export class DesktopMountRequests {
  private readonly requestedAt = new Map<string, number>();

  add(desktopId: string) {
    this.requestedAt.delete(desktopId);
    this.requestedAt.set(desktopId, Date.now());
  }

  /** The newest last. */
  ids(): string[] {
    const ids = [...this.requestedAt.keys()];
    const since = Date.now() - MOUNT_REQUEST_MS;
    return ids.filter(
      (id, index) =>
        index === ids.length - 1 || (this.requestedAt.get(id) ?? 0) > since,
    );
  }
}

/**
 * The Spaces beside the active one that a window warms ahead of a switch, the
 * next one first. A popout Space lives in its own window: it has no tab here
 * and is nobody's neighbour, so this window mounts it only when it shows it
 * or a request above names it.
 */
export function neighborDesktopIds(
  spaces: readonly { id: string; kind?: string }[],
  activeSpaceId: string | undefined,
): string[] {
  const listed = spaces.filter((space) => space.kind !== "popout");
  const active = listed.findIndex((space) => space.id === activeSpaceId);
  if (active < 0) return [];
  return [listed[active + 1]?.id, listed[active - 1]?.id].filter(
    (id): id is string => id !== undefined,
  );
}
