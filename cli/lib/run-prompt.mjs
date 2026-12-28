// What the prompt of a new Run may hold, and what `dure run` says about one
// that can't be sent. The backend refuses a longer prompt too.
import { boundedText, firstControlCharacter } from "./contracts/wire-validation.mjs";
import { readUtf8Input, readUtf8Stdin } from "./text-input.mjs";

export const MAX_RUN_PROMPT_BYTES = 16 * 1024;
const PROMPT_CHARACTERS = Object.freeze({ multiline: true, rejectC1: true });

const grouped = (count) => count.toLocaleString("en-US");

const LONGER_TEXT = "Put longer text in a file on the computer the agent runs on, and name that file in the prompt.";

/** How to supply the task, for dure run --help. */
export const RUN_PROMPT_HELP = `  --prompt-file PATH  Read local UTF-8. Use --prompt-file - or - for stdin.
  A prompt holds at most ${grouped(MAX_RUN_PROMPT_BYTES)} bytes (16 KiB) including any lead brief.
  Give it once. Options may follow it before --. Unknown flags go after --
  or inside quoted text. After --, no separate option may follow the prompt.
  Use -- - for a literal dash.`;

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
