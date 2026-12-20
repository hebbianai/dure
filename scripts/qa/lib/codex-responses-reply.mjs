/** Answer one Responses API request the way Codex reads it from a model: a
 * response whose one output is `item` (a message, or a function call with its
 * `call_id` and `arguments`), as server-sent events. For QA fixtures that
 * stand in for the model behind a real Codex. */
export function replyCodexResponse(response, item, id = "response-1") {
  const done = { id, object: "response", status: "completed", output: [item],
    usage: { input_tokens: 1, output_tokens: 1, total_tokens: 2 } };
  response.writeHead(200, { "content-type": "text/event-stream" });
  const send = (type, data) => response.write(`event: ${type}\ndata: ${JSON.stringify({ type, ...data })}\n\n`);
  send("response.created", { response: { ...done, status: "in_progress", output: [] } });
  send("response.output_item.done", { output_index: 0, item });
  send("response.completed", { response: done });
  response.end();
}
