import { boundedText } from "./contracts/wire-validation.mjs";

export function validProjectPath(value) {
  return typeof value === "string" && value.startsWith("/") && boundedText(value, 4_096);
}
