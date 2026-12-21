// What the prompt of a new Run may hold, and what `dure run` says about one
// that can't be sent. The backend refuses a longer prompt too.
import { boundedText, firstControlCharacter } from "./contracts/wire-validation.mjs";
import { MAX_TEXT_INPUT_BYTES, readUtf8Input, readUtf8Stdin } from "./text-input.mjs";

export const MAX_RUN_PROMPT_BYTES = 16 * 1024;
const PROMPT_CHARACTERS = Object.freeze({ multiline: true, rejectC1: true });

const grouped = (count) => count.toLocaleString("en-US");

const LONGER_TEXT = "Put longer text in a file on the computer the agent runs on, and name that file in the prompt.";

/** How long a prompt may be and what --lead makes of it, for dure run --help. */
export const RUN_PROMPT_HELP = `A prompt holds at most ${grouped(MAX_RUN_PROMPT_BYTES)} bytes (16 KiB); with --lead, the brief Dure adds counts too.
${LONGER_TEXT}
--prompt-file PATH reads the brief from a UTF-8 file, and --prompt-file - or a lone - reads it from stdin, so no process command line holds it.
--lead starts a lead Run: the prompt is the goal, and the CLI prepends the bundled lead
brief, which sends the agent to dure skills get dure-lead — split the goal into tracked
issues, start one worker Run per item in its own worktree, watch them, merge what passes
and report. Only the prompt changes; no other state is created. spawn rejects --lead.
--merge-policy sets how worker pull requests merge: auto (default) lets each worker merge
its own green pull request; review holds every one for a person's approval (a GitHub
approval, or the lead:approved label on the pull request) before the lead merges it, and
puts that rule in every worker brief from the first dispatch. It requires --lead.`;

/** Reads a `dure run` / `dure spawn` prompt from `--prompt-file`, `-` (stdin),
 * legacy `--prompt`, or positional words. Returns `{ prompt, positionalPrompt }`
 * or `{ usageError: true }` for conflicting/missing option syntax, or
 * `{ error }` when reading stdin or the file fails. */
export async function readRunPrompt(opts, { legacySpawn = false, stdin = process.stdin } = {}) {
  const positionalPrompt = opts.rest.join(" ");
  const wantsFile = opts.promptFileSpecified === true;
  const wantsPositionalStdin = !wantsFile && !(legacySpawn && opts.prompt) &&
    opts.rest.length === 1 && opts.rest[0] === "-";
  if (wantsFile && (!opts.promptFile || opts.rest.length > 0 || (legacySpawn && Boolean(opts.prompt)))) {
    return { usageError: true };
  }
  if (!wantsFile && !wantsPositionalStdin) {
    return {
      positionalPrompt,
      prompt: legacySpawn ? opts.prompt || positionalPrompt : positionalPrompt,
    };
  }
  const fromStdin = wantsPositionalStdin || opts.promptFile === "-";
  if (fromStdin && stdin?.isTTY === true) {
    return {
      error: Object.assign(
        new Error("Reading the prompt from stdin requires piped or redirected input, terminated by EOF."),
        { code: "run_prompt_stdin_tty" },
      ),
    };
  }
  try {
    const prompt = fromStdin
      ? await readUtf8Stdin(MAX_TEXT_INPUT_BYTES, stdin)
      : readUtf8Input(opts.promptFile, MAX_TEXT_INPUT_BYTES);
    return { positionalPrompt: "", prompt };
  } catch (cause) {
    return {
      error: Object.assign(
        new Error(`Could not read prompt ${fromStdin ? "from stdin" : `from ${opts.promptFile}`}: ${cause.message}`),
        { code: "run_prompt_input_failed", cause },
      ),
    };
  }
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
