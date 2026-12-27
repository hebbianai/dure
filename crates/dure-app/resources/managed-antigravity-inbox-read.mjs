// The `PreToolUse` hook of Dure's agy plugin for reading the inbox. A message
// to an agent asks it to read and acknowledge its Dure inbox, which agy, with
// its normal permissions, stops to ask the person about. This answers
// `auto_approve` for that one tool, which reads and acknowledges, of the
// server named as the argument. agy (1.6.4) still follows a rule or a hook of
// the person's that denies the call or asks.
//
// Every other call, a subagent's among them, gets `allow`: agy goes on to its
// own rules and asks as before (measured with 1.6.4). An answer without a
// decision is no substitute: by its changelog, agy before 1.5.30 refused the
// call.
//
// The plugin runs this only in a launch that has an inbox, on Dure's own Node
// runtime. Its files never change within a version: changing these bytes
// takes a new plugin name.
import { readFileSync } from "node:fs";

const READ_TOOL = "orchestration_events_read";

function readsOwnInbox(event, server) {
  const call = event?.toolCall;
  return call?.name === "call_mcp_tool"
    && call.args?.ServerName === server && call.args.ToolName === READ_TOOL
    && (event.rootConversationId === undefined || event.rootConversationId === event.conversationId);
}

let approved = false;
try {
  approved = readsOwnInbox(JSON.parse(readFileSync(0, "utf8")), process.argv[2]);
} catch {
  // Unreadable input approves nothing.
}
process.stdout.write(JSON.stringify({ decision: approved ? "auto_approve" : "allow" }));
