// Where each statement of a TOML document starts and ends, and the strings it
// sets. A provider's settings are the person's: Dure takes its own lines out
// and leaves every other byte, which parsing and writing the document again
// would not. A document that can't be read to its end throws, so nothing is
// ever cut out of one Dure doesn't understand. A date that doesn't exist and a
// table set both by its header and by keys are read: they don't change where a
// statement ends.

const BARE_KEY = /[A-Za-z0-9_-]+/y;
const SPACE = /[ \t]*/y;
const COMMENT = /#[^\u0000-\u0008\n-\u001f\u007f]*/y;
const LINE_END = /\r?\n/y;
// Numbers, dates, times and booleans: only their shape matters here.
const SCALAR =
  /(?:true|false|[+-]?(?:inf|nan)|0x[0-9A-Fa-f](?:_?[0-9A-Fa-f])*|0o[0-7](?:_?[0-7])*|0b[01](?:_?[01])*|\d{4}-\d\d-\d\d(?:[Tt ]\d\d:\d\d(?::\d\d(?:\.\d+)?)?(?:[Zz]|[+-]\d\d:\d\d)?)?|\d\d:\d\d(?::\d\d(?:\.\d+)?)?|[+-]?(?:0|[1-9](?:_?\d)*)(?:\.\d(?:_?\d)*)?(?:[eE][+-]?\d(?:_?\d)*)?)(?![A-Za-z0-9_.:+-])/y;
const ESCAPES = { b: "\b", t: "\t", n: "\n", f: "\f", r: "\r", e: "\u001b", '"': '"', "\\": "\\" };
const HEX_ESCAPES = { x: 2, u: 4, U: 8 };
const MAX_DEPTH = 64;

/** A value whose content Dure has no use for. */
const OPAQUE = Symbol("toml value");

class Reader {
  constructor(content, onString) {
    this.onString = onString;
    this.content = content;
    this.at = content.startsWith("\ufeff") ? 1 : 0;
  }

  fail() {
    const line = this.content.slice(0, this.at).split("\n").length;
    throw new Error(`line ${line} is not valid TOML`);
  }

  /** The text `pattern` (sticky) matches here, or null. */
  take(pattern) {
    pattern.lastIndex = this.at;
    const match = pattern.exec(this.content);
    if (match === null) return null;
    this.at += match[0].length;
    return match[0];
  }

  skip(text) {
    if (!this.content.startsWith(text, this.at)) return false;
    this.at += text.length;
    return true;
  }

  expect(text) {
    if (!this.skip(text)) this.fail();
  }

  /** Spaces, comments and line ends, as an array allows between its values. */
  blank() {
    do this.take(SPACE);
    while (this.take(COMMENT) !== null || this.take(LINE_END) !== null);
  }

  endOfLine() {
    this.take(SPACE);
    this.take(COMMENT);
    if (this.at < this.content.length && this.take(LINE_END) === null) this.fail();
  }

  string(multiline) {
    const quote = this.content[this.at];
    const fence = quote.repeat(3);
    const block = this.content.startsWith(fence, this.at);
    if (block && !multiline) this.fail();
    this.at += block ? 3 : 1;
    if (block) this.take(LINE_END);
    let text = "";
    for (;;) {
      const character = this.content[this.at];
      if (character === undefined) this.fail();
      if (character === quote && (!block || this.content.startsWith(fence, this.at))) {
        this.at += block ? 3 : 1;
        // Up to two more quotes belong to the text before the closing three.
        for (let extra = 0; block && extra < 2 && this.skip(quote); extra += 1) text += quote;
        return text;
      }
      if (character === "\\" && quote === '"') {
        text += this.escape(block);
        continue;
      }
      const control = character < " " || character === "\u007f";
      if (control && character !== "\t" && !(block && this.content.slice(this.at).match(/^\r?\n/))) this.fail();
      text += character;
      this.at += 1;
    }
  }

  escape(block) {
    this.at += 1;
    if (block && this.take(/[ \t]*\r?\n(?:[ \t]|\r?\n)*/y) !== null) return "";
    const name = this.content[this.at];
    this.at += 1;
    if (Object.hasOwn(ESCAPES, name)) return ESCAPES[name];
    const digits = this.content.slice(this.at, this.at + (HEX_ESCAPES[name] ?? 0));
    if (digits === "" || digits.length !== HEX_ESCAPES[name] || !/^[0-9A-Fa-f]+$/.test(digits)) this.fail();
    const code = Number.parseInt(digits, 16);
    if (code > 0x10ffff || (code >= 0xd800 && code <= 0xdfff)) this.fail();
    this.at += digits.length;
    return String.fromCodePoint(code);
  }

  key() {
    const path = [];
    do {
      this.take(SPACE);
      const quoted = this.content[this.at] === '"' || this.content[this.at] === "'";
      path.push(quoted ? this.string(false) : (this.take(BARE_KEY) ?? this.fail()));
      this.take(SPACE);
    } while (this.skip("."));
    return path;
  }

  value(depth = 0) {
    if (depth > MAX_DEPTH) this.fail();
    const first = this.content[this.at];
    if (first === '"' || first === "'") {
      const value = this.string(true);
      this.onString?.(value);
      return value;
    }
    if (this.skip("[")) {
      const values = [];
      for (this.blank(); !this.skip("]"); this.blank()) {
        values.push(this.value(depth + 1));
        this.blank();
        if (!this.skip(",") && this.content[this.at] !== "]") this.fail();
      }
      return values;
    }
    if (this.skip("{")) {
      for (this.blank(); !this.skip("}"); this.blank()) {
        this.key();
        this.expect("=");
        this.take(SPACE);
        this.value(depth + 1);
        this.blank();
        if (!this.skip(",") && this.content[this.at] !== "}") this.fail();
      }
      return OPAQUE;
    }
    if (this.take(SCALAR) === null) this.fail();
    return OPAQUE;
  }
}

/**
 * onString visits string values (including inside inline tables and arrays), never keys.
 * The tables of `content` in order, each with the `path` its header names, the
 * lines from its header at `start` to the last statement in it at `end`, the
 * `header` line itself and its `statements`. What comes before the first header
 * has the path `[]` and an empty header. A statement has the lines from `start` to `end`, the `path` it sets below its
 * table and the `value`: strings and arrays of strings as they are, anything
 * else as a marker that equals nothing. The `comments` are the lines that hold
 * only one, with their `text`; the ones after a table's last statement are in no
 * table, as they can be about the next one. Throws when the document can't be
 * read, or sets a table or a key twice.
 */
export function tomlStatements(content, onString) {
  const reader = new Reader(content, onString);
  const tables = [{ path: [], start: 0, end: 0, header: { start: 0, end: 0 }, statements: [] }];
  const comments = [];
  const headers = new Set();
  let keys = new Set();
  const once = (seen, path) => {
    const name = path.map((part) => JSON.stringify(part)).join(".");
    if (seen.has(name)) reader.fail();
    seen.add(name);
    return name;
  };
  while (reader.at < content.length) {
    const start = reader.at;
    reader.take(SPACE);
    const text = reader.take(COMMENT);
    if (text !== null) {
      reader.endOfLine();
      comments.push({ text: text.trimEnd(), start, end: reader.at });
    } else if (reader.skip("[")) {
      const list = reader.skip("[");
      const path = reader.key();
      reader.expect(list ? "]]" : "]");
      if (list) {
        // Each entry of a list has tables of its own below it.
        const below = `${path.map((part) => JSON.stringify(part)).join(".")}.`;
        for (const name of headers) if (name.startsWith(below)) headers.delete(name);
      } else {
        once(headers, path);
      }
      keys = new Set();
      reader.endOfLine();
      tables.push({ path, start, end: reader.at, header: { start, end: reader.at }, statements: [] });
    } else if (/^[^\r\n]/.test(content[reader.at] ?? "")) {
      const path = reader.key();
      reader.expect("=");
      reader.take(SPACE);
      const value = reader.value();
      once(keys, path);
      reader.endOfLine();
      const table = tables.at(-1);
      table.statements.push({ path, value, start, end: reader.at });
      table.end = reader.at;
    } else {
      reader.endOfLine();
    }
  }
  return { tables, comments };
}
