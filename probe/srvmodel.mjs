// On the Linux server: a stand-in for the model, which answers with the last words of the person.
import http from "node:http";
import { replyCodexResponse } from "./codex-responses-reply.mjs";
let count = 0;
http.createServer(async (request, response) => {
  let bytes = ""; for await (const chunk of request) bytes += chunk;
  if (request.method !== "POST" || !/responses/.test(request.url)) { response.writeHead(404); response.end("{}"); return; }
  const asked = (JSON.parse(bytes).input ?? []).filter((one) => one.role === "user").flatMap((one) => one.content ?? []).map((one) => one.text ?? "").filter(Boolean).at(-1) ?? "";
  count += 1; const said = /(first|second|third|fourth) words/.exec(asked.split("\n").reverse().join("\n"))?.[0] ?? "something else";
  replyCodexResponse(response, { type: "message", id: `item-${count}`, role: "assistant", content: [{ type: "output_text", text: `ANSWER: ${said}` }] }, `response-${count}`);
}).listen(18080, "127.0.0.1");
