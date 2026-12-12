// Reads GitHub as JSON through the authenticated `gh` CLI, as workflow steps do
// with GH_TOKEN set to the job's token.
import { execFileSync } from "node:child_process";

const gh = (args) =>
  execFileSync("gh", args, {
    encoding: "utf8",
    maxBuffer: 32 * 1024 * 1024,
    // A request that hangs fails like any other, instead of holding its caller.
    timeout: 60_000,
    stdio: ["ignore", "pipe", "pipe"],
  });

/** One REST route. */
export function gitHubApi(route) {
  return JSON.parse(gh(["api", route]));
}

// `gh` fails when GraphQL reports an error, and still prints the response with
// GitHub's own reason.
function graphqlErrors(output) {
  try {
    return JSON.parse(output).errors.map(({ message }) => message).join("; ");
  } catch {
    return "";
  }
}

/** The data of one GraphQL query or mutation; throws GitHub's reason when it has errors. */
export function gitHubGraphql(query, variables = {}) {
  // -f sends a string as it is; -F sends a number as a number.
  const fields = Object.entries(variables).flatMap(([name, value]) => [
    typeof value === "string" ? "-f" : "-F",
    `${name}=${value}`,
  ]);
  try {
    return JSON.parse(gh(["api", "graphql", "-f", `query=${query}`, ...fields])).data;
  } catch (error) {
    throw new Error(graphqlErrors(error.stdout) || error.stderr?.trim() || error.message, { cause: error });
  }
}
