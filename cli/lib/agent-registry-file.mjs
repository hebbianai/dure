// Reads the agent registry the app publishes (`agents.json`).
//
// The `line-v1` layout (src/lib/persistence/agentRegistryLayout.ts writes it)
// is read record by record: the raw text is held one line at a time, and an
// agent that can't be read costs that agent rather than the whole registry.
// The agents read are all kept, since a name is only known to select one
// Agent once every Agent was compared. A registry without that marker, from
// an earlier app or a later layout, is one JSON document and is parsed whole.
// Both are bounded by the writer's own bound, not by a count of agents.
import { closeSync, fstatSync, openSync } from "node:fs";
import {
  readVerifiedDescriptorLines,
  readVerifiedDescriptorText,
} from "./fd-verified-read.mjs";

export const AGENT_REGISTRY_LAYOUT = "line-v1";
/** The writer's own bound (`MAX_REGISTRY_BYTES` in
 * src-tauri/src/agent_registry.rs): no registry the app publishes is larger. */
export const MAX_AGENT_REGISTRY_BYTES = 16 * 1024 * 1024;
/** The largest line of the layout read: one agent, or the client presentation. */
export const MAX_AGENT_REGISTRY_LINE_BYTES = 1024 * 1024;

const PRESENTATION_FIELD = '"clientPresentation":';
const AGENTS_OPEN = '"agents":[';
const AGENTS_CLOSE = "]}";

function record(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function withoutTrailingComma(text) {
  return text.endsWith(",") ? text.slice(0, -1) : text;
}

/**
 * The registry at `path`, as `{ state, registry }`:
 * - `available`: every part was read;
 * - `partial`: some agents (or the client presentation) couldn't be read.
 *   What is listed exists, but an agent missing from the list may exist
 *   too: never read its absence as the agent being gone;
 * - `absent`: there is no registry file;
 * - `invalid`: no registry could be read from it;
 * - `changed`: it was replaced while it was read.
 *
 * `registry` holds the registry's fields, its `agents` (records only) and its
 * `clientPresentation`, or is `null` unless the state is `available` or
 * `partial`.
 */
export function readAgentRegistryFile(path) {
  let descriptor;
  try {
    descriptor = openSync(path, "r");
    const before = fstatSync(descriptor, { bigint: true });
    if (!before.isFile() || before.size < 1n || before.size > BigInt(MAX_AGENT_REGISTRY_BYTES)) {
      return { state: "invalid", registry: null };
    }
    const lines = readLines(descriptor, before);
    if (lines !== undefined) return lines;
    return readWhole(descriptor, before);
  } catch (error) {
    return { state: error?.code === "ENOENT" ? "absent" : "invalid", registry: null };
  } finally {
    if (descriptor !== undefined) closeSync(descriptor);
  }
}

/** The `line-v1` layout read line by line, or `undefined` for a registry
 * without its marker. */
function readLines(descriptor, before) {
  let stage = "header";
  let fields;
  let clientPresentation = null;
  const agents = [];
  let unread = 0;
  let broken = false;
  const onLine = (line) => {
    switch (stage) {
      case "header": {
        if (line === null || !line.startsWith('{"layout":')) return false;
        let value;
        try {
          value = JSON.parse(`${withoutTrailingComma(line)}}`);
        } catch {
          return false;
        }
        if (!record(value) || value.layout !== AGENT_REGISTRY_LAYOUT) return false;
        const { layout: _layout, ...rest } = value;
        fields = rest;
        stage = "presentation";
        return true;
      }
      case "presentation":
        // The layout's second line is the presentation, read or not.
        if (line !== null && !line.startsWith(PRESENTATION_FIELD)) {
          broken = true;
          return false;
        }
        try {
          clientPresentation =
            line === null ? null : JSON.parse(withoutTrailingComma(line.slice(PRESENTATION_FIELD.length)));
        } catch {
          clientPresentation = null;
        }
        if (clientPresentation === null && line !== `${PRESENTATION_FIELD}null,`) unread += 1;
        stage = "agents-open";
        return true;
      case "agents-open":
        if (line !== AGENTS_OPEN) {
          broken = true;
          return false;
        }
        stage = "agents";
        return true;
      case "agents": {
        if (line === AGENTS_CLOSE) {
          stage = "end";
          return true;
        }
        let agent;
        try {
          agent = line === null ? undefined : JSON.parse(withoutTrailingComma(line));
        } catch {
          agent = undefined;
        }
        if (record(agent)) agents.push(agent);
        else unread += 1;
        return true;
      }
      default:
        if (line !== null && line.trim() === "") return true;
        broken = true;
        return false;
    }
  };
  const read = readVerifiedDescriptorLines(descriptor, before, onLine, {
    maxLineBytes: MAX_AGENT_REGISTRY_LINE_BYTES,
  });
  if (read === null) return { state: "changed", registry: null };
  if (fields === undefined) return undefined;
  if (broken || stage !== "end") return { state: "invalid", registry: null };
  return {
    state: unread > 0 ? "partial" : "available",
    registry: { ...fields, clientPresentation, agents },
  };
}

/** A registry in any other layout: one JSON document, parsed whole. */
function readWhole(descriptor, before) {
  const text = readVerifiedDescriptorText(descriptor, before);
  if (text === null) return { state: "changed", registry: null };
  const value = JSON.parse(text);
  if (!record(value) || !Array.isArray(value.agents)) return { state: "invalid", registry: null };
  const agents = value.agents.filter(record);
  return {
    state: agents.length < value.agents.length ? "partial" : "available",
    registry: { ...value, clientPresentation: value.clientPresentation ?? null, agents },
  };
}
