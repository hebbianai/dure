// Same protocol as scripts/qa/fixtures/chat-completions.mjs, with distinct IDs for chained tools.
import fs from "node:fs";
import http from "node:http";

const [provider, path, plan] = process.argv.slice(2);
const record = (data) =>
	fs.appendFileSync("events", JSON.stringify(data) + "\n");
const steps = plan.split(",");
let pending;
let index = 0;
function reply({ messages = [], tools = [], model }) {
	const functions = tools.map((t) => t.function ?? t);
	const names = functions.map((t) => t.name).sort();
	const answer = { content: "Probe finished" };
	if (
		names.length &&
		JSON.stringify(messages).includes("DURE_SEED") &&
		!JSON.stringify(messages).includes("DURE_START")
	) {
		fs.writeFileSync("seed", "ok");
		return answer;
	}
	if (!names.length || !JSON.stringify(messages).includes("DURE_START"))
		return answer;
	if (pending) {
		const result = messages.find(
			(m) =>
				m.role === "tool" &&
				m.tool_call_id === "call_" + index &&
				messages.indexOf(m) >
					messages.findLastIndex(
						(x) => x.role === "assistant" && x.tool_calls?.length,
					),
		);
		if (!result) return answer;
		record({
			result: pending,
			output: JSON.stringify(result.content).slice(0, 350),
		});
		pending = undefined;
	}
	if (index === steps.length) {
		record({ done: true });
		return answer;
	}
	if (!index) {
		record({ model, names });
		fs.writeFileSync("schemas", JSON.stringify(functions));
	}
	const step = steps[index++];
	const name =
		provider === "goose" && step === "read"
			? "shell"
			: names.find(
					(n) =>
						({
							shell: /^(bash|shell|terminal|developer__shell|developer_shell)$/,
							read: /^(read|read_file|text_editor|developer__text_editor)$/,
							edit: /^(edit|patch|text_editor|developer__text_editor|write_file|write)$/,
						})[step].test(n) &&
						(step !== "edit" || !/^write/.test(n) || !names.includes("edit")),
				);
	if (!name) {
		record({ missing: step });
		return answer;
	}
	const args =
		step === "shell"
			? {
					command: "echo DURE_PROBE",
					...(name === "bash" && provider !== "pi"
						? { description: "Probe shell" }
						: {}),
				}
			: provider === "goose"
				? step === "read"
					? { command: "cat note.txt" }
					: { path, before: "BEFORE", after: "AFTER" }
				: /text_editor/.test(name)
					? step === "read"
						? { command: "view", path }
						: {
								command: "str_replace",
								path,
								old_str: "BEFORE",
								new_str: "AFTER",
							}
					: provider === "pi"
						? step === "read"
							? { path }
							: { path, oldText: "BEFORE", newText: "AFTER" }
						: provider === "hermes"
							? step === "read"
								? { path }
								: { path, old_string: "BEFORE", new_string: "AFTER" }
							: names.includes("shell")
								? step === "read"
									? { path }
									: { path, oldString: "BEFORE", newString: "AFTER" }
								: step === "read"
									? { filePath: path }
									: { filePath: path, oldString: "BEFORE", newString: "AFTER" };
	pending = step;
	record({ call: step, name });
	return { tool: { name, arguments: JSON.stringify(args) } };
}

const server = http.createServer(async (request, response) => {
	const send = (value) => response.end(JSON.stringify(value));
	response.setHeader("Content-Type", "application/json");
	if (request.method === "GET")
		return send({ object: "list", data: [{ id: "gpt-4o", object: "model" }] });
	let bytes = "";
	request.setEncoding("utf8");
	for await (const chunk of request) bytes += chunk;
	const body = JSON.parse(bytes);
	const { content, tool } = reply(body);
	const message = { role: "assistant", content };
	if (tool)
		message.tool_calls = [
			{ index: 0, id: "call_" + index, type: "function", function: tool },
		];
	const finish_reason = tool ? "tool_calls" : "stop";
	const head = { id: "chatcmpl-" + index, created: 1, model: body.model };
	const usage = { prompt_tokens: 20, completion_tokens: 2, total_tokens: 22 };
	if (!body.stream)
		return send({
			...head,
			object: "chat.completion",
			choices: [{ index: 0, message, finish_reason }],
			usage,
		});
	response.writeHead(200, { "Content-Type": "text/event-stream" });
	for (const [delta, end] of [
		[message, null],
		[{}, finish_reason],
	]) {
		const frame = {
			...head,
			object: "chat.completion.chunk",
			choices: [{ index: 0, delta, finish_reason: end }],
			usage: end ? usage : undefined,
		};
		response.write("data: " + JSON.stringify(frame) + "\n\n");
	}
	response.end("data: [DONE]\n\n");
});
server.listen(0, "127.0.0.1", () => console.log(server.address().port));
