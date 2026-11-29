/** The Host draft guard's command-line options, shared by every command
 * that writes automated input to a terminal (`dure send`, `dure enter`,
 * `dure send-keys`), so each waits and opts out the same way. */

const DEFAULT_DRAFT_WAIT_SECONDS = 30;
const MAX_DRAFT_WAIT_SECONDS = 60;

/** Draft-guard options precede `--` like the other send flags. The guard is
 * on by default; only an explicit --ignore-draft writes unguarded input. */
export function extractDraftGuard(args) {
  const remaining = [];
  let waitSeconds;
  let ignore = false;
  for (let index = 0; index < args.length; index += 1) {
    const argument = args[index];
    if (argument === "--") {
      remaining.push(...args.slice(index));
      break;
    }
    if (argument === "--ignore-draft") {
      ignore = true;
      continue;
    }
    if (argument === "--draft-wait") {
      const value = args[++index];
      if (value === undefined || !/^(0|[1-9][0-9]*)$/.test(value) || Number(value) > MAX_DRAFT_WAIT_SECONDS) {
        throw new Error(`--draft-wait requires whole seconds from 0 to ${MAX_DRAFT_WAIT_SECONDS}`);
      }
      waitSeconds = Number(value);
      continue;
    }
    remaining.push(argument);
  }
  if (ignore && waitSeconds !== undefined) throw new Error("Choose either --draft-wait or --ignore-draft");
  return {
    remaining,
    flag: ignore ? "--ignore-draft" : waitSeconds !== undefined ? "--draft-wait" : undefined,
    draftGuard: ignore ? null : { waitMs: (waitSeconds ?? DEFAULT_DRAFT_WAIT_SECONDS) * 1000 },
  };
}

/** Says on stderr that guarded input reached `name` as ordinary input, and
 * what enables the guard; the delivery receipt stays as it was. */
export function warnUnguardedDelivery(command, name, cause) {
  process.stderr.write(
    `${command}: warning: ${name} was sent without waiting for an unsubmitted user draft; ` +
      `${cause} to enable the guard.\n`,
  );
}
