import { randomBytes } from "node:crypto";
import { copyFileSync, existsSync, writeFileSync } from "node:fs";
import { basename, join } from "node:path";

export const windows = process.platform === "win32";
export const program = (name) => windows ? name + ".exe" : name;
export const address = ({ transport: { endpoint } }) => endpoint.name ?? endpoint.path;

export function localEndpoint(path) {
  if (!windows) return { kind: "unix_socket", path };
  return { kind: "windows_named_pipe", name: "\\\\.\\pipe\\dure-" + randomBytes(16).toString("hex") };
}

// Stand in for the native gateway only inside the disposable Node executable.
// The CLI talks exclusively to its stdin/stdout. The fixture owns the pipe.
export function gatewayEnvironment(root, platform = process.platform) {
  const env = {};
  if (platform === "win32") {
    env.DURE_CONTROL_PLANE_BIN = join(root, "dure-control-plane.exe");
    nodeProgram(env.DURE_CONTROL_PLANE_BIN, "process.exit(64);", env, platform);
  }
  return env;
}

// Windows cannot launch a script by its shebang. Give the fixture its own
// executable identity and run its code before Node looks for a main script.
export function nodeProgram(executable, source, environment, platform = process.platform) {
  if (platform !== "win32") {
    writeFileSync(executable, "#!" + process.execPath + "\n" + source, { mode: 0o700 });
    return;
  }
  if (!existsSync(executable)) copyFileSync(process.execPath, executable);
  const preload = executable + ".cjs";
  writeFileSync(preload, [
    'const { basename } = require("node:path");',
    'if (basename(process.execPath) === ' + JSON.stringify(basename(executable)) + ' || basename(process.execPath) === "client-control-plane.exe") {',
    '  process.argv.splice(1, 1, __filename, basename(process.argv[1]));',
    '  if (process.argv[2] === "gateway") {',
    // Node resolved the main argument before running this preload. Point it
    // back here so an async gateway has time to finish after the preload.
    '    require("node:module").registerHooks({ resolve(name, context, next) {',
    '      if (!context.parentURL && basename(name) === "gateway") {',
    '        return { shortCircuit: true, url: require("node:url").pathToFileURL(__filename).href };',
    '      }',
    '      return next(name, context);',
    '    } });',
    '    if (process.argv[3] !== "--socket-hex" || process.argv[5] !== "--expected-generation") process.exit(64);',
    '    const pipe = require("node:net").connect(Buffer.from(process.argv[4], "hex").toString("utf8"));',
    '    pipe.on("error", () => process.exit(1));',
    '    process.stdin.pipe(pipe, { end: false });',
    '    pipe.pipe(process.stdout);',
    '  } else {',
    source,
    "  }",
    "}",
  ].join("\n"));
  environment.NODE_OPTIONS = "--require=" + JSON.stringify(preload.replaceAll("\\", "/"));
}
