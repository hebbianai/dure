import fs from "node:fs";
import path from "node:path";
import { appControlDirectory } from "./app-control-location.mjs";

/** The lifecycle extensions Dure places in a provider's own home, where the
 * provider offers no per-launch location for them. Each is versioned, holds
 * only Dure's files, and does nothing in a session Dure did not start. Both
 * agy lifecycle versions may be there at once: a channel before the second
 * still installs the first, and each launch selects only its own. Beside the
 * second, the inbox's server plugin runs Dure's native relay directly
 * (`dure-inbox-v2`; `dure-inbox-v1` is its superseded Node wrapper), and the
 * read plugin lets agy read that inbox without a question. The installer the
 * app keeps in its channel folder takes out every plugin Dure wrote
 * (`--remove`), and Dure's next launch of that provider adds its own back. */
const LIFECYCLE_EXTENSIONS = Object.freeze([
  "dure-lifecycle-v2", "dure-inbox-v2", "dure-inbox-read-v2",
  "dure-inbox-v1", "dure-inbox-read-v1", "dure-orchestration-v1", "dure-lifecycle-v1",
].map((name) =>
  Object.freeze({
    provider: "antigravity",
    name,
    location: Object.freeze([".gemini", "config", "plugins", name]),
    installer: "managed-antigravity-plugin.mjs",
    providerRemoveCommand: `agy plugin uninstall ${name}`,
  })));

/** Where each lies, relative to the person's home, or to the folder of the
 * account an agy session runs with. The doctor doesn't report Gemini's
 * legacy copy or registered extensions, or Qwen's extension. */
export const LIFECYCLE_EXTENSION_LOCATIONS = Object.freeze([
  ...LIFECYCLE_EXTENSIONS.map(({ location }) => location.join("/")),
  ".gemini/extensions/dure-lifecycle-v1",
  ".gemini/extensions/dure-lifecycle-v2",
  ".qwen/extensions/dure-lifecycle-v1",
]);

/** Provider homes are shared by the stable and development channels. */
export function lastChannel(releases, dureHome, entries) {
  return [releases, dureHome].every((folder) => entries(path.join(folder, "channels")).length === 0);
}

/** Only the Windows uninstaller removes Qwen Code's Windows extension. */
export const WINDOWS_LIFECYCLE_EXTENSION_LOCATIONS = Object.freeze([
  ...LIFECYCLE_EXTENSION_LOCATIONS,
  ".qwen/extensions/dure-lifecycle-windows-v1",
]);

/** Launch-local plugins and Gemini's installable source live beside the
 * app's hooks or inside the backend's own set. */
export const CONTROL_EXTENSION_LOCATIONS = Object.freeze([
  "cursor-plugins",
  "managed-backend-hooks/cursor-plugins",
  "gemini-extensions",
  "managed-backend-hooks/gemini-extensions",
]);

/** Whether `location` is `kind`; one Dure cannot read counts as absent, so a
 * provider home in an odd state never stops the doctor. */
function exists(location, kind) {
  try {
    const stat = fs.lstatSync(location, { throwIfNoEntry: false });
    return kind === "directory" ? stat?.isDirectory() === true : stat?.isFile() === true;
  } catch {
    return false;
  }
}

/** What the agy plugins can't do, said beside them. */
const AGY_PLUGIN_NOTES = Object.freeze([
  "Without Dure's stable CLI on this computer, agy gets no inbox server plugin and shows no error, " +
    "and tracked messages to agy agents are not available.",
  "If the Dure install is deleted by hand, agy shows one server that fails to start until Dure's " +
    "next agy launch removes that plugin.",
]);

function shellWord(value) {
  return `'${value.replaceAll("'", `'"'"'`)}'`;
}

function defaultControlDirectory() {
  try {
    return appControlDirectory();
  } catch {
    return null;
  }
}

/** The command that takes `extension` out of the person's own home: the
 * channel's installer when the app has written it here, else the provider's
 * own command. */
function removeCommand(extension, controlDirectory) {
  const installer = controlDirectory ? path.join(controlDirectory, extension.installer) : null;
  return installer && exists(installer, "file")
    ? `node ${shellWord(installer)} --remove`
    : extension.providerRemoveCommand;
}

/** `dure doctor`'s report of the extensions present in `home`. */
export function providerLifecycleExtensionsDependency({ home, controlDirectory = defaultControlDirectory() }) {
  return {
    id: "provider-lifecycle-extensions",
    label: "provider lifecycle extensions",
    ok: true,
    guidance:
      "Dure adds these when it starts the provider; they report a session's turns to Dure and give it its Dure inbox, and do nothing in sessions Dure did not start.",
    details: LIFECYCLE_EXTENSIONS.map((extension) => {
      const location = path.join(home, ...extension.location);
      return {
        provider: extension.provider,
        name: extension.name,
        path: location,
        installed: exists(location, "directory"),
        removeCommand: removeCommand(extension, controlDirectory),
      };
    }),
    notes: AGY_PLUGIN_NOTES,
  };
}

/** The doctor lines for the extensions that are installed, then what they
 * can't do. */
export function providerLifecycleExtensionLines(dependency) {
  const lines = dependency.details
    .filter((detail) => detail.installed)
    .map((detail) =>
      `    ${detail.provider} plugin ${detail.name} — installed at ${detail.path}; remove with: ${detail.removeCommand} ` +
      "(Dure adds it again when it next starts this provider)",
    );
  return lines.length === 0 ? [] : [...lines, ...(dependency.notes ?? []).map((note) => `      ${note}`)];
}
