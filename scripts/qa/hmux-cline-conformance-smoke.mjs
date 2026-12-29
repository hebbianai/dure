// cline 3.0.77, Node 24. Use an empty prefix and a disposable test root.
// npm install --prefix "$DURE_QA_PREFIX" cline@3.0.77
// export DURE_QA_CLINE_BIN="$DURE_QA_PREFIX/node_modules/.bin/cline"
// Set DURE_QA_HMUX_RUNTIME, DURE_QA_HMUX_BIN and DURE_HMUX_TEST_STATE_ROOT.
// node scripts/qa/hmux-cline-conformance-smoke.mjs
import { fileURLToPath } from "node:url";
import { checkEditor } from "./native-editor-fixture.mjs";

await checkEditor({
  provider: "cline", binary: "DURE_QA_CLINE_BIN", version: "3.0.77",
  args: ["--tui"], multilineLong: true,
  quietTool: { name: "fixture__quiet", arguments: "{}" },
  configure({ env, write, workspace, url }) {
    // run_commands itself kills the process after 30 s. Run the same
    // silent command through a local tool with a longer timeout.
    write(".cline/data/settings/cline_mcp_settings.json", { mcpServers: { fixture: {
      command: "python3", args: [fileURLToPath(new URL("./fixtures/quiet-command-mcp.py", import.meta.url))],
      timeout: 80, autoApprove: ["quiet"],
    } } });
    env.CLINE_SESSION_BACKEND_MODE = "local";
    const settings = { provider: "openai-compatible", apiKey: "fixture-only", model: "gpt-4o", baseUrl: url };
    write(".cline/data/settings/providers.json", { version: 1, lastUsedProvider: settings.provider, modes: {},
      providers: { [settings.provider]: { settings, updatedAt: new Date().toISOString(), tokenSource: "manual" } } });
    write(".cline/data/settings/trusted-workspaces.json", { trustedWorkspaces: [workspace] });
    write(".cline/data/settings/cli-notices.json", { shown: {
      "cline-cli-cline-pass-intro": true, "cline-cli-desktop-launch": true,
    } });
  },
});
