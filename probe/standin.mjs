// A signed-in Claude that no real account backs, as a process of its own. Throwaway.
import { randomUUID } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
const { startClaudeLoginStandin } = await import("../scripts/qa/lib/claude-login-standin.mjs");
const { replyClaudeMessage } = await import("../scripts/qa/lib/claude-messages-reply.mjs");
const [root, home, ...projects] = process.argv.slice(2);
const log = (value) => fs.appendFileSync(path.join(root, "requests.log"), `${JSON.stringify(value)}\n`);
const standin = await startClaudeLoginStandin({ root, answer(body, login, response) {
  const last = JSON.stringify(body.messages?.findLast((message) => message.role === "user") ?? "");
  const main = body.tools?.some((tool) => tool.name === "Read") === true;
  log({ main, last: last.slice(-400), tools: main ? body.tools.map((tool) => tool.name).join(" ") : undefined });
  const read = main && /READ:([^"]+?)\./.exec(last);
  const content = read && !last.includes("tool_result")
    ? [{ type: "tool_use", id: `toolu_${randomUUID().replaceAll("-", "").slice(0, 24)}`, name: "Read", input: { file_path: path.join(/(?:Primary w|W)orking directory: ([^\n]+)/.exec(JSON.stringify(body.system ?? "").replaceAll("\\n", "\n") + "\n" + JSON.stringify(body.messages).replaceAll("\\n", "\n"))?.[1].replaceAll("\\\\", "\\").replace(/["\\]+$/, "") ?? projects[0], "README.md") } }]
    : [{ type: "text", text: last.includes("tool_result") ? `Read it: ${last.includes("hello") ? "it says hello" : "nothing"}.` : "Noted by the stand-in." }];
  const end = content[0].type === "tool_use" ? "tool_use" : "end_turn", id = `msg_${randomUUID()}`;
  if (body.stream) return replyClaudeMessage(response, body.model, content, end, id);
  response.writeHead(200, { "content-type": "application/json" });
  return response.end(JSON.stringify({ id, type: "message", role: "assistant", model: body.model, content, stop_reason: end, stop_sequence: null, usage: { input_tokens: 1, output_tokens: 1 } }));
} });
const config = path.join(home, ".claude");
standin.signIn(config, "ada", projects.map((project) => fs.realpathSync.native(project).replaceAll("\\", "/")));
fs.renameSync(path.join(config, ".claude.json"), path.join(home, ".claude.json"));
fs.writeFileSync(path.join(config, "settings.json"), JSON.stringify({ permissions: { disableAutoMode: "disable" } }));
fs.writeFileSync(path.join(root, "standin.json"), JSON.stringify(standin.environment));
setTimeout(() => process.exit(0), 600_000);
