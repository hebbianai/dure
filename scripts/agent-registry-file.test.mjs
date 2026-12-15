import { closeSync, fstatSync, mkdtempSync, openSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import {
  AGENT_REGISTRY_LAYOUT,
  MAX_AGENT_REGISTRY_BYTES,
  MAX_AGENT_REGISTRY_LINE_BYTES,
  readAgentRegistryFile,
} from "../cli/lib/agent-registry-file.mjs";
import { readVerifiedDescriptorLines } from "../cli/lib/fd-verified-read.mjs";

const fixture = (name) => readFileSync(new URL(`./fixtures/${name}`, import.meta.url), "utf8");
/** What the app's writer (src/lib/persistence/agentRegistryLayout.ts) wrote
 * for the sample: its tests hold it to this file. */
const vector = fixture("agent-registry-line-v1.json");
const sample = JSON.parse(fixture("agent-registry-sample.json"));
const vectorLines = vector.trimEnd().split("\n");
const [headerLine, presentationLine, agentsOpen] = vectorLines;
const agentLines = vectorLines.slice(3, -1).map((line) => line.replace(/,$/, ""));

/** A registry in the writer's layout with these agent lines. */
const lineRegistry = (lines) =>
  `${[headerLine, presentationLine, agentsOpen, ...lines.map((line, index) => (index < lines.length - 1 ? `${line},` : line)), "]}"].join("\n")}\n`;

let directory;
const registryFile = (text) => {
  directory ??= mkdtempSync(join(tmpdir(), "agent-registry-"));
  const path = join(directory, `agents-${Math.random().toString(36).slice(2)}.json`);
  writeFileSync(path, text, { mode: 0o600 });
  return path;
};
afterEach(() => {
  directory = undefined;
});

describe("the agent registry file", () => {
  it("reads what the app's writer writes, record by record", () => {
    const read = readAgentRegistryFile(registryFile(vector));
    expect(read.state).toBe("available");
    const { clientPresentation, agents, ...fields } = read.registry;
    expect(agents).toEqual(sample.agents);
    expect(clientPresentation).toEqual(sample.clientPresentation);
    const { agents: _agents, clientPresentation: _presentation, ...sampleFields } = sample;
    expect(fields).toEqual(sampleFields);
    expect(fields.layout).toBeUndefined();
  });

  it("reads a registry far past the old 512 KiB and 512 agents", () => {
    const template = JSON.parse(agentLines[0]);
    const lines = Array.from({ length: 600 }, (_, index) =>
      JSON.stringify({ ...template, id: `agent-${index}`, name: `agent-${index}`, displayName: `Agent ${index} ${"x".repeat(900)}` }),
    );
    const text = lineRegistry(lines);
    expect(Buffer.byteLength(text)).toBeGreaterThan(512 * 1024);
    const read = readAgentRegistryFile(registryFile(text));
    expect(read.state).toBe("available");
    expect(read.registry.agents).toHaveLength(600);
    expect(read.registry.agents[599].id).toBe("agent-599");
  });

  it("costs an agent that can't be read that agent alone, and says the list is partial", () => {
    const tooLong = JSON.stringify({ id: "huge", name: "huge", displayName: "y".repeat(MAX_AGENT_REGISTRY_LINE_BYTES) });
    const read = readAgentRegistryFile(registryFile(lineRegistry([agentLines[0], '{"id":"cut', tooLong, '"not an agent"', agentLines[2]])));
    expect(read.state).toBe("partial");
    expect(read.registry.agents.map((agent) => agent.id)).toEqual(["agent-1", "agent-3"]);
    expect(read.registry.clientPresentation).toEqual(sample.clientPresentation);
  });

  it("says so when the client presentation can't be read", () => {
    const text = lineRegistry(agentLines).replace(presentationLine, '"clientPresentation":{"broken",');
    const read = readAgentRegistryFile(registryFile(text));
    expect(read.state).toBe("partial");
    expect(read.registry.clientPresentation).toBeNull();
    expect(read.registry.agents).toHaveLength(3);
  });

  it("says so when the client presentation is past the line bound", () => {
    const huge = `"clientPresentation":{"spaces":"${"z".repeat(MAX_AGENT_REGISTRY_LINE_BYTES)}"},`;
    const read = readAgentRegistryFile(registryFile(lineRegistry(agentLines).replace(presentationLine, huge)));
    expect(read.state).toBe("partial");
    expect(read.registry.clientPresentation).toBeNull();
    expect(read.registry.agents).toHaveLength(3);
  });

  it("reads a registry without a presentation as complete", () => {
    const read = readAgentRegistryFile(registryFile(lineRegistry(agentLines).replace(presentationLine, '"clientPresentation":null,')));
    expect(read.state).toBe("available");
    expect(read.registry.clientPresentation).toBeNull();
  });

  it("parses an earlier app's pretty-printed registry whole", () => {
    const read = readAgentRegistryFile(registryFile(JSON.stringify(sample, null, 2)));
    expect(read.state).toBe("available");
    expect(read.registry.agents).toEqual(sample.agents);
    expect(read.registry.clientPresentation).toEqual(sample.clientPresentation);
  });

  it("parses a registry with a layout it doesn't know whole", () => {
    // Its lines look like line-v1's: only the marker says otherwise.
    const later = vector.replace(`{"layout":"${AGENT_REGISTRY_LAYOUT}"`, '{"layout":"line-v9"');
    const read = readAgentRegistryFile(registryFile(later));
    expect(read.state).toBe("available");
    expect(read.registry.agents).toEqual(sample.agents);
    expect(read.registry.layout).toBe("line-v9");
  });

  it("says partial when an earlier app's registry holds something other than agents", () => {
    const read = readAgentRegistryFile(registryFile(JSON.stringify({ ...sample, agents: [...sample.agents, 7] })));
    expect(read.state).toBe("partial");
    expect(read.registry.agents).toEqual(sample.agents);
  });

  it("reads no registry from a broken layout, nothing or something else", () => {
    const withoutAgents = `${headerLine}\n${presentationLine}\n`;
    const unclosed = lineRegistry(agentLines).replace(/\]\}\n$/, "");
    for (const text of [withoutAgents, unclosed, "not json", "[]", '{"agents":"none"}']) {
      expect(readAgentRegistryFile(registryFile(text)), text.slice(0, 40)).toEqual({ state: "invalid", registry: null });
    }
    expect(readAgentRegistryFile(join(mkdtempSync(join(tmpdir(), "agent-registry-")), "agents.json"))).toEqual({
      state: "absent",
      registry: null,
    });
  });

  it("bounds a registry by the writer's own bound", () => {
    const writer = readFileSync(new URL("../src-tauri/src/agent_registry.rs", import.meta.url), "utf8");
    const bound = writer.match(/const MAX_REGISTRY_BYTES: usize = ([\d_ ]+(?:\* *[\d_]+ *)*);/);
    expect(bound, "MAX_REGISTRY_BYTES in agent_registry.rs").not.toBeNull();
    const bytes = bound[1].split("*").reduce((product, factor) => product * Number(factor.replace(/[_\s]/g, "")), 1);
    expect(MAX_AGENT_REGISTRY_BYTES).toBe(bytes);
  });

  it("reads no registry that changed while it was read", () => {
    const path = registryFile(vector);
    const descriptor = openSync(path, "r");
    try {
      const before = fstatSync(descriptor, { bigint: true });
      writeFileSync(path, `${vector} `);
      const seen = [];
      expect(readVerifiedDescriptorLines(descriptor, before, (line) => {
        seen.push(line);
      }, { maxLineBytes: MAX_AGENT_REGISTRY_LINE_BYTES })).toBeNull();
    } finally {
      closeSync(descriptor);
    }
  });

  it("reads no registry larger than the writer ever writes", () => {
    const path = registryFile(`{${" ".repeat(MAX_AGENT_REGISTRY_BYTES)}}`);
    expect(readAgentRegistryFile(path)).toEqual({ state: "invalid", registry: null });
  });
});

describe("verified reads by line", () => {
  const linesOf = (text, maxLineBytes = 1024) => {
    const path = registryFile(text);
    const descriptor = openSync(path, "r");
    try {
      const seen = [];
      const result = readVerifiedDescriptorLines(descriptor, fstatSync(descriptor, { bigint: true }), (line) => {
        seen.push(line);
      }, { maxLineBytes });
      return { result, seen };
    } finally {
      closeSync(descriptor);
    }
  };

  it("gives every line, across chunk boundaries, with or without a last newline", () => {
    const long = "a".repeat(200 * 1024);
    expect(linesOf(`one\n${long}\nthree`, 300 * 1024)).toEqual({ result: "read", seen: ["one", long, "three"] });
    expect(linesOf("one\n\nthree\n")).toEqual({ result: "read", seen: ["one", "", "three"] });
  });

  it("skips a line past its bound and goes on", () => {
    expect(linesOf(`one\n${"b".repeat(5000)}\nthree\n`)).toEqual({ result: "read", seen: ["one", null, "three"] });
  });

  it("stops when the reader says so", () => {
    const path = registryFile("one\ntwo\nthree\n");
    const descriptor = openSync(path, "r");
    try {
      const seen = [];
      const result = readVerifiedDescriptorLines(descriptor, fstatSync(descriptor, { bigint: true }), (line) => {
        seen.push(line);
        return line !== "two";
      }, { maxLineBytes: 1024 });
      expect(result).toBe("stopped");
      expect(seen).toEqual(["one", "two"]);
    } finally {
      closeSync(descriptor);
    }
  });

  it("keeps a character whose bytes a chunk boundary splits", () => {
    // 64 KiB chunks: put a three-byte character across the first boundary.
    const before = "a".repeat(64 * 1024 - 1);
    const text = `${before}\u{d55c}tail\nnext\n`;
    expect(linesOf(text, 128 * 1024)).toEqual({ result: "read", seen: [`${before}\u{d55c}tail`, "next"] });
  });

  it("reports content that changed after its snapshot", () => {
    const path = registryFile("one\n");
    const descriptor = openSync(path, "r");
    try {
      const before = fstatSync(descriptor, { bigint: true });
      writeFileSync(path, "one\ntwo\n");
      expect(readVerifiedDescriptorLines(descriptor, before, () => {}, { maxLineBytes: 1024 })).toBeNull();
    } finally {
      closeSync(descriptor);
    }
  });
});
