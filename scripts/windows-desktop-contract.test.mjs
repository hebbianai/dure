import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, test } from "vitest";
import YAML from "yaml";
import {
  assessWindowsDesktopHost,
  rustHostFromVerboseVersion,
  windowsDesktopDoctorFailure,
} from "./qa/windows-desktop-doctor.mjs";

const repositoryRoot = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "..",
);
const read = (relativePath) =>
  fs.readFileSync(path.join(repositoryRoot, relativePath), "utf8");
const json = (relativePath) => JSON.parse(read(relativePath));

describe("Windows desktop configuration boundary", () => {
  test("uses a Windows-only build path with native Hmux sidecars", () => {
    const windows = json("src-tauri/tauri.windows.conf.json");

    expect(windows.build.beforeDevCommand).toBe("pnpm dev:windows");
    expect(windows.build.beforeBuildCommand).toBe("pnpm build:windows");
    expect(windows.bundle.externalBin).toEqual([
      "binaries/hmux-runtime",
      "binaries/hmux",
    ]);
    expect(windows.bundle.resources).toEqual({
      "resources/remote-git-checkout-helper/":
        "resources/remote-git-checkout-helper/",
    });
    expect(windows.bundle.icon).toEqual(["icons/icon.ico"]);
  });

  test("ships one current-user NSIS preview and defers updater publication", () => {
    const windows = json("src-tauri/tauri.windows.conf.json");

    expect(windows.bundle.targets).toEqual(["nsis"]);
    expect(windows.bundle.createUpdaterArtifacts).toBe(false);
    expect(windows.bundle.windows.nsis.installMode).toBe("currentUser");
    expect(windows.bundle.windows.webviewInstallMode.type).toBe(
      "downloadBootstrapper",
    );
  });

  // An update leaves what the new version no longer ships, and Tauri's
  // uninstaller deletes only its own version's files (#4747).
  test("the uninstaller removes every shipped file, also once a later version drops it", () => {
    const hooks = "src-tauri/windows/installer-hooks.nsh";
    // What the installer's own hooks delete doesn't count.
    const uninstalling = [
      ...read(hooks).matchAll(/^!macro NSIS_HOOK_(?:PRE|POST)UNINSTALL$[^]*?^!macroend$/gm),
    ].join("\n");
    const paths = (command) =>
      [...uninstalling.matchAll(new RegExp(`^ *${command} "\\$INSTDIR(.*)"$`, "gm"))].map(
        ([, file]) => file.slice(1).replaceAll("\\", "/"),
      );
    const folders = paths("RMDir /r");
    const files = paths("Delete");
    const emptied = paths("RMDir");

    const retired = ["plugins/beads/"];
    const shipped = ["src-tauri/tauri.conf.json", "src-tauri/tauri.windows.conf.json"].flatMap(
      (config) => {
        const { externalBin, resources } = json(config).bundle;
        return [
          ...externalBin.map((program) => `${path.posix.basename(program)}.exe`),
          ...Object.values(resources),
        ];
      },
    );
    const removed = (target) =>
      folders.some((folder) => `${target}/`.startsWith(`${folder}/`)) ||
      files.some((file) => path.posix.matchesGlob(target, file));
    expect(
      [...retired, ...shipped].filter((target) => !removed(target)),
      `Add these to ${hooks}, and never take a line out there: a retired resource is still on the machine of everybody who updated from a version that had it`,
    ).toEqual([]);

    // The person's own files can be beside Dure's, so what holds them goes only when empty.
    expect(folders.filter((folder) => !/^(plugins|resources)\/[\w-]+$/.test(folder))).toEqual([]);
    expect(emptied).toEqual(["plugins", "resources", ""]);
  });
});

describe("Windows desktop build gate", () => {
  const packageJson = json("package.json");

  test("uses the toolchain-owned COFF linker for every Windows Cargo boundary", () => {
    const cargoConfig = read(".cargo/config.toml");

    expect(cargoConfig).toContain("[target.x86_64-pc-windows-msvc]");
    expect(cargoConfig).toContain('linker = "rust-lld"');
    expect(cargoConfig).toContain('linker-flavor=lld-link');
  });

  test("has native verify, bundle, and frontend-only Windows build commands", () => {
    expect(packageJson.scripts["dev:windows"]).toBe("vite");
    expect(packageJson.scripts["build:windows"]).toBe(
      "pnpm git-checkout:remote:stage && pnpm typecheck && pnpm build:frontend",
    );
    expect(packageJson.scripts["app:windows:doctor"]).toBe(
      "node scripts/qa/windows-desktop-doctor.mjs",
    );
    expect(packageJson.scripts["app:windows:verify"]).toContain(
      "--package hmux-client --test windows_named_pipe_attach",
    );
    expect(packageJson.scripts["app:windows:verify"]).toContain(
      "--package hmux-runtime --test discovery_census_worker",
    );
    expect(packageJson.scripts["app:windows:verify"]).toContain(
      "pnpm hmux:runtime:stage:release",
    );
    expect(packageJson.scripts["app:windows:verify"]).toContain(
      "pnpm git-checkout:remote:stage",
    );
    expect(packageJson.scripts["app:windows:verify"]).toContain(
      "sh scripts/build-hmux-product-runtime.sh x86_64-pc-windows-msvc",
    );
    expect(packageJson.scripts["app:windows:verify"]).toContain(
      "--package hmux-runtime --test windows_native_runtime -- --nocapture",
    );
    expect(packageJson.scripts["app:windows:verify"]).toContain(
      "cargo test --locked --manifest-path src-tauri/Cargo.toml --bin dure",
    );
    expect(packageJson.scripts["app:windows:verify"]).toContain(
      "cargo clippy --locked --manifest-path src-tauri/Cargo.toml --bin dure -- -D warnings",
    );
    expect(packageJson.scripts["app:windows:verify"]).toContain(
      "pnpm verify:frontend",
    );
    expect(packageJson.scripts["verify:push:desktop"]).toContain(
      "src/lib/workspace/window/windows.test.ts",
    );
    expect(packageJson.scripts["app:windows:build"]).toContain(
      "run-with-build-storage.mjs full",
    );
    expect(packageJson.scripts["app:windows:build:implementation"]).toContain(
      "tauri build --bundles nsis",
    );
    expect(packageJson.scripts["app:windows:build:implementation"]).toContain(
      "pnpm hmux:runtime:stage:release",
    );
  });

  // Rust 1.85.0 builds only the terminal core and the terminal-state protocol,
  // and Hmux's code needs a newer one (#4772).
  test("lints Hmux with the pinned toolchain", () => {
    const verify = packageJson.scripts["app:windows:verify"];

    // The whole command, so an argument added or dropped shows.
    expect(verify.split(" && ")).toContain(
      "sh scripts/build-hmux-product-runtime.sh x86_64-pc-windows-msvc -- cargo clippy --locked --manifest-path hmux/Cargo.toml --package hmux-host --package hmux-runtime --all-targets -- -D warnings",
    );
    expect(verify).not.toMatch(/cargo \+|rustup run|RUSTUP_TOOLCHAIN/);
  });

  test("rejects non-Windows, inherited config, and the wrong Rust host", () => {
    expect(
      assessWindowsDesktopHost({
        platform: "darwin",
        architecture: "arm64",
        tauriConfig: '{"app":{"macOSPrivateApi":true}}',
        commandAvailable: () => true,
        rustHost: "aarch64-apple-darwin",
      }),
    ).toEqual([
      "platform:darwin",
      "architecture:arm64",
      "environment:TAURI_CONFIG",
      "rust-host:aarch64-apple-darwin",
    ]);
    expect(
      rustHostFromVerboseVersion(
        "rustc 1.97.1\r\nbinary: rustc\r\nhost: x86_64-pc-windows-msvc\r\n",
      ),
    ).toBe("x86_64-pc-windows-msvc");
    expect(
      assessWindowsDesktopHost({
        platform: "win32",
        architecture: "x64",
        tauriConfig: undefined,
        commandAvailable: (command) => command !== "bash",
        rustHost: "x86_64-pc-windows-msvc",
      }),
    ).toEqual(["command:bash"]);
  });

  const windowsHost = (overrides) =>
    assessWindowsDesktopHost({
      platform: "win32",
      architecture: "x64",
      tauriConfig: undefined,
      commandAvailable: () => true,
      rustHost: "x86_64-pc-windows-msvc",
      ...overrides,
    });
  const failure = (problems) =>
    windowsDesktopDoctorFailure(problems, {
      nodeDirectory: "C:\\Program Files\\nodejs",
    }).split("\n");
  const LAST_STEP =
    "  Open a new terminal after a change to PATH. The doctor does not check the MSVC C++ build tools or WebView2: install them as https://v2.tauri.app/start/prerequisites/ describes.";

  test("tells a fresh Windows host how to install each missing tool once", () => {
    const problems = windowsHost({
      commandAvailable: (command) => command === "node" || command === "cscript.exe",
      rustHost: undefined,
    });

    expect(problems).toEqual([
      "command:pnpm",
      "command:cargo",
      "command:rustc",
      "command:git",
      "command:bash",
      "command:sh",
      "rust-host:unavailable",
    ]);
    expect(failure(problems)).toEqual([
      "Windows desktop prerequisites are incomplete: command:pnpm, command:cargo, command:rustc, command:git, command:bash, command:sh, rust-host:unavailable",
      "Windows setup:",
      "  Run `corepack enable`, from a terminal started as administrator if Node is installed under Program Files; it adds the pinned pnpm beside node.",
      "  Install Git for Windows: `winget install --id Git.Git -e --source winget`.",
      "  Add the bin folder of Git for Windows to PATH (C:\\Program Files\\Git\\bin by default): it holds bash and sh, and its installer adds only git.",
      "  Install Rust with rustup (`winget install --id Rustlang.Rustup -e --source winget`, or rustup-init.exe from https://rustup.rs/), open a new terminal, then run `rustup toolchain install` in this checkout for its pinned Rust.",
      LAST_STEP,
    ]);
  });

  test("names the fix for an inherited config, sh alone, a GNU Rust host and System32 off PATH", () => {
    expect(
      failure(
        windowsHost({
          tauriConfig: '{"identifier":"dev.example.live"}',
          commandAvailable: (command) => command !== "sh" && command !== "cscript.exe",
          rustHost: "x86_64-pc-windows-gnu",
        }),
      ),
    ).toEqual([
      "Windows desktop prerequisites are incomplete: environment:TAURI_CONFIG, command:sh, command:cscript.exe, rust-host:x86_64-pc-windows-gnu",
      "Windows setup:",
      "  Unset TAURI_CONFIG (PowerShell: `Remove-Item Env:TAURI_CONFIG`, Git Bash: `unset TAURI_CONFIG`): Tauri would merge it into the installer's configuration.",
      "  Add the bin folder of Git for Windows to PATH (C:\\Program Files\\Git\\bin by default): it holds bash and sh, and its installer adds only git.",
      "  Make MSVC rustup's default host with `rustup set default-host x86_64-pc-windows-msvc`, then run `rustup self update` and `rustup toolchain install` in this checkout for its pinned Rust.",
      "  cscript.exe, the Windows Script Host that Dure's process checks run, is in %SystemRoot%\\System32: put that folder on PATH, or restore Windows Script Host if the file is gone.",
      LAST_STEP,
    ]);
  });

  test("points at the running Node, and at the pinned toolchain when rustc cannot run", () => {
    expect(
      failure(
        windowsHost({
          commandAvailable: (command) => command !== "node",
          rustHost: undefined,
        }),
      ),
    ).toEqual([
      "Windows desktop prerequisites are incomplete: command:node, rust-host:unavailable",
      "Windows setup:",
      "  Add the folder of the Node that runs this doctor to PATH: C:\\Program Files\\nodejs",
      "  `rustc -vV` failed in this checkout: run `rustup self update` and `rustup toolchain install` in this checkout for its pinned Rust.",
      LAST_STEP,
    ]);
  });

  test("tells another host or a Node that is not x64 only that it cannot build", () => {
    expect(
      failure(
        assessWindowsDesktopHost({
          platform: "darwin",
          architecture: "arm64",
          tauriConfig: undefined,
          commandAvailable: () => false,
          rustHost: "aarch64-apple-darwin",
        }),
      ).slice(1),
    ).toEqual([
      "Windows setup:",
      "  The Windows desktop app builds only on Windows x86_64; see Platforms in CONTRIBUTING.md for this host.",
    ]);
    for (const architecture of ["arm64", "ia32"]) {
      expect(failure(windowsHost({ architecture }))).toEqual([
        `Windows desktop prerequisites are incomplete: architecture:${architecture}`,
        "Windows setup:",
        `  The installer and its Hmux programs are x86_64 only: run the doctor with an x64 Node on Windows x86_64 (this Node is ${architecture}).`,
      ]);
    }
  });

  test("advertises native local Hmux only with the matching adapter commands", () => {
    const backend = read("src-tauri/src/windows.rs");

    expect(backend).toContain('"windows.desktop-native-v1"');
    expect(backend).toContain('"git.local-v1"');
    expect(backend).toContain('"git.remote-checkout-helper-v1"');
    expect(backend).toContain('"ssh.utility-v1"');
    expect(backend).toContain('"hmux.terminal-state-binary-v1"');
    expect(backend).toContain('"hmux.standalone-terminal-surface-v1"');
    expect(backend).not.toContain('"hmux.standalone-controller-canary-v1"');
    expect(backend).toContain('"hmux.managed-create-advance-v1"');
    expect(backend).toContain('"hmux.managed-shell-v1"');
    expect(backend).toContain('"hmux.managed-stop-v1"');
    expect(backend).toContain('"hmux.initial-agent-prompt-v1"');
    expect(backend).toContain("hmux_managed_create_advance_v1");
    expect(backend).toContain("hmux_initial_agent_prompt");
    expect(backend).toContain("hmux_structured_terminal_attach");
    expect(backend).toContain("prepare_remote_git_checkout_helper");
    expect(backend).not.toContain("dure-backend-windows-preview");
  });

  // A command only one shell registers fails in the other when a person uses
  // it: Save on a conversation's file did on Windows (#3965).
  test("offers the same attachment commands and startup check as the other desktops", () => {
    const attachmentUses = (shell) =>
      [...new Set(read(shell).match(/\bdropped_files::\w+/g))].sort();

    expect(attachmentUses("src-tauri/src/windows.rs")).toEqual(
      attachmentUses("src-tauri/src/lib.rs"),
    );
  });

  test("registers the same desktop notification commands as the other desktops", () => {
    const notificationUses = (shell) =>
      [
        ...new Set(
          read(shell).match(
            /\b(?:desktop_notification|notification_withdrawal)::notification_\w+/g,
          ),
        ),
      ].sort();

    expect(notificationUses("src-tauri/src/windows.rs")).toEqual(
      notificationUses("src-tauri/src/lib.rs"),
    );
  });

  // Nothing else runs these tests on Windows, so the step names no test: a
  // filter would leave the others out unseen, as it once did (#4365).
  test("tests the whole Windows Host, a terminal that runs ssh.exe included", () => {
    const { steps } = YAML.parse(read(".github/workflows/windows-desktop-build.yml")).jobs.build;
    const step = steps.find(
      ({ name }) => name === "Test the Hmux runtime on Windows",
    );
    const target = "hmux/crates/hmux-runtime/tests/windows_native_runtime";
    const sshTest = `${target}/session_files.rs`;

    expect(step.run).toMatch(
      /--bin hmux-runtime --test windows_native_runtime -- --test-threads=1$/,
    );
    expect(step.if).toBe("${{ inputs.native-tests }}");
    expect(step["timeout-minutes"]).toBe(15);
    expect(read(`${target}.rs`)).toMatch(/^mod session_files;$/m);
    expect(read(sshTest)).toMatch(/^#\[test\]$/m);
  });

  // `pnpm app:windows:verify` runs these on a Windows machine, and no check
  // did: both went red unseen (#3951). The nightly job runs the same two, after
  // everything that proves the installer.
  test("tests and lints the Windows program with the commands of the verify script", () => {
    const { steps } = YAML.parse(read(".github/workflows/windows-desktop-build.yml")).jobs.build;
    const names = steps.map((step) => step.name);
    const verifyCommands = packageJson.scripts["app:windows:verify"].split(" && ");
    const commands = [
      [
        "Test the desktop app's Windows program",
        "cargo test --locked --manifest-path src-tauri/Cargo.toml --bin dure",
      ],
      [
        "Lint the desktop app's Windows program",
        "cargo clippy --locked --manifest-path src-tauri/Cargo.toml --bin dure -- -D warnings",
      ],
    ];

    // Every night, and not for a dispatched build of an older commit.
    const nightly = YAML.parse(read(".github/workflows/windows-desktop.yml")).jobs.installer;
    expect(nightly.with["native-tests"]).toBe("${{ inputs.ref == '' }}");
    expect(names.slice(-2)).toEqual(commands.map(([name]) => name));
    for (const [name, command] of commands) {
      const step = steps.find((step) => step.name === name);
      expect(step.run).toBe(command);
      // The whole command, so an argument added to one side shows.
      expect(verifyCommands).toContain(command);
      // A step that hangs ends long before the job's own limit.
      expect(step["timeout-minutes"]).toBeLessThanOrEqual(30);
      // A failed step before it must not hide what this one finds.
      expect(step.if).toBe("${{ !cancelled() && inputs.native-tests }}");
    }
  });

  test("builds and smoke-tests a Windows x64 installer in Actions", () => {
    const workflow = YAML.parse(read(".github/workflows/windows-desktop.yml"));

    expect(workflow.on.workflow_dispatch).toBeDefined();
    expect(workflow.on.pull_request.paths).toContain("src-tauri/**");
    expect(workflow.jobs.supply["runs-on"]).toBe("macos-15");
    expect(
      workflow.jobs.supply.steps.some((step) =>
        step.run?.includes("--component llvm-tools-preview"),
      ),
    ).toBe(true);
    expect(workflow.jobs.installer).toMatchObject({
      needs: "supply",
      uses: "./.github/workflows/windows-desktop-build.yml",
      with: { ref: "${{ needs.supply.outputs.sha }}" },
    });

    const { build, smoke, update } = YAML.parse(
      read(".github/workflows/windows-desktop-build.yml"),
    ).jobs;
    expect(build["runs-on"]).toBe("windows-2025");
    expect(
      build.steps.some((step) => step.run === "corepack pnpm app:windows:build"),
    ).toBe(true);
    const upload = build.steps.find((step) =>
      step.uses?.startsWith("actions/upload-artifact@"),
    );
    expect(upload.with.name).toMatch(/^windows-x64-installer-/);

    // The installer it uploads is installed and used on a machine of its own,
    // also when one of the build job's tests failed.
    expect(build.outputs.installer).toBe(`\${{ steps.${upload.id}.outcome }}`);
    for (const [job, script] of [
      [smoke, "scripts/qa/windows-desktop-smoke.mjs"],
      [update, "scripts/qa/windows-update-smoke.mjs"],
    ]) {
      expect(job.needs).toBe("build");
      expect(job.if).toBe(
        "${{ !cancelled() && needs.build.outputs.installer == 'success' }}",
      );
      expect(job["runs-on"]).toBe("windows-2025");
      expect(job.steps.map((step) => step.with?.name)).toContain(
        upload.with.name,
      );
      expect(job.steps.at(-1).run).toContain(`node ${script} `);
      expect(fs.existsSync(path.join(repositoryRoot, script))).toBe(true);
    }
  });
});
