// `dure skills get <name> [topic]`: reads a guide this CLI ships, or one topic
// page of it. A guide is the page every agent reads; a topic page holds the fine
// print of one subject and sits beside it, in the same bundle
// (`skills/<name>/topics/<topic>.md`), so only the agent that needs it reads it.
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";

const WORD = /^[a-z][a-z0-9-]*$/;

/** Skills whose installed SKILL.md is only a discovery stub. Their full guide
 *  must be present in this same CLI bundle; never fall back to the stub. */
const STUB_SKILLS = ["dure", "dure-browser"];

/** The topic pages of a bundled skill, sorted: the files a request can name.
 *  A skill without a topics folder has none. */
function topicNames(src, name) {
  try {
    return readdirSync(join(src, name, "topics"))
      .filter((file) => file.endsWith(".md"))
      .map((file) => file.slice(0, -".md".length))
      .filter((topic) => WORD.test(topic))
      .sort();
  } catch {
    return [];
  }
}

/**
 * Resolves the raw arguments after `dure skills` (without `--json`) to
 * `{ name, topic, markdown }`, or to `{ error }` with the sentence to print:
 * `usage` for a malformed request, and for an unknown topic the topics there are.
 */
export function readBundledGuide({ src, args, usage }) {
  const [sub, name, topic] = args;
  if (args.length < 2 || args.length > 3 || sub !== "get" || !WORD.test(name ?? "") || (topic !== undefined && !WORD.test(topic))) {
    return { error: usage };
  }
  if (!existsSync(join(src, name, "SKILL.md"))) {
    return { error: `Bundled skill '${name}' was not found. List skills with: dure skills list` };
  }
  if (topic !== undefined) {
    const topics = topicNames(src, name);
    if (!topics.includes(topic)) {
      return {
        error: topics.length
          ? `The '${name}' guide has no topic '${topic}'. Its topics: ${topics.join(", ")}`
          : `The '${name}' guide has no topics. Read it with: dure skills get ${name}`,
      };
    }
  }
  const file = topic !== undefined ? join("topics", `${topic}.md`) : STUB_SKILLS.includes(name) ? "GUIDE.md" : "SKILL.md";
  try {
    return { name, topic, markdown: readFileSync(join(src, name, file), "utf8") };
  } catch {
    return { error: `Bundled guide '${name}' is unreadable. Update this Dure CLI installation.` };
  }
}
