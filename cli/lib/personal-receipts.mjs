/** A page's optional receipt projection. Unknown states never imply Read. */
export function messagesWithReceipts(page) {
  const receipts = new Map((Array.isArray(page?.receipts) ? page.receipts : [])
    .filter(receipt => Number.isSafeInteger(receipt?.seq) && receipt.seq > 0)
    .map(receipt => [receipt.seq, ["read", "answered"].includes(receipt.status) ? receipt.status : "sent"]));
  return (Array.isArray(page?.messages) ? page.messages : []).map(message => {
    const receipt = receipts.get(message.seq);
    return receipt ? { ...message, receipt } : message;
  });
}

/** The same authorized pages the app reads, with one bounded query budget. */
export async function unansweredByAgent(ask, maximumReads = 64) {
  const conversations = [];
  let left = maximumReads;
  let after;
  let complete = false;
  while (left-- > 0) {
    const page = await ask({ read: "recent", kinds: ["dm"], limit: 50, ...(after ? { after } : {}) });
    if (page.refused) return page;
    conversations.push(...(page.done?.items ?? []));
    after = page.done?.next;
    if (!after) { complete = true; break; }
  }
  const agents = [];
  for (const conversation of conversations) {
    const agent = conversation.with?.find(party => party.kind === "agent");
    if (!agent) continue;
    let range = "latest";
    let finished = false;
    const messages = [];
    while (left-- > 0) {
      const result = await ask({ read: "messages", conversation: conversation.conversation, range, limit: 50 });
      if (result.refused) return result;
      const page = result.done;
      const rows = messagesWithReceipts(page);
      const person = rows.filter(message => message.author !== agent.principal && message.deletedAtMs === undefined);
      messages.unshift(...person.filter(message => message.receipt !== "answered").map(message => ({
        seq: message.seq, body: message.body, createdAtMs: message.createdAtMs, status: message.receipt ?? "sent",
      })));
      if (!page?.more || rows.length === 0 || person.some(message => message.receipt === "answered")) {
        finished = true;
        break;
      }
      range = { before: rows[0].seq };
    }
    complete &&= finished;
    if (messages.length > 0) agents.push({ agentId: agent.agentId, name: agent.name ?? agent.agentId ?? agent.principal,
      conversation: conversation.conversation, messages });
  }
  return { agents, complete };
}

export function unansweredText(result) {
  const lines = result.agents.flatMap(agent => [
    `${agent.name}: ${agent.messages.length} unanswered`,
    ...agent.messages.map(message => `  ${message.seq}  ${message.status === "read" ? "Read" : "Sent"}  ${String(message.body ?? "").split("\n")[0].slice(0, 160)}`),
  ]);
  if (lines.length === 0) lines.push(result.complete ? "No unanswered messages." : "No unanswered messages in the pages read.");
  if (!result.complete) lines.push("More conversations or messages were not read.");
  return lines.join("\n");
}
