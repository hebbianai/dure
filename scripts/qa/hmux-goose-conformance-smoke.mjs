// Goose 1.64.0, Linux x86_64. In an empty directory:
// curl -fsSL https://github.com/aaif-goose/goose/releases/download/v1.64.0/goose-x86_64-unknown-linux-gnu.tar.gz -o goose.tar.gz
// tar xzf goose.tar.gz && ./goose --version
// export DURE_QA_GOOSE_BIN="$PWD/goose"
// Set DURE_QA_HMUX_RUNTIME, DURE_QA_HMUX_BIN, DURE_HMUX_TEST_STATE_ROOT
// and HMUX_DISCOVERY_ROOT to the binaries and two fresh private directories.
import fs from "node:fs";
import path from "node:path";
import { checkChatCompletions } from "./fixtures/chat-completions.mjs";

await checkChatCompletions({
  providerId: "goose", version: "1.64.0", args: ["run", "--interactive", "--text=", "--with-builtin", "developer"], shell: "shell",
  waitsForEditor: true,
  configure(env) {
    Object.assign(env, {
      GOOSE_PROVIDER: "openai", GOOSE_CLI_SHOW_COST: "true", GOOSE_MODEL: "gpt-4o", GOOSE_DISABLE_KEYRING: "true", GOOSE_TELEMETRY_OFF: "true",
    });
    const profile = path.join(env.HOME, ".config/goose");
    fs.mkdirSync(profile, { recursive: true });
    fs.writeFileSync(path.join(profile, "config.yaml"), "GOOSE_PROVIDER: openai\nGOOSE_MODEL: gpt-4o\nextensions: {}\n");
  },
});
