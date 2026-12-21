// The candidates of a selector that fits several Agents, as text shows them.
// A leaf, so a command that prints them needs none of the selection.
import { dureCommandLine } from "./dure-command-line.mjs";
import { nameOrShortId, shortIds } from "./short-id.mjs";

/** Each candidate by name, with the command that selects only it: by its
 * `selector`, or, when no name can, by the Agent ID its exact `retry`
 * carries, whole unless `short` text asks for the beginning that fits no
 * other candidate and is none of the `besides` words, such as the one that
 * selected them all (short-id.mjs). A message --json also carries keeps it
 * whole. */
export function formatRunCandidates(candidates = [], { short = false, besides = [] } = {}) {
  const show = short ? shortIds(candidates.map((candidate) => candidate.agentId), besides) : (id) => id;
  return candidates.flatMap((candidate) => [
    `  ${candidate.name ?? "-"}\t${candidate.project ?? candidate.projectId ?? "-"}\t` +
      `${candidate.state ?? candidate.launchState ?? "-"}`,
    `    ${dureCommandLine(candidate.retry.map((arg) =>
      arg === candidate.agentId ? nameOrShortId(candidate.selector ?? arg, arg, show) : arg))}`,
  ]);
}
