/** A word a command line reads as an option: a dash or two, then a letter. */
const FLAG_SHAPED = /^--?[A-Za-z]\S*$/;

/** The shared argv message boundary. Options the command still parses may
 * follow text; feedback keeps its existing closed, options-before-text grammar.
 * Option values and leading selectors are not message words. In literal text, only
 * an exact own option following a message word is refused; other dashes stay
 * text. Never split an argv entry to inspect words inside a quoted message.
 * `options` maps each accepted spelling to the number of values it consumes.
 * With `loneFlag`, a message that is one flag-shaped word outside `--` is
 * named instead of taken as text: its writer meant an option.
 */
export function classifyMessageArgs(args, {
  options, leadingPositionals = 0, closed = false, help = false, inlineValues = false,
  literal = false, helpAfterMessage = false, loneFlag = false, parseOptsImpl,
}) {
  let sawMessage = false;
  let onlyFlag;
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
        const acceptsHelp = help && (!sawMessage || helpAfterMessage);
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
    }
    if (leadingPositionals > 0) leadingPositionals--;
    else {
      onlyFlag = !sawMessage && !literal && FLAG_SHAPED.test(token) ? token : undefined;
      sawMessage = true;
    }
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
  if (loneFlag && onlyFlag !== undefined) return { outcome: "lone_flag", token: onlyFlag };
  return { outcome: "ok" };
}

export const isHelpFlag = (token) => token === "--help" || token === "-h";

export const misplacedMessageOption = (token) =>
  `${token} came after the message; put options before the message or before --`;
