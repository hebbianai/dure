import { readFileSync } from "node:fs";

// Clients and backends update independently, so a build may advertise only as
// many capabilities as the oldest reader still in use accepts (CONTRIBUTING.md,
// "Backend capabilities"). Readers accept far more than builds advertise; the
// advertised limit rises only after every reader in use has the larger accept
// limit. Rust embeds the same JSON integers in dure-app-protocol.
function readLimit(url) {
  return JSON.parse(readFileSync(url, "utf8"));
}

/** How many capabilities this build's own manifest may list. */
export const MAX_ADVERTISED_BACKEND_CAPABILITIES_V1 = readLimit(
  new URL("./backend-capability-limit.json", import.meta.url),
);

/** How many capabilities this build accepts in a list it reads from elsewhere:
 * a backend's handshake, a request's requirements or a stored profile. */
export const MAX_ACCEPTED_BACKEND_CAPABILITIES_V1 = readLimit(
  new URL("./backend-capability-accept-limit.json", import.meta.url),
);
