import fs from "node:fs";
import path from "node:path";

/** The lifecycle extensions Dure places in a provider's own home, where the
 * provider offers no per-launch location for them. Each is versioned, holds
 * only Dure's files, and does nothing in a session Dure did not start; the
 * provider's own command takes it out, and Dure's next launch of that
 * provider adds it back. */
const LIFECYCLE_EXTENSIONS = Object.freeze([
  Object.freeze({
    provider: "antigravity",
    location: Object.freeze([".gemini", "config", "plugins", "dure-lifecycle-v1"]),
    removeCommand: "agy plugin uninstall dure-lifecycle-v1",
  }),
]);

/** Whether `location` is a folder; one Dure cannot read counts as absent,
 * so a provider home in an odd state never stops the doctor. */
function isDirectory(location) {
  try {
    return fs.lstatSync(location, { throwIfNoEntry: false })?.isDirectory() === true;
  } catch {
    return false;
  }
}

/** `dure doctor`'s report of the extensions present in `home`. */
export function providerLifecycleExtensionsDependency({ home }) {
  return {
    id: "provider-lifecycle-extensions",
    label: "provider lifecycle extensions",
    ok: true,
    guidance:
      "Dure adds these when it starts the provider; they report a session's turns to Dure and do nothing in sessions Dure did not start.",
    details: LIFECYCLE_EXTENSIONS.map((extension) => {
      const location = path.join(home, ...extension.location);
      return {
        provider: extension.provider,
        path: location,
        installed: isDirectory(location),
        removeCommand: extension.removeCommand,
      };
    }),
  };
}

/** The doctor lines for the extensions that are installed. */
export function providerLifecycleExtensionLines(dependency) {
  return dependency.details
    .filter((detail) => detail.installed)
    .map((detail) =>
      `    ${detail.provider} — installed at ${detail.path}; remove with: ${detail.removeCommand} ` +
      "(Dure adds it again when it next starts this provider)",
    );
}
