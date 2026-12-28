// Reading the arguments of a `dure client` command: its options, flags and
// targets, each bounded, and refused with the argument that is wrong.

import { missingOptionValue } from "./option-value.mjs";
export const MAX_ID_CHARACTERS = 512;
const MAX_PATH_CHARACTERS = 4096;

export class ClientPresentationCommandError extends Error {
  constructor(code, message, options = {}) {
    super(message, options);
    this.name = "ClientPresentationCommandError";
    this.code = code;
  }
}

export function invalidRequest(message) {
  return new ClientPresentationCommandError("invalid_request", message);
}

export function containsControlCharacter(value) {
  return [...value].some((character) => {
    const code = character.codePointAt(0);
    return code < 32 || code === 127;
  });
}

export function boundedIdentity(value, label, maxCharacters = MAX_ID_CHARACTERS) {
  const normalized = typeof value === "string" ? value.trim() : "";
  if (!normalized) throw invalidRequest(`${label} is required.`);
  if (
    normalized.length > maxCharacters ||
    containsControlCharacter(normalized)
  ) {
    throw invalidRequest(`${label} is invalid.`);
  }
  return normalized;
}

export function boundedPath(value) {
  const path = typeof value === "string" ? value : "";
  if (
    !path ||
    path.length > MAX_PATH_CHARACTERS ||
    containsControlCharacter(path)
  ) {
    throw invalidRequest("cwd is invalid.");
  }
  return path;
}

export function readCommandTail(args, { values, flags, optionLabel, maxTargets = 1 }) {
  const options = {};
  const seen = new Set();
  const targets = [];

  for (let index = 0; index < args.length; index += 1) {
    const argument = args[index];
    const valueKey = values.get(argument);
    const flagKey = flags.get(argument);
    const optionKey = valueKey ?? flagKey;
    if (optionKey) {
      if (seen.has(optionKey)) {
        throw invalidRequest(`${argument} may only be specified once.`);
      }
      seen.add(optionKey);
      if (valueKey) {
        const value = args[index + 1];
        if (value === undefined && !args.includes("--json")) throw invalidRequest(missingOptionValue(argument));
        if (value === undefined || value.startsWith("-")) {
          throw invalidRequest(`${argument} requires a value.`);
        }
        options[valueKey] = value;
        index += 1;
      } else {
        options[flagKey] = true;
      }
      continue;
    }
    if (argument.startsWith("-")) {
      // The app knows a server by its SSH host, not by a backend's profile.
      if (argument.split("=", 1)[0] === "--backend" && values.has("--host") && !args.includes("--host")) {
        throw invalidRequest(`${optionLabel} takes a server's host ID, not its backend profile: --host HOST_ID. ` +
          "dure client host add prints it.");
      }
      throw invalidRequest(`Unsupported ${optionLabel} option: ${argument}`);
    }
    if (targets.length >= maxTargets) {
      throw invalidRequest(`Unexpected ${optionLabel} argument: ${argument}`);
    }
    targets.push(argument);
  }
  return { options, target: targets[0], targets };
}

export function humanReceiptIdentity(value) {
  return typeof value === "string" &&
    value.length <= MAX_ID_CHARACTERS &&
    !containsControlCharacter(value)
    ? value
    : null;
}
