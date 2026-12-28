import { managedFence, managedStateReport, reportManagedHook } from "./managed-hook-report.mjs";
import { createHash, randomUUID } from "node:crypto";
import fs from "node:fs";
import { basename, dirname, isAbsolute, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const runtime = "__DURE_HMUX_RUNTIME_EXECUTABLE__";

// Only a missing file or a record without a header permits a sibling
// lookup. An explicit identity (including a subagent) is conclusive.
function mainTranscript(path, id) {
  let file;
  try {
    if (!fs.lstatSync(path).isFile()) return false;
    file = fs.openSync(path, fs.constants.O_RDONLY | fs.constants.O_NOFOLLOW | fs.constants.O_NONBLOCK);
    if (!fs.fstatSync(file).isFile()) return false;
    const bytes = Buffer.alloc(4096);
    const length = fs.readSync(file, bytes, 0, bytes.length, 0);
    if (!length) return;
    const header = JSON.parse(bytes.subarray(0, length).toString("utf8").split("\n")[0]);
    if (!header || typeof header !== "object" || Array.isArray(header)) return false;
    if (!("sessionId" in header) && !("kind" in header)) return;
    return header.sessionId === id && header.kind === "main";
  } catch (error) {
    return error.code === "ENOENT" ? undefined : false;
  } finally {
    if (file !== undefined) fs.closeSync(file);
  }
}

// On exact resume 0.74.1 can name a temporary session file before switching
// back to the original. Its first record can be the user's message. Only
// main recordings use this name, including an optional collision counter.
// Local subagents write chats/<parent UUID>/<agent UUID>.jsonl.
const sessionFile = /^session-\d{4}-\d\d-\d\dT\d\d-\d\d(?:-\d+)?-[\da-f]{8}\.jsonl$/iu;
const maxChatEntries = 1024;

function persistedConversation({ transcript_path: path, session_id: id }) {
  if (typeof path !== "string" || !isAbsolute(path)) return false;
  const main = mainTranscript(path, id);
  if (main !== undefined) return main;
  const name = basename(path);
  const suffix = "-" + id.slice(0, 8) + ".jsonl";
  if (!sessionFile.test(name) || !name.endsWith(suffix)) return false;
  const folder = dirname(path);
  let entries;
  try {
    entries = fs.opendirSync(folder);
    for (let i = 0; i < maxChatEntries; i++) {
      const entry = entries.readSync();
      if (!entry) break;
      if (entry.name !== name && entry.name.endsWith(suffix) && entry.isFile()
        && mainTranscript(join(folder, entry.name), id)) return true;
    }
    return false;
  } catch {
    return false;
  } finally {
    entries?.closeSync();
  }
}

function modelEvidence(input, fence, directory) {
  if (!directory) return { accepted: true, finished: false };
  const owner = fs.lstatSync(directory);
  if (!owner.isDirectory() || owner.uid !== process.getuid() || (owner.mode & 0o077) !== 0) {
    throw new Error("Gemini model evidence directory must be private and owned");
  }
  const key = createHash("sha256").update(JSON.stringify([fence, input.session_id])).digest("hex");
  const file = join(directory, `gemini-model-v1-${key}.json`);
  let state = { observedAt: 0, modelStartedAt: null, finished: false };
  try {
    const stat = fs.lstatSync(file);
    if (!stat.isFile() || stat.uid !== process.getuid() || (stat.mode & 0o077) !== 0 || stat.size > 4096) {
      throw new Error("Gemini model evidence must be a private regular file");
    }
    state = JSON.parse(fs.readFileSync(file, "utf8"));
    if (!Number.isSafeInteger(state.agents ?? 0) || (state.agents ?? 0) < 0
      || !Number.isFinite(state.observedAt) || typeof state.finished !== "boolean"
      || (state.modelStartedAt !== null && !Number.isFinite(state.modelStartedAt))) {
      throw new Error("Invalid Gemini model evidence");
    }
  } catch (error) { if (error.code !== "ENOENT") throw error; }
  const observedAt = Date.parse(input.timestamp);
  if (observedAt < state.observedAt) return { accepted: false, finished: false };
  // The shared Gemini hook system labels a local agent's model calls
  // with the parent's session ID and transcript. The enclosing tool is
  // the only distinction in 0.74.1. A new turn resets interrupted tools.
  const agents = state.agents ?? 0;
  const invocation = input.tool_name === "invoke_agent"
    && (input.hook_event_name === "BeforeTool" || input.hook_event_name === "AfterTool");
  if (agents && !invocation && !["SessionStart", "SessionEnd", "BeforeAgent", "AfterAgent"].includes(input.hook_event_name)) {
    return { accepted: false, finished: false };
  }
  switch (input.hook_event_name) {
    case "BeforeModel":
      state = { observedAt, modelStartedAt: observedAt, finished: false };
      break;
    case "SessionStart":
    case "BeforeAgent":
      state = { observedAt, modelStartedAt: null, finished: false };
      break;
    case "BeforeTool":
      state = { observedAt, modelStartedAt: null, finished: false, agents: invocation ? agents + 1 : 0 };
      break;
    case "AfterTool":
      if (!invocation || !agents) return { accepted: true, finished: state.finished };
      state = { ...state, observedAt, agents: agents - 1 };
      break;
    case "AfterModel":
      // AfterModel also fires for partial chunks. Only an explicit model STOP
      // can qualify the later AfterAgent text as a completed response.
      if (state.modelStartedAt === null
        || !input.llm_response?.candidates?.some((candidate) => candidate.finishReason === "STOP")) {
        return { accepted: true, finished: state.finished };
      }
      state = { ...state, observedAt, finished: true };
      break;
    case "SessionEnd":
      fs.rmSync(file, { force: true });
      return { accepted: true, finished: false };
    case "AfterAgent":
      state = { ...state, observedAt };
      break;
    default:
      return { accepted: true, finished: state.finished };
  }
  const pending = join(directory, `.gemini-model-${randomUUID()}.tmp`);
  try {
    fs.writeFileSync(pending, JSON.stringify(state), { flag: "wx", mode: 0o600 });
    fs.renameSync(pending, file);
  } finally { fs.rmSync(pending, { force: true }); }
  return { accepted: true, finished: state.finished,
    completionId: createHash("sha256").update(JSON.stringify([key, state.modelStartedAt])).digest("hex") };
}

export function normalizeGeminiReport(input, environment, directory) {
  const fence = managedFence(environment);
  if (!fence) return;
  if (!input || typeof input.session_id !== "string"
    || !/^[\da-f]{8}(?:-[\da-f]{4}){3}-[\da-f]{12}$/iu.test(input.session_id)
    || typeof input.timestamp !== "string" || !Number.isFinite(Date.parse(input.timestamp))) return;
  const persisted = persistedConversation(input);
  // Subagents inherit the terminal environment. Require the persisted main
  // transcript before attributing any activity or identity to this terminal.
  if (!persisted) return;
  let activity = "waiting";
  let attention = "none";
  let completed = false;
  switch (input.hook_event_name) {
    case "BeforeAgent":
    case "BeforeModel":
    case "AfterModel":
    case "BeforeTool":
    case "AfterTool":
      activity = "working";
      break;
    case "Notification":
      if (input.notification_type !== "ToolPermission") return;
      attention = "approval_required";
      break;
    case "AfterAgent":
      completed = typeof input.prompt_response === "string"
        && input.prompt_response.trim() !== "" && input.prompt_response !== "[no response text]";
      break;
    case "SessionStart":
    case "SessionEnd":
      break;
    default:
      return;
  }
  const model = modelEvidence(input, fence, directory);
  if (!model.accepted || input.hook_event_name === "AfterModel") return;
  completed &&= model.finished;
  const id = createHash("sha256").update(JSON.stringify([
    input.session_id, input.hook_event_name, input.timestamp,
  ])).digest("hex");
  return managedStateReport(fence, {
    request_id: id, activity, attention, turn_completed: completed,
    ...(completed ? { turn_completion_id: model.completionId } : {}),
    conversation_identity: { provider_id: "gemini", conversation_id: input.session_id },
  });
}

if (process.argv[1] && import.meta.url === pathToFileURL(fs.realpathSync(process.argv[1])).href) {
  await reportManagedHook(runtime, (input, environment) =>
    normalizeGeminiReport(input, environment, dirname(fileURLToPath(import.meta.url))), "Gemini");
}
