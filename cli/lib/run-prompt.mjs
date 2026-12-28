// What the prompt of a new Run may hold, and what `dure run` says about one
// that can't be sent. The backend refuses a longer prompt too.
import { boundedText, firstControlCharacter } from "./contracts/wire-validation.mjs";
import { readUtf8Input, readUtf8Stdin } from "./text-input.mjs";

export const MAX_RUN_PROMPT_BYTES = 16 * 1024;
const PROMPT_CHARACTERS = Object.freeze({ multiline: true, rejectC1: true });

const grouped = (count) => count.toLocaleString("en-US");

const LONGER_TEXT = "Put longer text in a file on the computer the agent runs on, and name that file in the prompt.";

/** How long a prompt may be and what --lead makes of it, for dure run --help. */
export const RUN_PROMPT_HELP = `--prompt-file PATH reads the prompt from a local UTF-8 file, even with --backend.
Use --prompt-file - or a lone - for piped input until EOF. Use -- - for a literal dash.
File and stdin input keep the prompt off the command line.
Choose one source. Do not also pass prompt text or --prompt.
A prompt holds at most ${grouped(MAX_RUN_PROMPT_BYTES)} bytes (16 KiB); with --lead, the brief Dure adds counts too.
${LONGER_TEXT}
--issue N checks a local Git project's claims when the backend supports them.
It names other live owners and still starts the Run. A fresh terminal start
with an automatic retry key also claims it. Numbers in the prompt have no effect.
--hand-off gives one independent task to a child on this backend.
The first line appears in your conversation and goes to the direct reports you
name with --reporter. Repeat --reporter for each one that sends you reports on
this task. Only the worker gets the rest of the brief. Never include secrets.
With --issue, a single idle direct report with that claim gets the work. Otherwise
a new child asks for its own approvals. A busy owner keeps the task.
During a load episode one handoff can start one child. Repeat the same command
after a lost answer. An uncertain terminal write is never repeated for you.
--lead starts a lead Run: the prompt is the goal, and the CLI prepends the bundled lead
brief, which sends the agent to dure skills get dure-lead — split the goal into tracked
issues, start one worker Run per item in its own worktree, watch them, merge what passes
and report. Only the prompt changes; no other state is created. spawn rejects --lead.
--merge-policy sets how worker pull requests merge: auto (default) lets each worker merge
its own green pull request; review holds every one for a person's approval (a GitHub
approval, or the lead:approved label on the pull request) before the lead merges it, and
puts that rule in every worker brief from the first dispatch. It requires --lead.`;

/** Read locally and only once, before the CLI plans or starts the Run. The
 * usual prompt check includes any lead instructions added after this read. */
export async function readRunPromptFile(path) {
  if (!path || (path.startsWith("-") && path !== "-")) {
    throw new Error("Provide --prompt-file once with a path or - for stdin.");
  }
  if (path === "-" && process.stdin.isTTY) {
    throw new Error("Pipe or redirect the prompt to --prompt-file -.");
  }
  const text = path === "-" ? await readUtf8Stdin() : readUtf8Input(path);
  if (!text.trim()) throw new Error("The prompt is empty.");
  return text;
}

/** Why `prompt` can't start a Run, as the fields its error report adds, or
 * undefined for one that can. A value that is no text at all is the calling
 * code's mistake and has no reason to show. */
export function runPromptRefusal(prompt) {
  if (prompt === undefined || boundedText(prompt, MAX_RUN_PROMPT_BYTES, PROMPT_CHARACTERS)) return undefined;
  if (typeof prompt !== "string" || prompt === "") return {};
  const promptBytes = Buffer.byteLength(prompt, "utf8");
  if (promptBytes > MAX_RUN_PROMPT_BYTES) {
    return {
      disposition: "terminal",
      reasonCode: "prompt_too_long",
      message: `The prompt has ${grouped(promptBytes)} bytes; at most ${grouped(MAX_RUN_PROMPT_BYTES)} fit. ` +
        `Nothing was started. ${LONGER_TEXT}`,
      details: { promptBytes, maxPromptBytes: MAX_RUN_PROMPT_BYTES },
    };
  }
  const codePoint = firstControlCharacter(prompt, PROMPT_CHARACTERS).codePointAt(0);
  const character = `U+${codePoint.toString(16).toUpperCase().padStart(4, "0")}`;
  return {
    disposition: "terminal",
    reasonCode: "prompt_control_character",
    message: `The prompt has the control character ${character}. Nothing was started. ` +
      "Remove it: only tabs and LF line breaks can be in a prompt.",
    details: { character },
  };
}
