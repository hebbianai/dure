// Whether the server a profile reaches has no Dure backend any more, as after
// it was removed from another computer (#2245). Only certainty counts: the
// server answered, and neither the command the app and the CLI run there nor
// an active release is in the home, with every folder on the way readable.
// What was left half removed, or can't be read, is not gone.

import { ACTIVE_RELEASE } from "./backend-install-host.mjs";
import { DURE_CONTROL_PLANE_GATEWAY, SSH_STDIN_SHELL } from "./backend-transport.mjs";
import { HOST_PATH_CHECKS } from "./host-path-checks.mjs";

const DEADLINE_MS = 15_000;
const GONE = "backend=gone";

/** Reads only, and prints one line. */
const BACKEND_GONE_SCRIPT = `# dure-backend-gone
${HOST_PATH_CHECKS}for path in "${DURE_CONTROL_PLANE_GATEWAY.replace("~", "$HOME")}" "${ACTIVE_RELEASE}"; do
  if closed "$HOME" || closed "\${path%/*}"; then echo backend=unknown; exit 0; fi
  if present "$path"; then echo backend=present; exit 0; fi
done
echo ${GONE}
`;

/** Whether the host that `run` runs a command on has no backend any more.
 * False whenever that can't be told. */
export async function backendIsGone(run) {
  const exchange = await run(SSH_STDIN_SHELL, Buffer.from(BACKEND_GONE_SCRIPT, "utf8"), {
    deadlineMs: DEADLINE_MS,
    maxResponseBytes: 4096,
  });
  return exchange?.kind === "success" && exchange.stdout.toString("utf8").trim() === GONE;
}
