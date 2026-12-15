import { describe, expect, it } from "vitest";
import {
  childGroup,
  commandGroupHelp,
  commandUsage,
  formatCommandRows,
  formatGroupHelp,
  formatGroupRows,
  formatSubcommandHelp,
  groupRow,
  hasCommand,
  rowsNamed,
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

  it("gives dure --help the listed rows alone", () => {
    expect(formatGroupRows(GROUP)).toBe(formatCommandRows(GROUP.rows.slice(0, 4)));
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

const SHARED = { text: "Every demo group says this." };
const CHILD_A = {
  command: "dure demo a",
  title: "dure demo a — the first child",
  rows: [{ name: "go", usage: ["dure demo a go"], summary: ["Go"] }],
  notes: [{ about: ["go"], text: "Go says this." }, SHARED],
};
const CHILD_B = {
  command: "dure demo b",
  title: "dure demo b — the second child",
  rows: [{ name: "stop", usage: ["dure demo b stop"], summary: ["Stop"] }],
  notes: [SHARED],
};
const PARENT = {
  command: "dure demo",
  title: "dure demo — a parent",
  rows: [{ name: "look", usage: ["dure demo look"], summary: ["Look"] }],
  notes: [SHARED],
  groups: { a: CHILD_A, b: CHILD_B },
};

describe("a group of groups", () => {
  it("lists its own rows and its children's, and a note they share once", () => {
    expect(formatGroupHelp(PARENT)).toBe(
      `dure demo — a parent\n\nUsage:\n${formatCommandRows([...PARENT.rows, ...CHILD_A.rows, ...CHILD_B.rows])}` +
        "\n\nEvery demo group says this.\n\nGo says this.",
    );
  });

  it.each([
    [["a", "--help"], formatGroupHelp(CHILD_A)],
    [["help", "a"], formatGroupHelp(CHILD_A)],
    [["a", "help"], formatGroupHelp(CHILD_A)],
    [["a", "go", "--help"], formatSubcommandHelp(CHILD_A, "go")],
    [["a", "help", "go"], formatSubcommandHelp(CHILD_A, "go")],
    [["help", "a", "go"], formatSubcommandHelp(CHILD_A, "go")],
    [["--help", "a", "go"], formatSubcommandHelp(CHILD_A, "go")],
    [["look", "--help"], formatSubcommandHelp(PARENT, "look")],
    [["--help"], formatGroupHelp(PARENT)],
    [["a", "go"], undefined],
    [["b", "stop", "ID"], undefined],
  ])("%j asks a child for its help where it names one", (args, help) => {
    expect(commandGroupHelp(PARENT, args)).toBe(help);
  });

  it("finds a child only by the word that runs it", () => {
    expect(childGroup(PARENT, "a")).toBe(CHILD_A);
    expect([undefined, "look", "toString", "__proto__"].map((word) => childGroup(PARENT, word))).toEqual([
      undefined, undefined, undefined, undefined,
    ]);
    expect(childGroup(GROUP, "short")).toBeUndefined();
  });

  it("stands for a whole group with its listed subcommands and what its title says", () => {
    expect(groupRow(GROUP)).toEqual({ usage: ["dure demo <short|long|pair> ..."], summary: ["A group to test with"] });
    expect(rowsNamed(GROUP, "pair", "short")).toEqual([GROUP.rows[0], GROUP.rows[2], GROUP.rows[3]]);
  });
});
