import { describe, expect, it } from "vitest";
import { readCommandTail } from "../cli/lib/client-command-tail.mjs";
import { parseClientPresentationCommand } from "../cli/lib/client-presentation-command.mjs";

describe("the options of a dure client command", () => {
  const forHost = { values: new Map([["--host", "host"]]), flags: new Map([["--json", "json"]]), optionLabel: "client pane create" };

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
