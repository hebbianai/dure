import { requireClosedHome } from "./app-control-location.mjs";

/** Whether a `dure` command reads the Dure home, by its first words alone: an
 * option further on, `--help` too, can be another one's value or be ignored.
 * `doctor` looks at the home itself, to say what is wrong with it, and the
 * retired `checkpoint` never fails. */
export function commandReadsHome([command, ...rest]) {
  if ([undefined, "-h", "--help", "version", "--version", "lead", "checkpoint", "comment"].includes(command)) return false;
  if (command === "help") return rest.length > 0 && rest[0] !== "lead";
  if (command === "doctor") return rest.includes("migrate-home");
  return !(command === "skills" && rest[0] === "get");
}

/** Refuses a command that reads a Dure home others can change
 * (`requireClosedHome`). */
export function checkHome(invocationArguments, fail) {
  if (!commandReadsHome(invocationArguments)) return;
  try {
    requireClosedHome();
  } catch (error) {
    fail(error.message);
  }
}
