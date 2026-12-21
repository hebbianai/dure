// `dure channel read CHANNEL N`: message N with its thread, small enough
// for an agent to read at a wake (#2651, design 5): the thread's first
// message and its last few replies, and N where it falls among them.

/** How many of a thread's newest replies are read. */
const NEWEST_REPLIES = 3;
/** The most of message N's text shown, in bytes. */
const ASKED_BYTES = 2048;
/** The most of any other message's text shown, in bytes: with N's, the
 * thread stays near 4 KiB. */
const AROUND_BYTES = 480;

/**
 * Message `seq` and its thread, through `ask` (a query of the workspace):
 * `{ asked, root, messages, earlier }`, the messages in sequence order and
 * `earlier` the replies left out before the newest. `{ missing: true }`
 * when the speaker reads no such message; `{ refused }` as the workspace
 * said.
 */
export async function readThread(ask, conversation, seq) {
  const one = async (at) => {
    const page = await ask({ read: "messages", conversation, range: { after: at - 1 }, limit: 1 });
    if (page.refused) return page;
    const [found] = page.done?.messages ?? [];
    return { message: found?.seq === at ? found : undefined };
  };
  const asked = await one(seq);
  if (asked.refused) return asked;
  if (!asked.message) return { missing: true };
  const rootSeq = asked.message.threadRoot ?? seq;
  const root = rootSeq === seq ? asked : await one(rootSeq);
  if (root.refused) return root;
  const messages = new Map([[asked.message.seq, asked.message]]);
  if (root.message) messages.set(rootSeq, root.message);
  const replies = root.message?.replies ?? 0;
  if (replies > 0) {
    const newest = await ask({
      read: "thread",
      conversation,
      root: rootSeq,
      range: "latest",
      limit: NEWEST_REPLIES,
    });
    if (newest.refused) return newest;
    for (const reply of newest.done?.messages ?? []) messages.set(reply.seq, reply);
  }
  const shown = [...messages.values()].sort((a, b) => a.seq - b.seq);
  const shownReplies = shown.filter((message) => message.seq !== rootSeq).length;
  return {
    asked: seq,
    root: rootSeq,
    messages: shown,
    earlier: Math.max(0, replies - shownReplies),
  };
}

/** `text` cut to at most `bytes` bytes of UTF-8, on a character, with … when
 * it was cut. */
function cutText(text, bytes) {
  if (Buffer.byteLength(text) <= bytes) return text;
  let kept = "";
  let used = Buffer.byteLength("…");
  for (const character of text) {
    used += Buffer.byteLength(character);
    if (used > bytes) break;
    kept += character;
  }
  return `${kept}…`;
}

/** A bounded recent page, in the same oldest-to-newest order as Work. */
export function recentText(conversation, page, nameOf) {
  const where = conversation.kind === "dm" ? `The person (${conversation.id})` : `#${conversation.name ?? conversation.id}`;
  const lines = [`${where}, latest ${page.messages.length} messages${page.more ? " (older messages remain)" : ""}:`];
  for (const message of page.messages) {
    const body = message.deletedAtMs !== undefined ? "(deleted)" : cutText(message.body || "(files only)", ASKED_BYTES);
    lines.push(`${message.seq}  ${nameOf(message.author)}: ${body}`);
    if (message.receipt) lines.push(`    ${message.receipt[0].toUpperCase()}${message.receipt.slice(1)}`);
  }
  return lines.join("\n");
}

/** The thread as text, each message by its number and author's name. */
export function threadText(channelName, thread, nameOf) {
  const { asked, root, messages, earlier } = thread;
  const where = asked === root ? `message ${asked}` : `message ${asked}, in the thread of message ${root}`;
  const left = earlier > 0 ? ` (${earlier} earlier ${earlier === 1 ? "reply" : "replies"} not shown)` : "";
  const lines = [`#${channelName}, ${where}${left}:`];
  for (const message of messages) {
    const mark = message.seq === asked ? "→" : " ";
    const body = message.deletedAtMs !== undefined
      ? "(deleted)"
      : message.body
        ? cutText(message.body, message.seq === asked ? ASKED_BYTES : AROUND_BYTES)
        : "(files only)";
    const [first, ...rest] = body.split("\n");
    lines.push(`${mark} ${message.seq}  ${nameOf(message.author)}: ${first}`);
    for (const line of rest) lines.push(`      ${line}`);
  }
  return lines.join("\n");
}

/** The thread for --json: every message whole, its author by principal
 * and name. */
export function threadJson(thread, nameOf, agentOf) {
  return {
    seq: thread.asked,
    thread: thread.root,
    earlier: thread.earlier,
    messages: thread.messages.map((message) => ({
      seq: message.seq,
      ...(message.threadRoot === undefined ? {} : { threadRoot: message.threadRoot }),
      author: {
        principal: message.author,
        name: nameOf(message.author),
        ...(agentOf(message.author) ? { agentId: agentOf(message.author) } : {}),
      },
      body: message.body,
      createdAtMs: message.createdAtMs,
      ...(message.deletedAtMs === undefined ? {} : { deleted: true }),
    })),
  };
}
