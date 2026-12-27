import { boundedText } from "./contracts/wire-validation.mjs";

/** A folder's absolute path as its own system writes it: the backend that
 * holds the project can run on another one. */
const ABSOLUTE_PATH = /^(?:\/|[A-Za-z]:[\\/]|\\\\)/;

export function validProjectPath(value) {
  return typeof value === "string" && ABSOLUTE_PATH.test(value) && boundedText(value, 4_096);
}
