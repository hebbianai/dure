import { spawnSync } from "node:child_process";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { requireWindowsProcessIdentitySupport } from "../lib/windows-process-identity-support.mjs";

// The package scripts run `sh scripts/...`, so sh is required beside bash.
const REQUIRED_COMMANDS = [
  "node",
  "pnpm",
  "cargo",
  "rustc",
  "git",
  "bash",
  "sh",
  "cscript.exe",
];
const WINDOWS_RUST_HOST = "x86_64-pc-windows-msvc";
// `rustup toolchain install` without a name installs the pinned toolchain from
// rustup 1.28; an older rustup needs `rustup self update` first.
const PINNED_RUST = "`rustup toolchain install` in this checkout for its pinned Rust";
const UPDATED_PINNED_RUST = `\`rustup self update\` and ${PINNED_RUST}`;

export function rustHostFromVerboseVersion(output) {
  return output
    .split(/\r?\n/u)
    .find((line) => line.startsWith("host: "))
    ?.slice("host: ".length);
}

export function assessWindowsDesktopHost({
  platform,
  architecture,
  tauriConfig,
  commandAvailable,
  rustHost,
}) {
  const problems = [];
  if (platform !== "win32") {
    problems.push(`platform:${platform}`);
  }
  if (architecture !== "x64") {
    problems.push(`architecture:${architecture}`);
  }
  if (tauriConfig) {
    problems.push("environment:TAURI_CONFIG");
  }
  for (const command of REQUIRED_COMMANDS) {
    if (!commandAvailable(command)) {
      problems.push(`command:${command}`);
    }
  }
  if (rustHost !== WINDOWS_RUST_HOST) {
    problems.push(`rust-host:${rustHost || "unavailable"}`);
  }
  return problems;
}

/**
 * What the doctor reports for the problems `assessWindowsDesktopHost` found:
 * the problems, then one step per remedy (Git for Windows brings git, bash and
 * sh; rustup brings cargo and rustc), as the Linux doctor does.
 */
export function windowsDesktopDoctorFailure(problems, { nodeDirectory }) {
  return [
    `Windows desktop prerequisites are incomplete: ${problems.join(", ")}`,
    "Windows setup:",
    ...setupSteps(problems, { nodeDirectory }).map((step) => `  ${step}`),
  ].join("\n");
}

function setupSteps(problems, { nodeDirectory }) {
  const found = new Set(problems);
  if (problems.some((problem) => problem.startsWith("platform:"))) {
    return [
      "The Windows desktop app builds only on Windows x86_64; see Platforms in CONTRIBUTING.md for this host.",
    ];
  }
  const architecture = problems.find((problem) => problem.startsWith("architecture:"));
  if (architecture) {
    return [
      `The installer and its Hmux programs are x86_64 only: run the doctor with an x64 Node on Windows x86_64 (this Node is ${architecture.slice("architecture:".length)}).`,
    ];
  }
  const steps = [];
  if (found.has("environment:TAURI_CONFIG")) {
    steps.push(
      "Unset TAURI_CONFIG (PowerShell: `Remove-Item Env:TAURI_CONFIG`, Git Bash: `unset TAURI_CONFIG`): Tauri would merge it into the installer's configuration.",
    );
  }
  if (found.has("command:node")) {
    steps.push(`Add the folder of the Node that runs this doctor to PATH: ${nodeDirectory}`);
  }
  if (found.has("command:pnpm")) {
    steps.push(
      "Run `corepack enable`, from a terminal started as administrator if Node is installed under Program Files; it adds the pinned pnpm beside node.",
    );
  }
  if (found.has("command:git")) {
    steps.push("Install Git for Windows: `winget install --id Git.Git -e --source winget`.");
  }
  if (found.has("command:bash") || found.has("command:sh")) {
    steps.push(
      "Add the bin folder of Git for Windows to PATH (C:\\Program Files\\Git\\bin by default): it holds bash and sh, and its installer adds only git.",
    );
  }
  const rustMissing = found.has("command:cargo") || found.has("command:rustc");
  if (rustMissing) {
    steps.push(
      `Install Rust with rustup (\`winget install --id Rustlang.Rustup -e --source winget\`, or rustup-init.exe from https://rustup.rs/), open a new terminal, then run ${PINNED_RUST}.`,
    );
  }
  const rustHost = problems.find((problem) => problem.startsWith("rust-host:"));
  if (rustHost === "rust-host:unavailable" && !rustMissing) {
    steps.push(`\`rustc -vV\` failed in this checkout: run ${UPDATED_PINNED_RUST}.`);
  } else if (rustHost && rustHost !== "rust-host:unavailable") {
    steps.push(`Make MSVC rustup's default host with \`rustup set default-host ${WINDOWS_RUST_HOST}\`, then run ${UPDATED_PINNED_RUST}.`);
  }
  if (found.has("command:cscript.exe")) {
    steps.push(
      "cscript.exe, the Windows Script Host that Dure's process checks run, is in %SystemRoot%\\System32: put that folder on PATH, or restore Windows Script Host if the file is gone.",
    );
  }
  steps.push(
    "Open a new terminal after a change to PATH. The doctor does not check the MSVC C++ build tools or WebView2: install them as https://v2.tauri.app/start/prerequisites/ describes.",
  );
  return steps;
}

// where.exe by its full path: without System32 on PATH a bare where.exe would not
// start, and every command would look missing.
function onPath(whereExe, command) {
  const result = spawnSync(whereExe, [command], {
    encoding: "utf8",
    windowsHide: true,
  });
  return result.status === 0 && result.stdout.trim().length > 0;
}

function rustHost() {
  const result = spawnSync("rustc", ["-vV"], {
    encoding: "utf8",
    windowsHide: true,
  });
  if (result.status !== 0) return undefined;
  return rustHostFromVerboseVersion(result.stdout);
}

export function runWindowsDesktopDoctor({
  platform = process.platform,
  architecture = process.arch,
  environment = process.env,
} = {}) {
  const whereExe = path.win32.join(
    environment.SystemRoot ?? "C:\\Windows",
    "System32",
    "where.exe",
  );
  const problems = assessWindowsDesktopHost({
    platform,
    architecture,
    tauriConfig: environment.TAURI_CONFIG,
    commandAvailable: (command) => onPath(whereExe, command),
    rustHost: rustHost(),
  });
  if (problems.length > 0) {
    throw new Error(
      windowsDesktopDoctorFailure(problems, {
        nodeDirectory: path.dirname(process.execPath),
      }),
    );
  }
  return WINDOWS_RUST_HOST;
}

if (
  process.argv[1] &&
  pathToFileURL(process.argv[1]).href === import.meta.url
) {
  void (async () => {
    const target = runWindowsDesktopDoctor();
    await requireWindowsProcessIdentitySupport();
    console.log(`windows desktop prerequisites ready: target=${target}`);
  })().catch((error) => {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  });
}
