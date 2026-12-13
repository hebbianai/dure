// Review scratch (#1731 review): the history a Chat agent opens from a real transcript, as
// this branch's reader and main's reader give it.
// Usage: node zz-review-1731-history.mjs <claude-config-dir> <session-id> <cwd>
import { getSessionMessages } from "@anthropic-ai/claude-agent-sdk";
import { createClaudeAgentSdkHistoryReader as branchReader } from "./agent-sdk-history.mjs";
const { createClaudeAgentSdkHistoryReader: mainReader } = await import(
	"/private/tmp/claude-501/s/641418459021/scratchpad/review1731/main-agent-sdk-history.mjs"
);
const [config, session, cwd] = process.argv.slice(2);
const binding = { cwd, env: { CLAUDE_CONFIG_DIR: config, HOME: "/nonexistent" }, providerSessionId: session };
for (const [name, make] of [["main", mainReader], ["branch", branchReader]]) {
	const result = await make({ getSessionMessages })(binding);
	console.log(`== ${name}: ${result.status} ${result.reason ?? ""}`);
	for (const item of result.items ?? []) {
		const b = item.body;
		const what =
			b.type === "message"
				? `${b.role}: ${JSON.stringify(b.markdown.slice(0, 50))}`
				: b.type === "provider_evidence"
					? `${b.kind} ${JSON.stringify(b.kind === "conversation_summary" ? { ...b.value, markdown: `${b.value.markdown.slice(0, 30)}… (${b.value.markdown.length})` } : b.value).slice(0, 110)}`
					: JSON.stringify(b).slice(0, 110);
		console.log(`  ${item.sourceId.slice(0, 24).padEnd(24)} pmid=${String(item.providerMessageId).slice(0, 13).padEnd(13)} ${b.type.padEnd(18)} ${what}`);
	}
}
