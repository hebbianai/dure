// NousResearch Hermes v1.1.2 (the source tarball has no stamped CLI version).
// Linux x86_64, in an empty directory, with uv and npm:
// curl -fsSL https://codeload.github.com/NousResearch/hermes-agent/tar.gz/refs/tags/v1.1.2 -o hermes.tgz
// tar xzf hermes.tgz && uv venv --system-certs --python 3.14 envh
// uv pip install --system-certs --python envh/bin/python -e ./hermes-agent-1.1.2
// npm install --prefix hs --ignore-scripts --no-audit --no-fund node-linux-x64@26.15.1 pnpm@12.15.0
// export HERMES_NODE_BIN="$PWD/hs/node_modules/node-linux-x64/bin" HERMES_TUI_DIR="$PWD/hermes-agent-1.1.2/ui-tui"
// export DURE_QA_HERMES_BIN="$PWD/envh/bin/hermes"
// (export PATH="$HERMES_NODE_BIN:$PWD/hs/node_modules/.bin:$PATH" NODE_USE_ENV_PROXY=1; cd hermes-agent-1.1.2 && pnpm --filter 'hermes-tui...' install --frozen-lockfile && pnpm --dir ui-tui run build)
// Set DURE_QA_HMUX_RUNTIME, DURE_QA_HMUX_BIN, DURE_HMUX_TEST_STATE_ROOT
// and HMUX_DISCOVERY_ROOT to the binaries and two fresh private directories.
import fs from "node:fs";
import path from "node:path";
import { checkChatCompletions } from "./fixtures/chat-completions.mjs";

await checkChatCompletions({
  providerId: "hermes", version: "v1.1.2", args: ["chat", "--tui"], shell: "terminal",
  configure(env, binary) {
    Object.assign(env, {
      HERMES_HOME: path.join(env.HOME, ".hermes"), HERMES_SKIP_UPDATE_CHECK: "1",
      HERMES_TELEMETRY_ENABLED: "false", HERMES_TUI_DIR: fs.realpathSync(process.env.HERMES_TUI_DIR),
      // Tell the launcher to use this exact Node. PATH alone invokes
      // Hermes PM, which fetches a second toolchain into every fresh HOME.
      HERMES_NODE: fs.realpathSync(path.join(process.env.HERMES_NODE_BIN, "node")),
      PATH: [fs.realpathSync(process.env.HERMES_NODE_BIN), path.dirname(binary), env.PATH].join(path.delimiter),
    });
    fs.mkdirSync(env.HERMES_HOME, { mode: 0o700 });
    fs.writeFileSync(path.join(env.HERMES_HOME, "config.yaml"), [
      "telemetry: {shared_metrics: {enabled: false, send: false, offer_version: 2}}",
      "memory: {nudge_interval: 0}", "skills: {creation_nudge_interval: 0}",
      "model:", "  default: gpt-4o", "  provider: custom", "  base_url: " + env.OPENAI_BASE_URL,
      "  api_key: fixture-only", "  api_mode: chat_completions", "  context_length: 128000", "",
    ].join("\n"));
  },
});
