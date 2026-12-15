import { describe, expect, it } from "vitest";
import {
  commandGroupHelp,
  commandUsage,
  formatCommandRows,
  formatGroupHelp,
  hasCommand,
  unknownCommand,
} from "../cli/lib/command-help.mjs";

const GROUP = {
  command: "dure demo",
  title: "dure demo — a group to test with",
  rows: [
    { name: "short", usage: ["dure demo short [--json]"], summary: ["Fits beside its usage"] },
    {
      name: "long",
      usage: ["dure demo long <ID> --with-a-very-long-option VALUE [--json]"],
      summary: ["Goes under its usage", "and so does its second line"],
    },
    { name: "pair", usage: ["dure demo pair <ID>"], summary: ["The first form"] },
    {
      name: "pair",
      usage: ["dure demo pair <ID> --wait", "               [--timeout SECONDS]"],
      summary: ["The second form"],
    },
    { name: "quiet", usage: ["dure demo quiet"], summary: ["Not listed"], unlisted: true },
  ],
  notes: [
    { text: "Every demo command says this." },
    { about: ["pair"], text: "Pair says this." },
    { about: ["quiet"], text: "Only quiet says this." },
  ],
};

describe("command group help", () => {
  it("lays rows out as dure --help does: beside the usage when it fits, else under it", () => {
    expect(formatCommandRows(GROUP.rows.slice(0, 2)).split("\n")).toEqual([
      "  dure demo short [--json]            Fits beside its usage",
      "  dure demo long <ID> --with-a-very-long-option VALUE [--json]",
      "                                      Goes under its usage",
      "                                      and so does its second line",
    ]);
    expect(formatCommandRows(GROUP.rows.slice(3, 4)).split("\n")).toEqual([
      "  dure demo pair <ID> --wait",
      "                 [--timeout SECONDS]  The second form",
    ]);
  });

  it("lists every listed row and the notes about them, and leaves an unlisted one out", () => {
    const help = formatGroupHelp(GROUP);

    expect(help.startsWith("dure demo — a group to test with\n\nUsage:\n")).toBe(true);
    expect(help).toContain(formatCommandRows(GROUP.rows.slice(0, 4)));
    expect(help).toContain("Every demo command says this.\n\nPair says this.");
    expect(help).not.toContain("quiet");
  });

  it.each([
    [[], "group"],
    [["help"], "group"],
    [["--help"], "group"],
    [["-h"], "group"],
    [["unknown", "--help"], "group"],
    [["help", "unknown"], "group"],
    [["pair", "--help"], "pair"],
    [["pair", "ID", "-h"], "pair"],
    [["help", "pair"], "pair"],
    [["quiet", "--help"], "quiet"],
  ])("%j asks for the %s help", (args, which) => {
    const help = commandGroupHelp(GROUP, args);

    if (which === "group") {
      expect(help).toBe(formatGroupHelp(GROUP));
      return;
    }
    const rows = GROUP.rows.filter((row) => row.name === which);
    expect(help.startsWith(`Usage:\n${formatCommandRows(rows)}\n\nEvery demo command says this.`)).toBe(true);
    expect(help.includes("Pair says this.")).toBe(which === "pair");
    expect(help.includes("Only quiet says this.")).toBe(which === "quiet");
  });

  it.each([[["short"]], [["pair", "ID"]], [["pair", "help"]], [["unknown"]]])(
    "%j asks for no help",
    (args) => {
      expect(commandGroupHelp(GROUP, args)).toBeUndefined();
    },
  );

  it("runs every row, listed or not, refuses any other name, and gives its usage to follow Usage:", () => {
    expect(["short", "pair", "quiet"].every((name) => hasCommand(GROUP, name))).toBe(true);
    expect([undefined, "unknown", "toString"].some((name) => hasCommand(GROUP, name))).toBe(false);
    expect(unknownCommand(GROUP, "unknown")).toBe(`Unknown command: dure demo unknown\n\n${formatGroupHelp(GROUP)}`);
    expect(commandUsage(GROUP, "short")).toBe("dure demo short [--json]");
    expect(commandUsage(GROUP, "pair")).toBe(
      "dure demo pair <ID>\n       dure demo pair <ID> --wait\n                      [--timeout SECONDS]",
    );
  });
});
