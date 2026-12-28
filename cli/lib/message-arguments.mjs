/** A word a command line reads as an option: a dash or two, then a letter. */
const FLAG_SHAPED = /^--?[A-Za-z]\S*$/;

/** Whether `token` is an option its writer meant. With words after its `=`,
 * as in `--name=Fix phone`, only one of `flags` or a near miss is: a quoted
 * message may start with `--dry-run=false`. */
const meantAsFlag = (token, flags) =>
  FLAG_SHAPED.test(token) || (/^--[A-Za-z][^\s=]*=/.test(token) && nearestFlag(token, flags) !== undefined);

/** The shared argv message boundary. Options the command still parses may
 * follow text; feedback keeps its existing closed, options-before-text grammar.
 * Option values and leading selectors are not message words. In literal text, only
 * an exact own option following a message word is refused; other dashes stay
 * text. Never split an argv entry to inspect words inside a quoted message.
 * `options` maps each accepted spelling to the number of values it consumes.
 */
export function classifyMessageArgs(args, {
  options, leadingPositionals = 0, closed = false, help = false, inlineValues = false,
  literal = false, rejectUnknown = false, parseOptsImpl,
}) {
  let sawMessage = false;
  const text = [];
  for (let index = 0; index < args.length; index++) {
    const token = args[index];
    if (!literal && token === "--") {
      literal = true;
      continue;
    }
    const own = Object.hasOwn(options, token);
    if (own && sawMessage && (literal || closed)) return { outcome: "error", token };
    if (!literal) {
      if (own) {
        const acceptsHelp = help && !sawMessage;
        if (acceptsHelp && isHelpFlag(token)) return { outcome: "help" };
        const consume = options[token];
        if (acceptsHelp && consume > 0) {
          for (let step = 1; step <= consume; step++) {
            if (isHelpFlag(args[index + step])) return { outcome: "help" };
          }
        }
        index += consume;
        continue;
      }
      // Node's parseArgs also accepts --file=PATH. It is not an exact option
      // token, so it is never the misplaced-option case above.
      const equals = token.indexOf("=");
      if (inlineValues && equals > 0 && options[token.slice(0, equals)] === 1) continue;
      if (closed && FLAG_SHAPED.test(token)) return { outcome: "error", token };
      if (rejectUnknown && meantAsFlag(token, Object.keys(options))) return { outcome: "unknown", token };
    }
    if (leadingPositionals > 0) leadingPositionals--;
    else sawMessage = true;
    text.push(token);
  }
  // Feedback's backstop: a shared parser must not silently swallow text
  // that its closed command grammar considers part of the report.
  if (parseOptsImpl) {
    const parsed = parseOptsImpl(args).rest;
    if (text.length !== parsed.length || text.some((word, index) => word !== parsed[index])) {
      return { outcome: "error" };
    }
  }
  return { outcome: "ok" };
}

export const isHelpFlag = (token) => token === "--help" || token === "-h";

/** Only inspect words the parser left as text, before --. This skips all
 * recognized options and their values, even values that look like flags. */
export function flagTakenAsMessage({ rest, literalStart = rest.length }, leadingPositionals = 0, flags = []) {
  return rest.slice(leadingPositionals, literalStart).find((word) => meantAsFlag(word, flags));
}

function editDistance(left, right) {
  let previous = Array.from({ length: right.length + 1 }, (_, index) => index);
  for (let i = 1; i <= left.length; i++) {
    const row = [i];
    for (let j = 1; j <= right.length; j++) {
      row[j] = left[i - 1] === right[j - 1] ? previous[j - 1]
        : 1 + Math.min(previous[j - 1], previous[j], row[j - 1]);
    }
    previous = row;
  }
  return previous[right.length];
}

/** The closest of this command's options. Allow two edits for longer names
 * and one for short names, where a second edit often gives an unrelated flag. */
function nearestFlag(token, flags) {
  const [name] = token.split("=", 1);
  let limit = name.length >= 7 ? 2 : 1;
  let suggestion;
  for (const flag of flags) {
    if (!flag.startsWith("--") || Math.abs(name.length - flag.length) > limit) continue;
    const distance = editDistance(name, flag);
    if (distance <= limit) {
      suggestion = flag;
      limit = distance - 1;
    }
  }
  return suggestion;
}

/** `--host` sets a server up; a command that works with one takes its profile.
 * `dure send` keeps its plain words: its options also serve a message to
 * another computer (`--to-client`), which no profile names. */
const NO_HOST = "Unknown flag --host: a server is named here by its backend profile, as --backend ID. " +
  "dure profiles list shows them.";
const namedByProfile = (flags) => flags.includes("--backend") && !flags.includes("--to-client");

export function unknownMessageFlag(token, flags, subject = "prompt") {
  const advice = subject ? ` To use it as text, put it after -- or quote it inside the ${subject}.` : "";
  if (token.split("=", 1)[0] === "--host" && namedByProfile(flags)) return `${NO_HOST}${advice}`;
  const suggestion = nearestFlag(token, flags);
  const hint = suggestion ? ` Did you mean ${suggestion}?` : "";
  return `Unknown flag ${token}.${hint}${advice}`;
}

export const misplacedMessageOption = (token) =>
  `${token} came after the message; put options before the message or before --`;
