// The temporary names under which the CLI writes its private profile files.
import { randomUUID } from "node:crypto";
import { basename, dirname, join } from "node:path";
import { ownsEntry } from "./app-control-location.mjs";

export const BACKEND_PROFILES_FILE = "backend-profiles.json";

// Both profile publishers use a lowercase v4 UUID. Reconstruct the whole
// name so the reader accepts exactly the writer's spelling.
export function profileFileStaging(folder, stem) {
  const fileName = (uuid) => `.${stem}-${uuid}.tmp`;
  return {
    folder,
    ownsEntry,
    newPath: () => join(folder, fileName(randomUUID())),
    matches(name) {
      const uuid = /[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}/u.exec(name);
      return uuid !== null && name === fileName(uuid[0]);
    },
  };
}

export function profileCatalogStaging(path) {
  if (basename(path) === BACKEND_PROFILES_FILE) return profileFileStaging(dirname(path), "backend-profiles");
}
