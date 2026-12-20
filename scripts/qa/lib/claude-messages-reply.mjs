/** Answer one Messages API request the way the provider streams it: a
 * message of `content` blocks (text, or tool_use with its input), ending
 * with `stopReason`. For QA fixtures that stand in for the provider's API
 * behind a real Claude Code, which joins records that share a message `id`
 * into one message: give each reply of a conversation its own. */
export function replyClaudeMessage(response, model, content, stopReason, id = "msg_fixture") {
  response.writeHead(200, { "content-type": "text/event-stream" });
  const send = (type, data) => response.write(`event: ${type}\ndata: ${JSON.stringify({ type, ...data })}\n\n`);
  send("message_start", { message: { id, type: "message", role: "assistant", content: [], model,
    stop_reason: null, stop_sequence: null, usage: { input_tokens: 1, output_tokens: 1 } } });
  for (const [index, block] of content.entries()) {
    send("content_block_start", { index, content_block: block.type === "text" ? { type: "text", text: "" } : { ...block, input: {} } });
    send("content_block_delta", { index, delta: block.type === "text" ? { type: "text_delta", text: block.text }
      : { type: "input_json_delta", partial_json: JSON.stringify(block.input) } });
    send("content_block_stop", { index });
  }
  send("message_delta", { delta: { stop_reason: stopReason, stop_sequence: null }, usage: { output_tokens: 12 } });
  send("message_stop", {});
  response.end();
}

/** Answer one Messages API request as a login at its weekly usage limit,
 * which resets `resetsInSeconds` from now: the 429 and headers Claude Code
 * reads as that limit, not as a passing rate limit. */
export function replyClaudeLimit(response, resetsInSeconds = 86_400) {
  response.writeHead(429, { "content-type": "application/json",
    "anthropic-ratelimit-unified-status": "rejected",
    "anthropic-ratelimit-unified-reset": String(Math.floor(Date.now() / 1000) + resetsInSeconds),
    "anthropic-ratelimit-unified-representative-claim": "seven_day" });
  response.end(JSON.stringify({ type: "error",
    error: { type: "rate_limit_error", message: "This request would exceed your account's rate limit." } }));
}
