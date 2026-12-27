// Which backend a profile reached, beyond its generation (#1995): the
// instance, which is the backend's data scope (`backend.scope`, the same for
// every generation that serves one home), and the Dure release it runs.
//
// After another computer updates a backend, its generation changes and the
// profile is refused as replaced. The same instance on the same or a newer
// release is that update, which this computer may pin by itself; anything
// else needs a person.

import { readBackendHostLinks } from "./backend-host-links.mjs";
import { profileHostLink } from "./backend-profiles.mjs";
import { changeBackendHostLinks } from "./backend-profile-files.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { isBackendRelease, observeBackendRelease } from "./backend-release.mjs";
import { comparePackageVersions } from "./package-version.mjs";

// As `backend_scope.rs` writes and accepts it.
const SCOPE_ID = /^backend-scope-[0-9a-fA-F]{48}$/;

/** Why an automatic re-pin needs a person instead. */
export const AUTOMATIC_REPIN_REFUSALS = Object.freeze({
  unrecorded: "backend_profiles_repin_unrecorded",
  unchecked: "backend_profiles_repin_unchecked",
  otherInstall: "backend_profiles_repin_other_install",
  olderRelease: "backend_profiles_repin_older_release",
});

/** The instance and release of the backend `profile` pins, each null when it
 * could not be read. Asks only that backend, as `request` reaches it. */
export async function observeBackendInstance({
  profile,
  transportOptions = {},
  deadlineMs,
  environment = process.env,
  request = performBackendProfileRequest,
}) {
  const options = { ...transportOptions, ...(deadlineMs === undefined ? {} : { deadlineMs }) };
  let instanceId = null;
  try {
    const response = await request(
      profile,
      { operation: "backend.scope", body: { schemaVersion: 1 } },
      options,
    );
    if (response?.backend?.generation === profile.expected.generation) {
      const scopeId = response.result?.scopeId;
      instanceId = SCOPE_ID.test(scopeId ?? "") ? scopeId : null;
    }
  } catch {
    // An instance that can't be read is not the one recorded.
  }
  const release = await observeBackendRelease({
    profile,
    transportOptions,
    deadlineMs,
    environment,
    request,
  });
  return { instanceId, release: release.state === "reported" ? release.version : null };
}

/** What the current generation of `profile`
 * recorded on its Host link in Dure home `root`: `{ instanceId, release }`,
 * or null when there is no such record. A record of another generation is
 * none: a pin since then, by a Dure before these records or one whose record
 * could not be written, left it stale. */
export function pinnedInstance(root, profile) {
  try {
    const link = profileHostLink(profile, (id) => readBackendHostLinks(root).get(id));
    return link?.generation === profile.expected.generation
      ? { instanceId: link.instanceId, release: link.release }
      : null;
  } catch {
    return null;
  }
}

/**
 * Record on profile `profileId`'s Host link what its pin of `generation`
 * reached: `instanceId` and `release`, for the next automatic re-pin, and
 * `update`, what the app shows, as `lastAutomaticRepin`. An `update` sets it,
 * null takes it out (a person's pin), and undefined keeps it (a pin of the
 * generation it already described). A pin that could not read both takes the
 * earlier record out, and a profile with no link gets none. The pin stands
 * without its record, so a record that can't be written is left out, and a
 * stale one is never read (`pinnedInstance`).
 */
export function recordPinnedInstance(root, profileId, { generation, instanceId, release, update }) {
  try {
    changeBackendHostLinks(root, (links) => {
      const link = links.get(profileId);
      if (link === undefined) return links;
      const { generation: _generation, instanceId: _instance, release: _release, lastAutomaticRepin, ...kept } = link;
      const known = instanceId !== null && release !== null;
      const note = update === undefined ? lastAutomaticRepin : update ?? undefined;
      return new Map(links).set(profileId, Object.freeze({
        ...kept,
        ...(known ? { generation, instanceId, release } : {}),
        ...(note === undefined ? {} : { lastAutomaticRepin: note }),
      }));
    });
  } catch {
    // Left out, as above.
  }
}

/**
 * Whether the backend now `running` is the one `pinned` recorded, updated:
 * the same instance, on the same or a newer release. Null when it is;
 * otherwise the refusal that says which check failed, or that one of them
 * could not be made because the backend's instance or release could not be
 * read.
 */
export function automaticRepinRefusal(pinned, running) {
  if (!SCOPE_ID.test(pinned?.instanceId ?? "") || !isBackendRelease(pinned.release)) {
    return AUTOMATIC_REPIN_REFUSALS.unrecorded;
  }
  if (running.instanceId === null || running.release === null) return AUTOMATIC_REPIN_REFUSALS.unchecked;
  if (running.instanceId !== pinned.instanceId) return AUTOMATIC_REPIN_REFUSALS.otherInstall;
  return comparePackageVersions(running.release, pinned.release) < 0
    ? AUTOMATIC_REPIN_REFUSALS.olderRelease
    : null;
}
