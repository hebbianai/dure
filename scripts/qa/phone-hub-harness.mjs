#!/usr/bin/env node
// A scripted phone against a phone hub through a local relay (#1246). See
// `scripts/qa/lib/phone-hub-harness.mjs` for what each step does and does not
// touch. Use disposable roots: the identity directory belongs to a hub whose
// host runs with a disposable HOME and DURE_HOME.
//
//   pair  --identity DIR [--label LABEL]
//         Before the host starts: pair a scripted phone; prints its token.
//   relay --relay-bin PATH
//         Run a relay on a free loopback port until interrupted; prints the
//         endpoint for the host's relay setting.
//   run   --identity DIR --relay ENDPOINT --token TOKEN --phone-bin PATH --steps FILE
//         Send each step of FILE (a JSON array of `{request, frames?}`) and
//         print one JSON line per answer. Exits 1 when a step failed.
//
// Binaries: `cargo build --manifest-path crates/dure-relay/Cargo.toml` and
// `cargo build --manifest-path mobile/src-tauri/Cargo.toml --example phone_script`.

import fs from "node:fs";
import { parseArgs } from "node:util";
import {
  pairScriptedPhone,
  readHubIdentity,
  runPhoneScript,
  startLocalRelay,
} from "./lib/phone-hub-harness.mjs";

const [command, ...rest] = process.argv.slice(2);
const { values } = parseArgs({
  args: rest,
  options: {
    identity: { type: "string" },
    label: { type: "string" },
    relay: { type: "string" },
    "relay-bin": { type: "string" },
    "phone-bin": { type: "string" },
    token: { type: "string" },
    steps: { type: "string" },
  },
});

function required(name) {
  const value = values[name];
  if (!value) {
    console.error(`phone-hub-harness ${command}: --${name} is required`);
    process.exit(2);
  }
  return value;
}

switch (command) {
  case "pair": {
    const paired = pairScriptedPhone(required("identity"), { label: values.label });
    console.log(JSON.stringify(paired));
    break;
  }
  case "relay": {
    const relay = await startLocalRelay({ relayBinary: required("relay-bin") });
    console.log(JSON.stringify({ endpoint: relay.endpoint, pid: relay.pid }));
    for (const signal of ["SIGINT", "SIGTERM"]) {
      process.on(signal, () => {
        relay.stop();
        process.exit(0);
      });
    }
    setInterval(() => {}, 1 << 30);
    break;
  }
  case "run": {
    const results = runPhoneScript({
      phoneBinary: required("phone-bin"),
      relay: required("relay"),
      identity: readHubIdentity(required("identity")),
      token: required("token"),
      steps: JSON.parse(fs.readFileSync(required("steps"), "utf8")),
    });
    for (const result of results) console.log(JSON.stringify(result));
    process.exit(results.some((result) => result.error) ? 1 : 0);
  }
  default:
    console.error("usage: phone-hub-harness.mjs pair|relay|run [options]");
    process.exit(2);
}
