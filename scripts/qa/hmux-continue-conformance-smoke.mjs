// @continuedev/cli 1.5.47, Node 24. Use an empty prefix and a disposable test root.
// npm install --prefix "$DURE_QA_PREFIX" @continuedev/cli@1.5.47
// export DURE_QA_CONTINUE_BIN="$DURE_QA_PREFIX/node_modules/.bin/cn"
// Set DURE_QA_HMUX_RUNTIME, DURE_QA_HMUX_BIN and DURE_HMUX_TEST_STATE_ROOT.
// node scripts/qa/hmux-continue-conformance-smoke.mjs
import { checkEditor } from "./native-editor-fixture.mjs";

await checkEditor({
  provider: "continue", binary: "DURE_QA_CONTINUE_BIN", version: "1.5.47",
  directArgs: ["--allow", "Bash"],
  quietTool: { name: "Bash", arguments: JSON.stringify({ command: "sleep 45" }) },
  configure({ write, url }) {
    write(".continue/config.yaml", { name: "Local", version: "1.0.0", schema: "v1",
      models: [{ name: "fixture", provider: "openai", model: "gpt-4o", apiBase: url, apiKey: "fixture-only", roles: ["chat"] }] });
    write(".continue/.onboarding_complete", "");
  },
});
