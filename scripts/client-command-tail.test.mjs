import { describe, expect, it } from "vitest";
import { readCommandTail } from "../cli/lib/client-command-tail.mjs";
import { parseClientPresentationCommand } from "../cli/lib/client-presentation-command.mjs";

describe("the options of a dure client command", () => {
  const forHost = { values: new Map([["--host", "host"]]), flags: new Map([["--json", "json"]]), optionLabel: "client pane create" };

  it.each([
    ["host ports ID --forward", "a port from 1 to 65535"],
    ["host ports ID --stop", "a port from 1 to 65535"],
    ["host key ID --fingerprint", "a SHA256 host key fingerprint"],
    ["host add --hostname", "a hostname"],
    ["host add --user", "an SSH user"],
    ["host add --port", "an SSH port number"],
    ["host add --identity-file", "a key file path"],
    ["unopened hide AGENT --expected-episode", "the episode number from dure client unopened get"],
    ["pane split SESSION --direction", "below or right"],
  ])("names the missing value for %s", (command, value) => {
    const args = command.split(" ");
    expect(() => parseClientPresentationCommand(args)).toThrow(`${args.at(-1)} needs ${value}.`);
  });

  it("reads values, flags and targets", () => {
    expect(readCommandTail(["notes", "--host", "host-1", "--json"], forHost))
      .toEqual({ options: { host: "host-1", json: true }, target: "notes", targets: ["notes"] });
  });

  it.each([["--backend", "db"], ["--backend=db"]])(
    "names --host where a command for a server gets its backend profile: %j", (...args) => {
      expect(() => readCommandTail(args, forHost)).toThrow("client pane create takes a server's host ID, "
        + "not its backend profile: --host HOST_ID. dure client host add prints it.");
    });

  it("keeps its plain refusal for any other option, and for --backend where no server is named or the host is given", () => {
    expect(() => readCommandTail(["--force"], forHost)).toThrow("Unsupported client pane create option: --force");
    expect(() => readCommandTail(["--host", "host-1", "--backend", "db"], forHost))
      .toThrow("Unsupported client pane create option: --backend");
    expect(() => readCommandTail(["--backend", "db"], { ...forHost, values: new Map() }))
      .toThrow("Unsupported client pane create option: --backend");
  });

  it.each([["pane", "create"], ["project", "add", "/srv/app"]])("says it for dure client %s %s", (...command) => {
    expect(() => parseClientPresentationCommand([...command, "--backend", "db"]))
      .toThrow(`client ${command.slice(0, 2).join(" ")} takes a server's host ID, not its backend profile: --host HOST_ID.`);
  });
});
