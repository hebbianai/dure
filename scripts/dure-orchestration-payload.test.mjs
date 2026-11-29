import { readFileSync } from "node:fs";
import { join, relative, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import {
  INTEGRATION_METADATA_NAMES,
  ORCHESTRATION_DELIVERY_INSTALLER_NAMES,
  ORCHESTRATION_PAYLOAD_NAMES,
  loadBundledOrchestrationPayload,
} from "../cli/lib/orchestration-integration-bundle.mjs";
import { payloadClosureDrift } from "./lib/module-import-closure.mjs";

const repositoryRoot = fileURLToPath(new URL("..", import.meta.url));

describe("orchestration integration payload", () => {
  it("copies exactly the files its provider entry points and remote installer load", () => {
    const sources = new Map(
      loadBundledOrchestrationPayload(join(repositoryRoot, "cli", "dure.mjs"))
        .files.map(([name, source]) => [
          name,
          relative(repositoryRoot, source).split(sep).join("/"),
        ]),
    );
    // The delivery package reads its installer modules from cli/lib as well.
    const sourcePath = (name) => sources.get(name) ?? `cli/lib/${name}`;
    const metadata = (name) =>
      JSON.parse(readFileSync(join(repositoryRoot, sourcePath(name)), "utf8"));
    const mcp = metadata("mcp.json");
    const lifecycle = metadata("lifecycle.json");

    expect(
      payloadClosureDrift(repositoryRoot, {
        // Providers run the modules the metadata names from the install root;
        // a remote delivery runner first imports the installer beside them.
        roots: [
          ...INTEGRATION_METADATA_NAMES,
          ...mcp.args,
          mcp.clientModule,
          lifecycle.module,
          ...ORCHESTRATION_DELIVERY_INSTALLER_NAMES,
        ].map(sourcePath),
        listed: [
          ...ORCHESTRATION_PAYLOAD_NAMES,
          ...ORCHESTRATION_DELIVERY_INSTALLER_NAMES,
        ].map(sourcePath),
      }),
    ).toEqual({});
  });
});
