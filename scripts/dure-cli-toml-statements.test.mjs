import { parse } from "smol-toml";
import { describe, expect, it } from "vitest";
import { tomlTables } from "../cli/lib/toml-statements.mjs";

const reads = (read, document) => {
  try {
    read(document);
    return true;
  } catch {
    return false;
  }
};

describe("the statements of a TOML document", () => {
  it("gives each table its lines, its path and the strings set in it", () => {
    const content = [
      'title = "x" # first',
      "",
      "# about a",
      "[a]",
      'b = """',
      "[not.a.table]",
      '"""',
      "c = [",
      '  "one", # ] not the end',
      "  'two',",
      "]",
      "d.e = 1",
      "",
      "# about the next one",
      '[ "q.r" . \'s\' ]',
      "f = { g = [1, 2] }",
      "",
    ].join("\n");
    const tables = tomlTables(content);
    expect(tables.map(({ path }) => path)).toEqual([[], ["a"], ["q.r", "s"]]);
    expect(content.slice(tables[1].start, tables[1].end)).toBe(content.slice(content.indexOf("[a]"), content.indexOf("\n# about the next")));
    expect([...tables[1].values]).toEqual([["b", "[not.a.table]\n"], ["c", ["one", "two"]]]);
    expect(content.slice(tables[2].start, tables[2].end)).toBe('[ "q.r" . \'s\' ]\nf = { g = [1, 2] }\n');
  });

  it.each([
    '"a\\tb\\u00e9\\U0001f600\\"\\\\"', "'C:\\new'", '"""\n  one\\\n   two"""', '"""a "quoted" word"""',
    '"""ends in quotes"""""', "'''it's'''", '"{\\"schemaVersion\\":1}"', `'{"schemaVersion":1}'`,
  ])("reads the string %s as a TOML parser does", (value) => {
    expect(tomlTables(`v = ${value}`)[0].values.get("v")).toBe(parse(`v = ${value}`).v);
  });

  it.each([
    "a=[1,,2]", "a=[1 2]", "a=1 b=2", "a=01", "a=1.", "a=truex", 'a="\\q"', 'a="\\uD800"', 'a="x\ny"', 'a="open',
    'a="""open""', "a=[1", "a={b=1", "a=\n1", "a={b=\n1}", "[a", "[a]]", "[[a]", "[]", "[a.]", "[a]x", "a", "=1",
    "a=1\rb=2", "# x\u0001", 'a="\u0001"', '"""a"""=1', "a=0xG",
    "a={b=1,}", "a=[]", "a={}", "[[a]]\n[[a]]", " [a] # c", "a=1\r\nb=2", "\ufeffa=1", "a=1979-05-27 07:32:00Z",
    "a=-inf", "a=1_000.5e-3", "", "\n\n", "# only a comment",
  ])("accepts %j only when a TOML parser does", (document) => {
    expect(reads(tomlTables, document)).toBe(reads(parse, document));
  });

  it("says which line it can't read, without quoting it", () => {
    expect(() => tomlTables('a = 1\ntoken = "secret\n')).toThrow(/^line 2 is not valid TOML$/);
  });
});
