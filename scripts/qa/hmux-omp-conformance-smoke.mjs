// Linux PTY. Install @oh-my-pi/pi-coding-agent@19.8.15 (or 15.5.0)
// in a disposable prefix. Keep the npm bin name for process inspection.
// Set DURE_QA_OMP_BIN to node_modules/.bin/omp and DURE_QA_BUN_BIN to bun.
// Set DURE_QA_HMUX_RUNTIME, DURE_QA_HMUX_BIN and DURE_HMUX_TEST_STATE_ROOT.
// node scripts/qa/hmux-omp-conformance-smoke.mjs [15.5.0]
import path from "node:path";
import { checkEditor } from "./native-editor-fixture.mjs";
import { checkOmpDialog, ompReply } from "./fixtures/omp.mjs";

const version = process.argv[2] ?? "19.8.15";
await checkEditor({
  provider: "oh-my-pi", binary: "DURE_QA_OMP_BIN", version: "omp/" + version,
  args: ["--model", "fixture/model-a", "--approval-mode=always-ask", "DURE_APPROVAL"],
  dialog: {
    reply: ompReply,
    check: (session) => checkOmpDialog({ ...session, legacy: version === "15.5.0" }),
  },
  configure({ env, write, url }) {
    env.PATH = path.dirname(path.resolve(process.env.DURE_QA_BUN_BIN)) + path.delimiter + env.PATH;
    env.PI_SKIP_VERSION_CHECK = "1";
    write(".omp/agent/config.yml", {
      startup: { setupWizard: false, quiet: true }, setupVersion: 3, lastChangelogVersion: version,
      composer: { predictions: false }, checkForUpdates: false,
    });
    write(".omp/agent/models.yml", { providers: { fixture: {
      api: "openai-completions", auth: "none", baseUrl: url,
      models: [{ id: "model-a", name: "Model A", contextWindow: 128000, maxTokens: 4000 }],
    } } });
  },
});
