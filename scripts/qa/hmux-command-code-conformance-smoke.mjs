// command-code 1.100.3, Node 24. Use an empty prefix and a disposable test root.
// npm install --prefix "$DURE_QA_PREFIX" command-code@1.100.3
// export DURE_QA_COMMAND_CODE_BIN="$DURE_QA_PREFIX/node_modules/.bin/cmd"
// Set DURE_QA_HMUX_RUNTIME, DURE_QA_HMUX_BIN and DURE_HMUX_TEST_STATE_ROOT.
// node scripts/qa/hmux-command-code-conformance-smoke.mjs
import { checkEditor } from "./native-editor-fixture.mjs";

await checkEditor({
  provider: "command-code", binary: "DURE_QA_COMMAND_CODE_BIN", version: "1.100.3",
  args: ["--model", "fixture/model-a"], hint: "Ask your question...",
  configure({ env, write, url }) {
    env.CMD_LOCAL_ONLY = "1";
    write(".commandcode/config.json", { withoutAccount: true });
    write(".commandcode/providers.json", { provider: { fixture: { api: "openai-completions", baseURL: url, apiKey: false,
      models: { "model-a": { name: "model-a", contextWindow: 128000, maxTokens: 4096 } } } } });
  },
});
