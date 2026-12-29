// command-code 1.100.3, Node 24. Use an empty prefix and a disposable test root.
// npm install --prefix "$DURE_QA_PREFIX" command-code@1.100.3
// export DURE_QA_COMMAND_CODE_BIN="$DURE_QA_PREFIX/node_modules/.bin/cmd"
// Set DURE_QA_HMUX_RUNTIME, DURE_QA_HMUX_BIN and DURE_HMUX_TEST_STATE_ROOT.
// node scripts/qa/hmux-command-code-conformance-smoke.mjs
import { checkEditor } from "./native-editor-fixture.mjs";

// FreshFramedPositional in provider-adapter passes a leading newline after --.
const firstBrief = "\nDURE_COMMAND_CODE_FIRST_BRIEF";
await checkEditor({
  provider: "command-code", binary: "DURE_QA_COMMAND_CODE_BIN", version: "1.100.3",
  args: ["--model", "fixture/model-a", "--", firstBrief],
  trustBrief: firstBrief,
  directArgs: ["--model", "fixture/model-a", "--trust", "--yolo"],
  // The built-in command rejects a leading sleep and defaults to a 30 s timeout.
  quietTool: { name: "shell_command", arguments: JSON.stringify({
    command: "python3 -c 'import time; time.sleep(45)'", timeout: 65000,
  }) },
  configure({ env, write, url }) {
    env.CMD_LOCAL_ONLY = "1";
    write(".commandcode/config.json", { withoutAccount: true,
      statusline: { enabled: true, items: [{ id: "model" }, { id: "version" }, { id: "permission-mode" }] } });
    write(".commandcode/providers.json", { provider: { fixture: { api: "openai-completions", baseURL: url, apiKey: false,
      models: { "model-a": { name: "model-a", contextWindow: 128000, maxTokens: 4096 } } } } });
  },
});
