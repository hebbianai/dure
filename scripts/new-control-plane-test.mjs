import { appendFileSync, existsSync, lstatSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { declaredModules } from "./lib/rust-module-conditions.mjs";

const crate = "crates/dure-app/control-plane";
const workflow = 'include!("support/workflow.rs");';

// Only load a leaf by path. Its siblings, its own tests or live service state
// would otherwise enter the new program too.
function starter(program) {
  if (program.startsWith("workflow_")) return workflow;
  const source = join(crate, "src", `${program}.rs`);
  if (!existsSync(source) || ["lib", "main"].includes(program)) return "";
  const text = readFileSync(source, "utf8");
  if (/\b(?:crate|super|self)::|#\[(?:tokio::)?test\b|\binclude!/.test(text) || declaredModules(text).length) {
    return "";
  }
  return `#[path = "../src/${program}.rs"]\nmod ${program};`;
}

const keywords = new Set(`
  abstract as async await become box break const continue crate do dyn else enum extern
  false final fn for gen if impl in let loop macro match mod move mut override priv pub
  ref return self static struct super trait true try type typeof unsafe unsized use
  virtual where while yield
`.trim().split(/\s+/));

function identifier(word) {
  return word && /^[a-z][a-z0-9]*(?:_[a-z0-9]+)*$/.test(word) && !keywords.has(word);
}

function scaffold([program, name, ...extra]) {
  if (extra.length || ![program, name].every(identifier)) {
    throw new Error("Usage: node scripts/new-control-plane-test.mjs <area|workflow_area> <test_name>");
  }
  const file = join(crate, "tests", `${program}.rs`);
  const existing = lstatSync(file, { throwIfNoEntry: false });
  if (existing && !existing.isFile()) throw new Error(`Expected a regular file at ${file}`);
  const source = existing ? readFileSync(file, "utf8") : starter(program);
  if (new RegExp(`\\bfn\\s+${name}\\s*\\(`).test(source)) {
    throw new Error(`${name} already exists in ${file}`);
  }

  const body = source.includes(workflow)
    ? `    served_hub::with_hub(|root| {
        let descriptor = served_hub::descriptor(root).unwrap();
        todo!("Check the workflow for process {}", descriptor["processId"]);
    });`
    : '    todo!("Assert the expected behavior");';
  const test = `#[test]\nfn ${name}() {\n${body}\n}\n`;
  if (existing) appendFileSync(file, `${source.endsWith("\n") ? "" : "\n"}\n${test}`);
  else writeFileSync(file, source ? `${source}\n\n${test}` : test, { flag: "wx" });
  console.log(`Replace the todo! in ${file}.`);
  console.log(`cargo test --locked --manifest-path crates/dure-app/Cargo.toml -p dure-control-plane --profile dev --test ${program}`);
}

try {
  scaffold(process.argv.slice(2));
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
