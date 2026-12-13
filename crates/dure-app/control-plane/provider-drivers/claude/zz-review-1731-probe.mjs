// Review scratch (#1731 review): what the pinned SDK yields for a steered /compact, a long
// /compact, and a failed one. Prompts carry uuids, as the Dure driver sends them.
// Usage: node zz-review-1731-probe.mjs <scratch> <api-url> <scenario>
import { randomUUID } from "node:crypto";
import { query } from "@anthropic-ai/claude-agent-sdk";
const [S, API, scenario] = process.argv.slice(2);
const t0 = Date.now(); const at = () => Date.now() - t0;
const out = (o) => console.log(JSON.stringify({ at: at(), ...o }));
const long = `/compact ${"keep the menu work and the tests ".repeat(2400)}`; // ~79 KB
const plans = {
	// [prompt, steerAfterMs?] pairs: a steer is pushed while the turn before it runs.
	steer: [["Fix the menu."], ["SLOW work please"], ["/compact keep the tests", 1500], ["After."]],
	long: [["Fix the menu."], [long], ["After."]],
	fail: [["Fix the menu."], ["/compact"], ["After."]],
	first: [["/compact"], ["After."]],
	multi: [["Fix the menu."], ["Second."], ["/compact"], ["After."]],
};
const plan = plans[scenario];
let release; const pushed = [];
async function* input() {
	for (let i = 0; i < plan.length; i += 1) {
		const [text, steerAfter] = plan[i];
		if (steerAfter !== undefined) await new Promise((r) => setTimeout(r, steerAfter));
		const uuid = randomUUID();
		pushed.push({ text: text.slice(0, 40), uuid });
		out({ pushed: text.slice(0, 40), bytes: Buffer.byteLength(text), uuid });
		yield { type: "user", message: { role: "user", content: [{ type: "text", text }] }, parent_tool_use_id: null, session_id: "", uuid };
		const next = plan[i + 1];
		if (next && next[1] !== undefined) continue; // the next one is a steer: push it mid-turn
		await new Promise((r) => (release = r));
	}
}
const q = query({ prompt: input(), options: {
	pathToClaudeCodeExecutable: "/opt/homebrew/Caskroom/claude-code@latest/2.1.346/claude", cwd: `${S}/work`,
	env: { PATH: "/usr/bin:/bin", HOME: `${S}/home`, CLAUDE_CONFIG_DIR: `${S}/home/cfg`, ANTHROPIC_API_KEY: "sk-ant-none", ANTHROPIC_BASE_URL: API,
		CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: "1", DISABLE_TELEMETRY: "1", DISABLE_AUTOUPDATER: "1", CLAUDE_CODE_MAX_RETRIES: "0", CLAUDE_CODE_AUTO_COMPACT_WINDOW: "200000" },
	includePartialMessages: false, settingSources: [], permissionMode: "default", persistSession: true } });
const timer = setTimeout(() => { out({ timeout: true }); process.exit(1); }, 90000);
let results = 0; const expected = plan.length;
for await (const m of q) {
	const c = m.message?.content; const text = typeof c === "string" ? c : Array.isArray(c) ? c.map((b) => b.text ?? `[${b.type}]`).join("") : undefined;
	out({ type: m.type, subtype: m.subtype, uuid: m.uuid, umu: m.user_message_uuid, state: m.state, cmd: m.command_uuid, meta: m.compact_metadata && { trigger: m.compact_metadata.trigger }, status: m.status, text: text?.slice(0, 90), textBytes: text?.length, result: typeof m.result === "string" ? m.result.slice(0, 120) : undefined, is_error: m.is_error, origin: m.origin, synthetic: m.isSynthetic, replay: m.isReplay, keys: m.type === "result" || m.type === "user" ? Object.keys(m).join(",") : undefined });
	if (m.type === "result") { results += 1; if (results >= expected) break; release?.(); }
}
clearTimeout(timer); out({ done: true, session: q.sessionId }); process.exit(0);
