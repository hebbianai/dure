import { unlistedTerminal } from "./agent-terminal.mjs";
import { requestWithin } from "./backend-query-context.mjs";
import { checkedIdempotencyKey } from "./cli-options.mjs";
import { missingOptionValue } from "./option-value.mjs";
import { qualifiedAgentName } from "./client-registry.mjs";
import { extractDraftGuard } from "./draft-guard-options.mjs";
import { chooseLiveAgent } from "./live-agent-choice.mjs";
import { isHelpFlag } from "./message-arguments.mjs";
import { ambiguousSelectionText } from "./run-agent-selection.mjs";
import { warnUnguarded } from "./send-command.mjs";
import { SendFailure } from "./send-failure.mjs";
import { followingSuccessor } from "./send-successor.mjs";

const ENTER_HELP = `dure enter — Submit what stands at an agent's prompt

Usage: dure enter <name> [options]

Options:
  --draft-wait SECONDS   Wait up to SECONDS (0-60, default 30) for unsubmitted user input
                         or an open prompt or dialog to clear
  --ignore-draft         Send Enter over unsubmitted input, which it submits; a current local
                         session still holds it for an open question, prompt or dialog,
                         or what the user's Enter opened
  --window-label LABEL   Select the app window for input delivery
  --idempotency-key KEY  Reuse an input key through the running app broker
  -h, --help             Show this help

Sends one Enter to an Agent by its name, its ID or its Session ID, for a prompt that spawn or delivery left
unsubmitted. The Enter is guarded as dure send is: while the user has typed text they
have not submitted, or the agent reports a question or approval prompt, or shows a dialog
its program reports open, or what their last Enter opened may still be on screen, it
waits up to --draft-wait and then fails with
hmux_input_draft_pending and nothing written. --ignore-draft sends the Enter over the
user's draft and submits whatever is typed, so use it only when the user asks. A current
local session still holds it up to --draft-wait for a question, approval prompt or dialog, and
for what the user's last Enter opened; through the Dure app or to an older session it goes as typed and answers what is open
(dure send-keys --ignore-draft answers one on purpose, when the user asks you to).
Text sent with dure send --no-enter is such a draft too: the Host cannot tell it from the
user's, so no wait clears it. To submit it, check with dure read that only your text
stands at the prompt, then use --ignore-draft.

A session started before the guard gets an unguarded Enter and a warning on stderr. A
session whose Host predates Dure 0.2.76 guards drafts and reported prompts but not a
dialog its program reports; restart it to guard dialogs too. One started before guarded
writes over a draft takes --ignore-draft's Enter unguarded, with a warning. dure send-keys
waits for the same guard before each Enter or digit and takes the same options, except
that its --ignore-draft writes the keys as typed and takes no --draft-wait.
`;

/** `dure enter`: one Enter to the terminal an Agent runs in now, written through
 * the same Host draft guard as `dure send` (a guarded write with no text), so
 * it never submits a person's draft unless --ignore-draft says so, and never
 * answers a prompt or dialog meant for them where the Host guards it. */
export async function runEnterCommand(args, { parseOptions, loadRegistry, send, sendExactSession, targetBackend, findSuccessor,
  requestBackend, fail, environment = process.env }) {
  if (args.some(isHelpFlag)) {
    process.stdout.write(ENTER_HELP);
    return;
  }
  let guard;
  try {
    guard = extractDraftGuard(args);
  } catch (error) {
    return fail(error.message);
  }
  const opts = parseOptions(guard.remaining);
  checkedIdempotencyKey(parseOptions(args).idempotencyKey, fail);
  if (opts.missingValue) return fail(missingOptionValue(opts.missingValue));
  const [name] = opts.rest;
  if (!name) return fail("An agent name is required.");
  const registry = loadRegistry();
  // The app's list can answer alone, so a busy backend doesn't hold the key up.
  const lookup = requestWithin({ deadlineMs: 5_000 }, requestBackend);
  const retry = (agentId) => ["enter", agentId];
  const { agent, error: refused } = await chooseLiveAgent({ selector: name, registry, retry,
    callerSessionId: environment.HMUX_SESSION_ID, backendOf: targetBackend, requestBackend: lookup });
  if (refused) return fail(ambiguousSelectionText(refused));
  const enterSession = ({ sessionId, workspaceId }, notAgent) => sendExactSession(sessionId, "",
    { ...opts, windowLabel: undefined, enter: true, workspace: workspaceId, draftGuard: guard.draftGuard, notAgent });
  let input;
  try {
    if (agent) {
      input = await followingSuccessor(agent, {
        first: () => send(registry, agent, "", true, opts.windowLabel, opts.idempotencyKey, guard.draftGuard),
        successor: (found) => enterSession(found),
      }, { registry, opts, findSuccessor });
    } else {
      const found = await unlistedTerminal(name, { registry, retry, resolveBackend: targetBackend, requestBackend: lookup });
      if (found.failure) return fail(found.failure.message);
      input = await enterSession(found.session, found.notAgent);
    }
  } catch (error) {
    if (!(error instanceof SendFailure)) throw error;
    return fail(error.message);
  }
  warnUnguarded("dure enter", agent ?? { name }, input, guard.draftGuard);
  process.stdout.write(`\x1b[32m✓\x1b[0m Sent Enter to ${agent ? qualifiedAgentName(agent) : name}\n`);
}
