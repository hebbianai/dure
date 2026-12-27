import { inspectSkills } from "./skill-install.mjs";

/**
 * `dure doctor`'s skills: every shipped skill on every present provider, as
 * `dure skills status` reads them, and the commands that change them.
 * `refreshCommand` is there when a skill can follow an update unasked.
 * dure-orchestration stays out: the orchestration-integration dependency
 * reports it, with more evidence, and one fact has one owner.
 *
 * The app runs these commands only when they match its own copies verbatim
 * (src/lib/agents/agentEnvironment.ts), so never reword them.
 */
export function skillsDependency({ home }) {
  const { skills } = inspectSkills({ home });
  return {
    id: "dure-skills",
    label: "Dure skills",
    ok: skills.every((skill) => skill.state === "current"),
    fixCommand: "dure skills install --global",
    updateCommand: "dure skills update --all --global",
    refreshCommand: skills.some((skill) => skill.refreshable) ? "dure skills refresh --global" : null,
    details: skills.map(({ provider, name, state, target }) => ({
      provider,
      name,
      state,
      target,
      fixCommand: `dure skills install ${name} --global --provider ${provider}`,
      updateCommand: `dure skills update ${name} --global --provider ${provider}`,
    })),
  };
}
