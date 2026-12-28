#![cfg(windows)]
//! An agent started with `managed-launch`, as it finds itself on Windows.

use std::process::Command;

use dure_provider_adapter::managed_environment::{WindowsLaunch, windows_managed_launch_prefix};

const AGENT: &str = "the_agent_says_what_it_got";
const ASKED: &str = "DURE_TEST_MANAGED_LAUNCH";
const HARD_ARGUMENTS: [&str; 5] = [
    "a & whoami",
    "%PATH%",
    "say \"hi\" ^ | more",
    r"ends with \",
    "ü 漢",
];

/// Not a test of its own: the program the test below starts.
#[test]
fn the_agent_says_what_it_got() {
    if std::env::var_os(ASKED).is_none() {
        return;
    }
    let path = std::env::var("PATH").unwrap();
    println!();
    println!("channel={}", std::env::var("DURE_APP_CHANNEL").unwrap());
    println!("first={}", path.split(';').next().unwrap());
    println!("further={}", path.split(';').count() > 1);
    println!("hmux={:?}", std::env::var_os("HMUX_RUNTIME"));
    for argument in std::env::args().skip(4) {
        println!("argument={argument}");
    }
    std::process::exit(7);
}

#[test]
fn an_agent_gets_its_arguments_unchanged_and_its_exit_code_is_the_launchers() {
    let commands = r"C:\Users\a person\bin";
    let launcher = env!("CARGO_BIN_EXE_dure-control-plane");
    let command = windows_managed_launch_prefix(launcher, "stable", Some(commands));
    let output = Command::new(&command[0])
        .args(&command[1..])
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", AGENT, "--nocapture"])
        .args(HARD_ARGUMENTS)
        .env(ASKED, "1")
        .env("DURE_APP_CHANNEL", "another")
        .env("HMUX_RUNTIME", "another")
        .output()
        .unwrap();
    let said = String::from_utf8(output.stdout).unwrap();
    assert_eq!(output.status.code(), Some(7), "{said}");
    let mut expected = vec![
        "channel=stable".to_owned(),
        format!("first={commands}"),
        "further=true".into(),
        "hmux=None".into(),
    ];
    expected.extend(HARD_ARGUMENTS.map(|argument| format!("argument={argument}")));
    let said: Vec<_> = said.lines().filter(|line| line.contains('=')).collect();
    assert_eq!(said, expected);
}

/// What npm installs for most agents: a file that Node runs.
#[test]
fn an_agent_that_is_a_script_gets_its_arguments_unchanged_too() {
    let folder = tempfile::tempdir().unwrap();
    let script = folder.path().join("the agent.js");
    let says = "for (const one of process.argv.slice(2)) console.log(one); process.exit(7)";
    std::fs::write(&script, says).unwrap();
    let launcher = env!("CARGO_BIN_EXE_dure-control-plane");
    let command = windows_managed_launch_prefix(launcher, "stable", None);
    let output = Command::new(&command[0])
        .args(&command[1..])
        .arg(&script)
        .args(HARD_ARGUMENTS)
        .output()
        .unwrap();
    let said = String::from_utf8(output.stdout).unwrap();
    assert_eq!(output.status.code(), Some(7), "{said}");
    assert_eq!(said.lines().collect::<Vec<_>>(), HARD_ARGUMENTS);
}

#[test]
fn an_agent_starts_only_after_its_setup_command_succeeded() {
    let folder = tempfile::Builder::new()
        .prefix("two words")
        .tempdir()
        .unwrap();
    let script = folder.path().join("the agent.js");
    std::fs::write(
        &script,
        "console.log('agent', require('fs').readFileSync('made', 'utf8'), process.env.OF_SETUP); process.exit(7)",
    )
    .unwrap();
    let launcher = env!("CARGO_BIN_EXE_dure-control-plane");
    let run = |setup: &str| {
        let command = WindowsLaunch {
            channel: "stable",
            command_directory: None,
            hook: None,
            setup: Some(setup),
            program: script.to_str().unwrap(),
            arguments: &[],
        }
        .to_command(launcher);
        let output = Command::new(&command[0])
            .args(&command[1..])
            .current_dir(folder.path())
            .output()
            .unwrap();
        let said = String::from_utf8(output.stdout).unwrap();
        (output.status.code(), said.replace("\r\n", "\n"))
    };
    let made = "export OF_SETUP=kept\nprintf '%s' \"a \\\\ b\" > made\necho 'setup \"done\"'";
    assert_eq!(
        run(made),
        (Some(7), "setup \"done\"\nagent a \\ b undefined\n".into())
    );
    assert_eq!(run("echo no; exit 23"), (Some(23), "no\n".into()));
}

#[test]
fn an_agent_that_is_not_there_is_named() {
    let launcher = env!("CARGO_BIN_EXE_dure-control-plane");
    let missing = r"C:\no such\claude.exe";
    let output = Command::new(launcher)
        .args(["managed-launch", "stable", "--", missing])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let said = String::from_utf8(output.stderr).unwrap();
    assert!(
        said.contains("the agent did not start") && said.contains(missing),
        "{said}"
    );
}

#[test]
fn the_launcher_installs_only_its_own_hooks_and_keeps_the_providers_arguments() {
    use std::os::windows::process::CommandExt;
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().join("agent & hooks");
    dure_private_files::create_private_directory(&root).unwrap();
    let agent = root.join("agent.js");
    std::fs::write(&agent, r#"
      const {DURE_GEMINI_HOOK_PATH, DURE_QWEN_HOOK_PATH, DURE_CURSOR_HOOK_V2_PATH} = process.env;
      console.log(JSON.stringify([process.argv.slice(2), DURE_GEMINI_HOOK_PATH, DURE_QWEN_HOOK_PATH, DURE_CURSOR_HOOK_V2_PATH]));
    "#).unwrap();
    let run = |hook: Option<&str>| {
        let launcher = env!("CARGO_BIN_EXE_dure-control-plane");
        let args = HARD_ARGUMENTS.map(String::from);
        let command = WindowsLaunch {
            channel: "stable",
            command_directory: None,
            setup: None,
            hook,
            program: agent.to_str().unwrap(),
            arguments: &args,
        }
        .to_command(launcher);
        let output = Command::new(launcher)
            .args(&command[1..])
            .current_dir(&root)
            .env("GEMINI_CLI_HOME", &root)
            .env("QWEN_HOME", &root)
            .env("DURE_GEMINI_HOOK_PATH", "outer")
            .env("DURE_QWEN_HOOK_PATH", "outer")
            .env("DURE_CURSOR_HOOK_V2_PATH", "outer")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let said: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        (said, String::from_utf8(output.stderr).unwrap())
    };
    let plain = serde_json::json!([HARD_ARGUMENTS, null, null, null]);
    assert_eq!(run(None).0, plain);
    for (provider, profile, event, key, index) in [
        ("pi", "", "", "", 0),
        (
            "gemini",
            ".gemini",
            "BeforeAgent",
            "DURE_GEMINI_HOOK_PATH",
            1,
        ),
        ("qwen-code", "", "Stop", "DURE_QWEN_HOOK_PATH", 2),
    ] {
        let rendered = dure_app::managed_hook_integration_v1(
            provider,
            &root,
            &std::env::current_exe().unwrap(),
        )
        .unwrap()
        .unwrap();
        for file in &rendered.files {
            std::fs::write(root.join(file.name), &file.contents).unwrap();
        }
        let dure_app::ProviderRuntimeIntegrationV1::SettingsFile { path } = rendered.integration
        else {
            panic!()
        };
        let (said, error) = run(Some(&path));
        assert!(error.is_empty(), "{error}");
        if provider == "pi" {
            let mut args = vec!["--extension".to_owned(), path.clone()];
            args.extend(HARD_ARGUMENTS.map(String::from));
            assert_eq!(said, serde_json::json!([args, null, null, null]));
            std::fs::remove_file(&path).unwrap();
            assert_eq!(run(Some(&path)).0, plain);
            continue;
        }
        let reporter = path.replace("-extension.mjs", "-hook.mjs");
        let mut expected = plain.clone();
        expected[index] = serde_json::json!(reporter);
        assert_eq!(said, expected);

        let file = root
            .join(profile)
            .join("extensions/dure-lifecycle-windows-v1/hooks/hooks.json");
        let settings: serde_json::Value =
            serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
        let command = settings["hooks"][event][0]["hooks"][0]["command"]
            .as_str()
            .unwrap();
        std::fs::write(&reporter, "process.stdout.write('selected')").unwrap();
        for active in [false, true] {
            let mut cmd = Command::new("cmd.exe");
            cmd.args(["/d", "/s", "/c"]).raw_arg(command);
            let mut ps = Command::new("powershell.exe");
            ps.args(["-NoProfile", "-NonInteractive", "-Command"])
                .arg(format!(
                    "{command}; if ($LASTEXITCODE -ne 0) {{ exit $LASTEXITCODE }}"
                ));
            for shell in [&mut cmd, &mut ps] {
                shell.env_remove(key);
                if active {
                    shell.env(key, &reporter);
                }
                let output = shell.output().unwrap();
                assert!(output.status.success(), "{output:?}");
                assert_eq!(
                    output.stdout,
                    if active { "selected" } else { "{}" }.as_bytes()
                );
            }
        }
        std::fs::write(
            &path,
            "console.error('fixture installer failed'); process.exit(12)",
        )
        .unwrap();
        let (said, error) = run(Some(&path));
        assert_eq!(said, plain);
        assert!(error.contains("fixture installer failed"), "{error}");
    }
}
