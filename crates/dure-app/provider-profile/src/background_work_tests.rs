use super::*;
use serde_json::json;
use std::fs;
use tempfile::TempDir;

const T0: u64 = 1_793_600_000_000; // 2026-11-02T06:13:20Z

fn iso(ms: u64) -> String {
    // Days-from-civil inverse, enough for fixtures.
    let secs = ms / 1000;
    let millis = ms % 1000;
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{millis:03}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

struct Session {
    _dir: TempDir,
    file: PathBuf,
    lines: Vec<String>,
}

impl Session {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let file = dir.path().join("conv-1.jsonl");
        Self {
            _dir: dir,
            file,
            lines: Vec::new(),
        }
    }
    fn side(&self) -> PathBuf {
        self.file.with_extension("")
    }
    fn push(&mut self, value: serde_json::Value) -> &mut Self {
        self.lines.push(value.to_string());
        self
    }
    fn tool_use(&mut self, at: u64, id: &str, name: &str, input: serde_json::Value) -> &mut Self {
        self.push(json!({"type":"assistant","timestamp":iso(at),"message":{"id":format!("m-{id}"),"role":"assistant","content":[{"type":"tool_use","id":id,"name":name,"input":input}]}}))
    }
    fn tool_result(&mut self, at: u64, id: &str, result: serde_json::Value) -> &mut Self {
        self.push(json!({"type":"user","timestamp":iso(at),"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":id,"content":"ok"}]},"toolUseResult":result}))
    }
    fn notification(
        &mut self,
        at: u64,
        task_id: &str,
        tool_use_id: &str,
        status: &str,
    ) -> &mut Self {
        let content = format!(
            "<task-notification>\n<task-id>{task_id}</task-id>\n<tool-use-id>{tool_use_id}</tool-use-id>\n<status>{status}</status>\n</task-notification>"
        );
        self.push(json!({"type":"queue-operation","operation":"enqueue","timestamp":iso(at),"content":content}))
    }
    fn write(&self) {
        fs::write(&self.file, self.lines.join("\n") + "\n").unwrap();
    }
    fn write_side(&self, relative: &str, content: &str) {
        let path = self.side().join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    fn read(&self, since: Option<u64>, now: u64) -> BackgroundWorkList {
        self.write();
        read_claude_background_work_at(&self.file, since, now, &Limits::default())
    }
}

fn shell(session: &mut Session, at: u64, id: &str, task: &str, description: &str) {
    session
        .tool_use(
            at,
            id,
            "Bash",
            json!({"command":"sleep 100","description":description,"run_in_background":true}),
        )
        .tool_result(
            at + 10,
            id,
            json!({"backgroundTaskId":task,"stdout":"","stderr":"","interrupted":false}),
        );
}

#[test]
fn a_background_shell_runs_until_its_notification() {
    let mut s = Session::new();
    shell(&mut s, T0, "tu-1", "b1", "Watch the release chain");
    let running = s.read(None, T0 + 60_000);
    assert_eq!(
        running.counts,
        BackgroundWorkCounts {
            shells: 1,
            ..Default::default()
        }
    );
    assert_eq!(running.items.len(), 1);
    let item = &running.items[0];
    assert_eq!(item.kind, BackgroundWorkKind::Shell);
    assert_eq!(item.id, "b1");
    assert_eq!(item.label.as_deref(), Some("Watch the release chain"));
    assert_eq!(item.started_unix_ms, T0);
    assert_eq!(item.steps, None);
    assert_eq!(item.tokens, None);

    s.notification(T0 + 90_000, "b1", "tu-1", "completed");
    assert!(s.read(None, T0 + 100_000).items.is_empty());
}

#[test]
fn a_foreground_command_is_not_background_work() {
    let mut s = Session::new();
    s.tool_use(
        T0,
        "tu-1",
        "Bash",
        json!({"command":"ls","description":"List files"}),
    );
    assert!(s.read(None, T0 + 1_000).items.is_empty());
}

#[test]
fn a_monitor_ends_at_its_timeout_unless_persistent() {
    let mut s = Session::new();
    s.tool_use(
        T0,
        "tu-m",
        "Monitor",
        json!({"command":"tail -f x","description":"CI result","timeout_ms":600_000}),
    )
    .tool_result(
        T0 + 5,
        "tu-m",
        json!({"taskId":"m1","timeoutMs":600_000,"persistent":false}),
    )
    .tool_use(
        T0,
        "tu-p",
        "Monitor",
        json!({"command":"tail -f y","description":"Release log","persistent":true}),
    )
    .tool_result(
        T0 + 5,
        "tu-p",
        json!({"taskId":"m2","timeoutMs":600_000,"persistent":true}),
    );
    let before = s.read(None, T0 + 599_000);
    assert_eq!(before.counts.monitors, 2);
    let after = s.read(None, T0 + 601_000);
    assert_eq!(after.counts.monitors, 1);
    assert_eq!(after.items[0].id, "m2");
    assert_eq!(after.items[0].kind, BackgroundWorkKind::Monitor);
}

#[test]
fn an_async_subagent_reports_tokens_and_ends_when_meta_says_finished() {
    let mut s = Session::new();
    s.tool_use(
        T0,
        "tu-a",
        "Agent",
        json!({"description":"Review the diff","prompt":"secret prompt","run_in_background":true}),
    )
    .tool_result(
        T0 + 5,
        "tu-a",
        json!({"isAsync":true,"status":"async_launched","agentId":"a1"}),
    );
    // The same message is recorded once per content block; its usage counts once.
    let agent = [
        json!({"type":"assistant","message":{"id":"x1","usage":{"output_tokens":1200}}}),
        json!({"type":"assistant","message":{"id":"x1","usage":{"output_tokens":1200}}}),
        json!({"type":"assistant","message":{"id":"x2","usage":{"output_tokens":300}}}),
        json!({"type":"user","message":{"content":"tool output"}}),
    ]
    .iter()
    .map(|v| v.to_string())
    .collect::<Vec<_>>()
    .join("\n");
    s.write_side("subagents/agent-a1.jsonl", &agent);
    s.write_side(
        "subagents/agent-a1.meta.json",
        r#"{"description":"Review the diff","toolUseId":"tu-a"}"#,
    );
    let running = s.read(None, T0 + 60_000);
    assert_eq!(running.counts.subagents, 1);
    let item = &running.items[0];
    assert_eq!(
        (item.kind, item.id.as_str()),
        (BackgroundWorkKind::Subagent, "a1")
    );
    assert_eq!(item.tokens, Some(1500));
    assert_eq!(item.label.as_deref(), Some("Review the diff"));

    s.write_side(
        "subagents/agent-a1.meta.json",
        r#"{"description":"Review the diff","toolUseId":"tu-a","finished":true}"#,
    );
    assert!(s.read(None, T0 + 61_000).items.is_empty());
}

#[test]
fn a_foreground_subagent_runs_until_its_result() {
    let mut s = Session::new();
    s.tool_use(
        T0,
        "tu-f",
        "Agent",
        json!({"description":"Map the code","prompt":"p"}),
    );
    let running = s.read(None, T0 + 1_000);
    assert_eq!(running.counts.subagents, 1);
    assert_eq!(running.items[0].id, "tu-f");
    s.tool_result(
        T0 + 2_000,
        "tu-f",
        json!({"status":"completed","agentId":"a9"}),
    );
    assert!(s.read(None, T0 + 3_000).items.is_empty());
}

#[test]
fn a_workflow_counts_journal_steps_and_ends_when_its_record_exists() {
    let mut s = Session::new();
    s.tool_use(T0, "tu-w", "Workflow", json!({"script":"export const meta = {}"}))
        .tool_result(T0 + 5, "tu-w", json!({"status":"async_launched","taskId":"w1","runId":"wf_abc-123","workflowName":"typing-accuracy-first"}));
    let journal = [
        json!({"type":"launched"}),
        json!({"type":"started","agentId":"g1"}),
        json!({"type":"started","agentId":"g2"}),
        json!({"type":"started","agentId":"g3"}),
        json!({"type":"result","agentId":"g1"}),
        json!({"type":"failed","agentId":"g2"}),
    ]
    .iter()
    .map(|v| v.to_string())
    .collect::<Vec<_>>()
    .join("\n");
    s.write_side("subagents/workflows/wf_abc-123/journal.jsonl", &journal);
    s.write_side(
        "subagents/workflows/wf_abc-123/agent-g1.jsonl",
        &json!({"type":"assistant","message":{"id":"y1","usage":{"output_tokens":700}}})
            .to_string(),
    );
    s.write_side(
        "subagents/workflows/wf_abc-123/agent-g3.jsonl",
        &json!({"type":"assistant","message":{"id":"y2","usage":{"output_tokens":50}}}).to_string(),
    );
    let running = s.read(None, T0 + 60_000);
    assert_eq!(running.counts.workflows, 1);
    let item = &running.items[0];
    assert_eq!(
        (item.kind, item.id.as_str()),
        (BackgroundWorkKind::Workflow, "wf_abc-123")
    );
    assert_eq!(item.label.as_deref(), Some("typing-accuracy-first"));
    assert_eq!(item.steps, Some(BackgroundWorkSteps { done: 2, total: 3 }));
    assert_eq!(item.tokens, Some(750));

    s.write_side("workflows/wf_abc-123.json", r#"{"status":"completed"}"#);
    assert!(s.read(None, T0 + 61_000).items.is_empty());
}

#[test]
fn a_workflow_notification_by_task_id_ends_it() {
    let mut s = Session::new();
    s.tool_use(T0, "tu-w", "Workflow", json!({"script":"x"}))
        .tool_result(T0 + 5, "tu-w", json!({"status":"async_launched","taskId":"w1","runId":"wf_abc-123","workflowName":"x"}))
        .push(json!({"type":"user","timestamp":iso(T0 + 9_000),"message":{"role":"user","content":"<task-notification>\n<task-id>w1</task-id>\n<status>killed</status>\n</task-notification>"}}));
    assert!(s.read(None, T0 + 10_000).items.is_empty());
}

#[test]
fn cut_off_workflows_lists_running_resumed_stopped_and_unhandled_failed_runs() {
    let mut s = Session::new();
    let launch =
        |s: &mut Session, at: u64, call: &str, task: &str, run: &str, name: Option<&str>| {
            let mut result = json!({"status": "async_launched", "taskId": task, "runId": run});
            if let Some(name) = name {
                result["workflowName"] = json!(name);
            }
            s.tool_use(at, call, "Workflow", json!({"script": "x"}))
                .tool_result(at + 5, call, result);
        };
    let notify = |s: &mut Session, at: u64, task: &str, status: &str| {
        s.push(json!({
            "type": "user",
            "timestamp": iso(at),
            "message": {
                "role": "user",
                "content": format!("<task-notification>\n<task-id>{task}</task-id>\n<status>{status}</status>\n</task-notification>")
            }
        }));
    };

    // Earlier completed and handled-failed workflows must not be reported.
    launch(&mut s, T0, "tu-done", "t-done", "wf_done", Some("done-run"));
    notify(&mut s, T0 + 1_000, "t-done", "completed");
    launch(
        &mut s,
        T0 + 2_000,
        "tu-old-fail",
        "t-old-fail",
        "wf_old-fail",
        Some("old-fail"),
    );
    notify(&mut s, T0 + 3_000, "t-old-fail", "failed");
    // A turn that finished cleanly after the earlier failure.
    s.push(json!({
        "type": "assistant",
        "timestamp": iso(T0 + 4_000),
        "message": { "stop_reason": "end_turn", "content": [{"type": "text", "text": "Handled"}] }
    }));

    // Explicitly TaskStopped before the outage: not cut off.
    launch(
        &mut s,
        T0 + 5_000,
        "tu-task-stop",
        "t-task-stop",
        "wf_task-stop",
        Some("manual-stop"),
    );
    s.tool_use(
        T0 + 6_000,
        "tu-stop-call",
        "TaskStop",
        json!({"task_id": "t-task-stop"}),
    );

    // Completed via its side file: not cut off.
    launch(
        &mut s,
        T0 + 7_000,
        "tu-side-done",
        "t-side-done",
        "wf_side-done",
        Some("side-done"),
    );
    s.write_side("workflows/wf_side-done.json", r#"{"status":"completed"}"#);

    // Unsafe ID is skipped.
    launch(
        &mut s,
        T0 + 8_000,
        "tu-unsafe",
        "t-unsafe",
        "../wf_bad",
        Some("bad"),
    );

    // 1) Failed after the last finished turn (e.g. auth error killed subagents).
    launch(
        &mut s,
        T0 + 10_000,
        "tu-auth-fail",
        "t-auth-fail",
        "wf_auth-fail",
        Some("review-all"),
    );
    notify(&mut s, T0 + 15_000, "t-auth-fail", "failed");

    // 2) Marked stopped on resume at/after cut_off_from ("didn't finish before the previous session ended").
    launch(
        &mut s,
        T0 + 11_000,
        "tu-resumed",
        "t-resumed",
        "wf_resumed-stop",
        Some("audit-batch"),
    );
    notify(&mut s, T0 + 21_000, "t-resumed", "stopped");

    // 3) Still running without any end notification yet (and no name).
    launch(
        &mut s,
        T0 + 12_000,
        "tu-still",
        "t-still",
        "wf_still-running",
        None,
    );

    // 4) Started in the new session after started_unix_ms: must not be reported.
    launch(
        &mut s,
        T0 + 25_000,
        "tu-new",
        "t-new",
        "wf_new-session",
        Some("fresh"),
    );

    s.write();
    let cut_off =
        read_claude_cut_off_workflows_at(&s.file, T0 + 20_000, T0 + 22_000, &Limits::default());
    assert_eq!(
        cut_off,
        vec![
            CutOffWorkflow {
                id: "wf_still-running".into(),
                label: None,
            },
            CutOffWorkflow {
                id: "wf_resumed-stop".into(),
                label: Some("audit-batch".into()),
            },
            CutOffWorkflow {
                id: "wf_auth-fail".into(),
                label: Some("review-all".into()),
            },
        ]
    );
}

#[test]
fn task_stop_ends_an_item() {
    let mut s = Session::new();
    shell(&mut s, T0, "tu-1", "b1", "Long build");
    s.tool_use(T0 + 5_000, "tu-stop", "TaskStop", json!({"task_id":"b1"}));
    assert!(s.read(None, T0 + 6_000).items.is_empty());
}

#[test]
fn items_started_before_since_are_dropped() {
    let mut s = Session::new();
    shell(&mut s, T0, "tu-old", "b-old", "From the crashed process");
    shell(&mut s, T0 + 50_000, "tu-new", "b-new", "From this process");
    let list = s.read(Some(T0 + 10_000), T0 + 60_000);
    assert_eq!(list.counts.shells, 1);
    assert_eq!(list.items[0].id, "b-new");
}

#[test]
fn an_item_without_the_expected_fields_is_left_out() {
    let mut s = Session::new();
    // No toolUseResult with a task id: the format moved; never show it as running.
    s.tool_use(T0, "tu-1", "Bash", json!({"command":"sleep 1","description":"x","run_in_background":true}))
        .push(json!({"type":"user","timestamp":iso(T0 + 5),"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"tu-1","content":"ok"}]}}))
        // An unparseable timestamp leaves its item out too.
        .push(json!({"type":"assistant","timestamp":"yesterday","message":{"id":"m","content":[{"type":"tool_use","id":"tu-2","name":"Agent","input":{"description":"d"}}]}}));
    let list = s.read(None, T0 + 1_000);
    assert!(list.items.is_empty(), "{list:?}");
    assert_eq!(list.counts, BackgroundWorkCounts::default());
}

#[test]
fn a_truncated_last_line_and_a_large_file_stay_bounded() {
    let mut s = Session::new();
    shell(&mut s, T0, "tu-early", "b-early", "Outside the window");
    for i in 0..200 {
        s.push(json!({"type":"assistant","timestamp":iso(T0 + 100 + i),"message":{"id":format!("f{i}"),"content":[{"type":"text","text":"padding ".repeat(20)}]}}));
    }
    shell(&mut s, T0 + 1_000, "tu-late", "b-late", "Inside the window");
    s.write();
    // A record cut mid-write at the end.
    let mut bytes = fs::read(&s.file).unwrap();
    bytes.extend_from_slice(br#"{"type":"assistant","timestamp":"2026-11-02T08:53:"#);
    fs::write(&s.file, bytes).unwrap();
    let limits = Limits {
        main_bytes: 8 * 1024,
        ..Limits::default()
    };
    let list = read_claude_background_work_at(&s.file, None, T0 + 2_000, &limits);
    assert_eq!(
        list.items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
        ["b-late"]
    );
}

#[test]
fn labels_never_include_the_command() {
    let mut s = Session::new();
    s.tool_use(T0, "tu-1", "Bash", json!({"command":"curl -H 'Authorization: Bearer SECRET' https://x","run_in_background":true}))
        .tool_result(T0 + 5, "tu-1", json!({"backgroundTaskId":"b1"}));
    shell(&mut s, T0 + 10, "tu-2", "b2", "Fetch\u{7} status\n");
    let list = s.read(None, T0 + 1_000);
    assert_eq!(list.items.len(), 2);
    let text = serde_json::to_string(&list).unwrap();
    assert!(!text.contains("SECRET"), "{text}");
    assert!(!text.contains("curl"), "{text}");
    let by_id = |id: &str| {
        list.items
            .iter()
            .find(|i| i.id == id)
            .unwrap()
            .label
            .clone()
    };
    assert_eq!(by_id("b1"), None);
    assert_eq!(by_id("b2").as_deref(), Some("Fetch status"));
}

#[test]
fn a_long_label_is_cut_on_a_character_boundary() {
    let mut s = Session::new();
    shell(&mut s, T0, "tu-1", "b1", &"가".repeat(200));
    let label = s.read(None, T0 + 1_000).items[0].label.clone().unwrap();
    assert_eq!(label.chars().count(), MAX_BACKGROUND_WORK_LABEL_CHARS);
}

#[test]
fn more_than_64_items_keep_exact_counts_and_set_truncated() {
    let mut s = Session::new();
    for i in 0..70u64 {
        shell(
            &mut s,
            T0 + i * 100,
            &format!("tu-{i}"),
            &format!("b{i}"),
            "work",
        );
    }
    let list = s.read(None, T0 + 100_000);
    assert_eq!(list.counts.shells, 70);
    assert_eq!(list.items.len(), MAX_BACKGROUND_WORK_ITEMS);
    assert!(list.truncated);
    assert_eq!(list.items[0].id, "b69", "newest first");
}

#[test]
fn a_missing_file_reads_as_nothing_running() {
    let dir = TempDir::new().unwrap();
    let list = read_claude_background_work(&dir.path().join("absent.jsonl"), None);
    assert_eq!(list, BackgroundWorkList::default());
}

#[test]
fn iso_timestamps_parse_to_unix_millis() {
    assert_eq!(parse_unix_ms(&iso(T0)), Some(T0));
    assert_eq!(
        parse_unix_ms("2026-10-18T07:10:18.568Z"),
        Some(1_792_307_418_568)
    );
    assert_eq!(
        parse_unix_ms("2026-10-18T07:10:18Z"),
        Some(1_792_307_418_000)
    );
    assert_eq!(parse_unix_ms("yesterday"), None);
}

#[test]
fn a_monitor_event_leaves_it_running() {
    let mut s = Session::new();
    s.tool_use(
        T0,
        "tu-m",
        "Monitor",
        json!({"command":"tail -f x","description":"CI result","timeout_ms":1_800_000}),
    )
    .tool_result(
        T0 + 5,
        "tu-m",
        json!({"taskId":"m1","timeoutMs":1_800_000,"persistent":false}),
    );
    // Each event of a running monitor arrives as a notification without a status.
    let event = "<task-notification>\n<task-id>m1</task-id>\n<summary>Monitor event</summary>\n<event>build 3 green</event>\n</task-notification>";
    s.push(json!({"type":"queue-operation","operation":"enqueue","timestamp":iso(T0 + 210_000),"content":event}));
    let list = s.read(None, T0 + 220_000);
    assert_eq!(list.counts.monitors, 1, "{list:?}");
}

#[test]
fn a_recovery_record_ends_every_task_it_lists() {
    let mut s = Session::new();
    for task in ["b1", "b2", "b3"] {
        shell(&mut s, T0, &format!("tu-{task}"), task, "Long build");
    }
    let recovery = "<task-notification>\n<task-id>b1</task-id>\n<task-id>b2</task-id>\n<task-id>b3</task-id>\n<status>stopped</status>\n<summary>3 background shell command tasks didn't finish before the previous session ended</summary>\n</task-notification>";
    s.push(json!({"type":"queue-operation","operation":"enqueue","timestamp":iso(T0 + 9_000),"content":recovery}));
    assert!(s.read(None, T0 + 10_000).items.is_empty());
}

#[test]
fn a_large_agent_transcript_counts_every_token_across_reads() {
    let mut s = Session::new();
    s.tool_use(
        T0,
        "tu-a",
        "Agent",
        json!({"description":"Long review","run_in_background":true}),
    )
    .tool_result(
        T0 + 5,
        "tu-a",
        json!({"isAsync":true,"status":"async_launched","agentId":"big"}),
    );
    let agent: Vec<String> = (0..50)
        .map(|i| {
            json!({"type":"assistant","message":{"id":format!("x{i}"),"usage":{"output_tokens":100},
                "content":[{"type":"text","text":"padding ".repeat(30)}]}})
            .to_string()
        })
        .collect();
    s.write_side("subagents/agent-big.jsonl", &(agent.join("\n") + "\n"));
    s.write();
    let limits = Limits {
        agent_bytes: 2 * 1024,
        ..Limits::default()
    };
    let mut seen = Vec::new();
    for _ in 0..40 {
        let list = read_claude_background_work_at(&s.file, None, T0 + 1_000, &limits);
        seen.push(list.items[0].tokens);
        if list.items[0].tokens.is_some() {
            break;
        }
    }
    assert_eq!(seen.last().copied().flatten(), Some(5_000), "{seen:?}");
    assert!(
        seen[..seen.len() - 1].iter().all(Option::is_none),
        "a partial sum is never shown: {seen:?}"
    );
    // Later reads stay exact and only grow.
    let again = read_claude_background_work_at(&s.file, None, T0 + 2_000, &limits);
    assert_eq!(again.items[0].tokens, Some(5_000));
}

#[test]
fn a_workflow_with_more_agent_files_than_the_limit_reports_no_tokens() {
    let mut s = Session::new();
    s.tool_use(T0, "tu-w", "Workflow", json!({"script":"x"}))
        .tool_result(T0 + 5, "tu-w", json!({"status":"async_launched","taskId":"w1","runId":"wf_many","workflowName":"many"}));
    s.write_side(
        "subagents/workflows/wf_many/journal.jsonl",
        &json!({"type":"started","agentId":"g1"}).to_string(),
    );
    for i in 0..3 {
        s.write_side(
            &format!("subagents/workflows/wf_many/agent-g{i}.jsonl"),
            &json!({"type":"assistant","message":{"id":format!("y{i}"),"usage":{"output_tokens":10}}}).to_string(),
        );
    }
    s.write();
    let limits = Limits {
        workflow_agent_files: 2,
        ..Limits::default()
    };
    let list = read_claude_background_work_at(&s.file, None, T0 + 1_000, &limits);
    assert_eq!(
        list.items[0].steps,
        Some(BackgroundWorkSteps { done: 0, total: 1 })
    );
    assert_eq!(list.items[0].tokens, None);
}

#[test]
fn a_later_read_parses_only_what_was_appended() {
    let mut s = Session::new();
    shell(&mut s, T0, "tu-1", "b1", "First");
    assert_eq!(s.read(None, T0 + 1_000).counts.shells, 1);
    // Change a record before the point already read, keeping the file's
    // length: a reader that re-parses the file would now see a second shell.
    let mut text = fs::read_to_string(&s.file).unwrap();
    text = text.replacen("\"b1\"", "\"bX\"", 1);
    fs::write(&s.file, &text).unwrap();
    let mut file = fs::OpenOptions::new().append(true).open(&s.file).unwrap();
    use std::io::Write as _;
    for line in [
        json!({"type":"assistant","timestamp":iso(T0 + 2_000),"message":{"id":"m-2","content":[{"type":"tool_use","id":"tu-2","name":"Bash","input":{"description":"Second","run_in_background":true}}]}}),
        json!({"type":"user","timestamp":iso(T0 + 2_010),"message":{"content":[{"type":"tool_result","tool_use_id":"tu-2","content":"ok"}]},"toolUseResult":{"backgroundTaskId":"b2"}}),
    ] {
        writeln!(file, "{line}").unwrap();
    }
    let list = read_claude_background_work_at(&s.file, None, T0 + 3_000, &Limits::default());
    let ids: Vec<_> = list.items.iter().map(|item| item.id.as_str()).collect();
    assert_eq!(ids, ["b2", "b1"]);
}

#[test]
fn a_replaced_file_is_read_again() {
    let mut s = Session::new();
    shell(&mut s, T0, "tu-1", "b1", "First");
    shell(&mut s, T0 + 10, "tu-2", "b2", "Second");
    assert_eq!(s.read(None, T0 + 1_000).counts.shells, 2);
    let mut fresh = Session::new();
    fresh.file = s.file.clone();
    shell(&mut fresh, T0 + 20, "tu-3", "b3", "Third");
    let list = fresh.read(None, T0 + 2_000);
    assert_eq!(
        list.items
            .iter()
            .map(|item| item.id.as_str())
            .collect::<Vec<_>>(),
        ["b3"]
    );
}

fn cron(session: &mut Session, at: u64, id: &str, job: &str, schedule: &str, recurring: bool) {
    session
        .tool_use(
            at,
            id,
            "CronCreate",
            json!({"cron":schedule,"prompt":"Check the deploy secret-prompt","recurring":recurring}),
        )
        .tool_result(
            at + 10,
            id,
            // With a fraction of a millisecond, as Claude Code (2.1.346) writes it.
            json!({"id":job,"humanSchedule":schedule,"recurring":recurring,"durable":false,"nextFireAt":(at + 60_000) as f64 + 0.8066}),
        );
}

fn fire(session: &mut Session, at: u64, job: &str) {
    session.push(json!({"type":"system","subtype":"scheduled_task_fire","timestamp":iso(at),"content":"Running scheduled task","taskId":job,"cron":"7 * * * *","prompt":"Check the deploy secret-prompt"}));
}

fn scheduled(session: &Session, since: Option<u64>, now: u64) -> Vec<ScheduledPrompt> {
    session.write();
    read_claude_scheduled_prompts_at(&session.file, since, now, &Limits::default())
}

#[test]
fn a_session_cron_job_is_scheduled_until_it_is_deleted() {
    let mut s = Session::new();
    cron(&mut s, T0, "tu-cron", "e5a8992b", "7 * * * *", true);
    assert_eq!(
        scheduled(&s, None, T0 + 60_000),
        [ScheduledPrompt {
            id: "e5a8992b".into(),
            schedule: Some("7 * * * *".into()),
            recurring: true,
            created_unix_ms: T0,
        }]
    );
    // A scheduled prompt is not running work: the chat line stays empty.
    assert_eq!(s.read(None, T0 + 60_000), BackgroundWorkList::default());
    fire(&mut s, T0 + 120_000, "e5a8992b");
    assert_eq!(
        scheduled(&s, None, T0 + 130_000).len(),
        1,
        "recurring jobs survive firing"
    );
    s.tool_use(
        T0 + 200_000,
        "tu-delete",
        "CronDelete",
        json!({"id":"e5a8992b"}),
    );
    assert!(scheduled(&s, None, T0 + 210_000).is_empty());
}

#[test]
fn a_one_shot_cron_job_ends_when_it_fires() {
    let mut s = Session::new();
    cron(&mut s, T0, "tu-once", "d6a2387a", "7 12 26 10 *", false);
    cron(
        &mut s,
        T0 + 1_000,
        "tu-every",
        "6933d91e",
        "13 8-23 * * *",
        true,
    );
    let ids = |list: Vec<ScheduledPrompt>| list.into_iter().map(|p| p.id).collect::<Vec<_>>();
    assert_eq!(
        ids(scheduled(&s, None, T0 + 2_000)),
        ["6933d91e", "d6a2387a"]
    );
    fire(&mut s, T0 + 60_000, "d6a2387a");
    assert_eq!(ids(scheduled(&s, None, T0 + 61_000)), ["6933d91e"]);
}

/// A person's prompt, as a text block.
fn person(session: &mut Session, at: u64, text: &str) {
    session.push(json!({"type":"user","timestamp":iso(at),"message":{"role":"user","content":[{"type":"text","text":text}]}}));
}

/// A user record of `content` with the given fields: what Claude writes for
/// a fired job (a meta prompt), a hook, a compaction or a task notification.
fn record(session: &mut Session, at: u64, content: serde_json::Value, fields: serde_json::Value) {
    let mut value =
        json!({"type":"user","timestamp":iso(at),"message":{"role":"user","content":content}});
    for (key, field) in fields.as_object().unwrap() {
        value[key] = field.clone();
    }
    session.push(value);
}

/// How an SDK session, which records no fire, writes a fired job: its own
/// prompt as a meta prompt.
fn fired(session: &mut Session, at: u64) {
    record(
        session,
        at,
        json!("Check the deploy secret-prompt"),
        json!({"isMeta":true}),
    );
}

/// In an SDK session, Claude Code (2.1.346) records no fire for a one-time
/// job; the job's own prompt, coming back as a meta prompt, says it fired. Of
/// two jobs with that prompt, the one due first fired. Before, the job was
/// pending for good, and kept a scheduled Chat from hibernating.
#[test]
fn a_one_shot_job_is_over_once_its_own_prompt_fired() {
    let mut s = Session::new();
    // Due a minute after each was created.
    cron(&mut s, T0, "tu-once", "d6a2387a", "7 12 26 10 *", false);
    cron(
        &mut s,
        T0 + 5_000,
        "tu-later",
        "77b1c0de",
        "8 12 26 10 *",
        false,
    );
    let ids = |s: &Session| {
        scheduled(s, None, T0 + 61_000)
            .into_iter()
            .map(|prompt| prompt.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&s), ["77b1c0de", "d6a2387a"]);
    fired(&mut s, T0 + 60_100);
    assert_eq!(ids(&s), ["77b1c0de"]);
}

/// A terminal session writes a fire record and the fired prompt both. The
/// record ends its job; the prompt then ends no other job with that prompt
/// whose time has not come. A fire may come up to 90 seconds early.
#[test]
fn a_fire_ends_only_a_job_whose_time_has_come() {
    let mut s = Session::new();
    // Due a minute after each was created: one now, one in an hour.
    cron(&mut s, T0, "tu-once", "d6a2387a", "7 12 26 10 *", false);
    cron(
        &mut s,
        T0 + 3_540_000,
        "tu-later",
        "77b1c0de",
        "7 13 26 10 *",
        false,
    );
    fire(&mut s, T0 + 60_100, "d6a2387a");
    fired(&mut s, T0 + 60_200);
    let ids = |s: &Session, now| {
        scheduled(s, None, now)
            .into_iter()
            .map(|prompt| prompt.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&s, T0 + 61_000), ["77b1c0de"]);
    // Its own fire, 90 seconds early.
    fired(&mut s, T0 + 3_600_000 - 90_000);
    assert!(ids(&s, T0 + 3_600_000).is_empty());
}

/// A one-time job a compaction carried has no time in its record. Its fire
/// ends it all the same, and without one it is given up a week after it was
/// created.
#[test]
fn a_carried_one_shot_job_ends_by_its_fire_or_a_week_after_its_creation() {
    let mut s = Session::new();
    s.push(json!({"type":"attachment","timestamp":iso(T0 + 1_000),"attachment":{"type":"session_cron_carry","tasks":[
        {"id":"c4441ed0","cron":"30 9 20 12 *","prompt":"Check the deploy secret-prompt","createdAt":T0,"recurring":false}
    ]}}));
    let ids = |s: &Session, now| {
        scheduled(s, None, now)
            .into_iter()
            .map(|prompt| prompt.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&s, T0 + 2_000), ["c4441ed0"]);
    assert_eq!(
        ids(&s, T0 + RECURRING_SCHEDULED_PROMPT_LIFETIME_MS - 1),
        ["c4441ed0"]
    );
    assert!(ids(&s, T0 + RECURRING_SCHEDULED_PROMPT_LIFETIME_MS).is_empty());
    fired(&mut s, T0 + 3_000);
    assert!(ids(&s, T0 + 4_000).is_empty());
}

/// Claude fires a job only once it is idle. A turn that runs past the job's
/// time leaves it pending, whatever else that turn writes as user records,
/// until the job's own prompt comes.
#[test]
fn a_one_shot_job_stays_pending_while_a_turn_runs_past_its_time() {
    let mut s = Session::new();
    cron(&mut s, T0, "tu-once", "d6a2387a", "7 12 26 10 *", false);
    person(&mut s, T0 + 30_000, "Go on");
    s.tool_use(
        T0 + 70_000,
        "tu-read",
        "Read",
        json!({"file_path":"/tmp/a"}),
    )
    .tool_result(T0 + 80_000, "tu-read", json!({"type":"text"}));
    record(
        &mut s,
        T0 + 81_000,
        json!([{"type":"text","text":"Hook context"}]),
        json!({"isMeta":true}),
    );
    record(
        &mut s,
        T0 + 82_000,
        json!("<task-notification>done</task-notification>"),
        json!({}),
    );
    record(
        &mut s,
        T0 + 83_000,
        json!("Summary of the conversation"),
        json!({"isCompactSummary":true}),
    );
    record(
        &mut s,
        T0 + 84_000,
        json!("Another job's prompt"),
        json!({"isMeta":true}),
    );
    person(&mut s, T0 + 85_000, "And this too");
    assert_eq!(scheduled(&s, None, T0 + 600_000).len(), 1);
    fired(&mut s, T0 + 610_000);
    assert!(scheduled(&s, None, T0 + 611_000).is_empty());
}

/// A computer that slept past a job's time wakes with the job not fired
/// yet: it stays pending, also when the person writes first, and only a job
/// as old as a recurring one lives is given up without its fire.
#[test]
fn a_one_shot_job_stays_pending_past_its_time_until_it_fires_or_is_a_week_old() {
    let mut s = Session::new();
    cron(&mut s, T0, "tu-once", "d6a2387a", "7 12 26 10 *", false);
    let due = T0 + 60_000;
    person(&mut s, due + 8 * 60 * 60 * 1_000, "Good morning");
    assert_eq!(scheduled(&s, None, due + 8 * 60 * 60 * 1_000 + 1).len(), 1);
    assert_eq!(
        scheduled(&s, None, due + RECURRING_SCHEDULED_PROMPT_LIFETIME_MS - 1).len(),
        1
    );
    assert!(scheduled(&s, None, due + RECURRING_SCHEDULED_PROMPT_LIFETIME_MS).is_empty());
}

/// Resuming a conversation brings back its recurring jobs and the one-time
/// jobs that were not due yet, with the same ids.
#[test]
fn a_resumed_conversation_keeps_the_jobs_claude_brings_back() {
    let mut s = Session::new();
    cron(&mut s, T0, "tu-every", "0ld0ld00", "7 * * * *", true);
    cron(
        &mut s,
        T0 + 1_000,
        "tu-once",
        "d6a2387a",
        "7 12 26 10 *",
        false,
    );
    let ids = |since, now| {
        scheduled(&s, Some(since), now)
            .into_iter()
            .map(|prompt| prompt.id)
            .collect::<Vec<_>>()
    };
    // The one-time job is due a minute after it was created.
    assert_eq!(ids(T0 + 30_000, T0 + 40_000), ["d6a2387a", "0ld0ld00"]);
    assert_eq!(ids(T0 + 90_000, T0 + 100_000), ["0ld0ld00"]);
}

#[test]
fn a_recurring_job_expires_at_its_own_age_limit_or_the_default() {
    let mut s = Session::new();
    cron(&mut s, T0, "tu-default", "4e4e4e4e", "9 * * * *", true);
    let month = 30 * 24 * 60 * 60 * 1000;
    s.tool_use(T0 + 1_000, "tu-month", "CronCreate", json!({"cron":"7 * * * *","prompt":"p"}))
        .tool_result(
            T0 + 1_010,
            "tu-month",
            json!({"id":"fe76eb45","humanSchedule":"Every hour at :07","recurring":true,"durable":false,"nextFireAt":T0 + 60_000,"maxAgeMs":month}),
        );
    let count = |now| scheduled(&s, None, now).len();
    assert_eq!(count(T0 + RECURRING_SCHEDULED_PROMPT_LIFETIME_MS - 1), 2);
    assert_eq!(count(T0 + RECURRING_SCHEDULED_PROMPT_LIFETIME_MS), 1);
    assert_eq!(count(T0 + 1_000 + month), 0);
}

#[test]
fn a_compaction_carry_lists_jobs_created_before_the_read_window() {
    let mut s = Session::new();
    cron(&mut s, T0, "tu-early", "ea41e4e1", "7 * * * *", true);
    for i in 0..200 {
        s.push(json!({"type":"assistant","timestamp":iso(T0 + 100 + i),"message":{"id":format!("f{i}"),"content":[{"type":"text","text":"padding ".repeat(20)}]}}));
    }
    s.push(json!({"type":"attachment","timestamp":iso(T0 + 1_000),"attachment":{"type":"session_cron_carry","tasks":[
        {"id":"ea41e4e1","cron":"7 * * * *","prompt":"Check the deploy secret-prompt","createdAt":T0,"recurring":true},
        {"id":"de1e7ed0","cron":"9 * * * *","prompt":"Gone","createdAt":T0 + 10,"recurring":true}
    ]}}));
    s.tool_use(
        T0 + 2_000,
        "tu-delete",
        "CronDelete",
        json!({"id":"de1e7ed0"}),
    );
    cron(
        &mut s,
        T0 + 3_000,
        "tu-late",
        "1a7e1a7e",
        "11 * * * *",
        false,
    );
    s.write();
    let limits = Limits {
        main_bytes: 8 * 1024,
        ..Limits::default()
    };
    let list = read_claude_scheduled_prompts_at(&s.file, None, T0 + 4_000, &limits);
    assert_eq!(
        list,
        [
            ScheduledPrompt {
                id: "1a7e1a7e".into(),
                schedule: Some("11 * * * *".into()),
                recurring: false,
                created_unix_ms: T0 + 3_000,
            },
            ScheduledPrompt {
                id: "ea41e4e1".into(),
                schedule: Some("7 * * * *".into()),
                recurring: true,
                created_unix_ms: T0,
            },
        ]
    );
    let encoded = serde_json::to_string(&list).unwrap();
    assert!(!encoded.contains("secret-prompt"), "{encoded}");
}

#[test]
fn a_cron_job_without_the_expected_result_fields_is_left_out() {
    let mut s = Session::new();
    // A refused call has no job id; a result without `recurring` is unfamiliar.
    s.tool_use(T0, "tu-1", "CronCreate", json!({"cron":"7 * * * *","prompt":"p"}))
        .push(json!({"type":"user","timestamp":iso(T0 + 5),"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"tu-1","content":"Too many jobs","is_error":true}]},"toolUseResult":"Error: too many jobs"}))
        .tool_use(T0 + 10, "tu-2", "CronCreate", json!({"cron":"9 * * * *","prompt":"p"}))
        .tool_result(T0 + 20, "tu-2", json!({"id":"abcdef12"}));
    assert!(scheduled(&s, None, T0 + 1_000).is_empty());
}

fn end(outcome: BackgroundWorkOutcome, at: u64) -> Option<BackgroundWorkEnd> {
    Some(BackgroundWorkEnd {
        outcome,
        ended_unix_ms: at,
    })
}

#[test]
fn ended_items_keep_their_outcome_and_time_most_recent_first() {
    let mut s = Session::new();
    shell(&mut s, T0, "tu-1", "b1", "Build the app");
    shell(&mut s, T0, "tu-2", "b2", "Run the tests");
    shell(&mut s, T0, "tu-3", "b3", "Tail the log");
    shell(&mut s, T0, "tu-4", "b4", "Still running");
    s.notification(T0 + 10_000, "b1", "tu-1", "completed")
        .notification(T0 + 20_000, "b2", "tu-2", "failed")
        .tool_use(T0 + 30_000, "tu-stop", "TaskStop", json!({"task_id":"b3"}))
        // The stop's own end record follows; the first end record decides.
        .notification(T0 + 31_000, "b3", "tu-3", "killed");
    let list = s.read(None, T0 + 40_000);

    assert_eq!(list.counts.shells, 1);
    assert_eq!(list.items[0].id, "b4");
    assert_eq!(list.items[0].end, None);
    let ended: Vec<_> = list
        .ended
        .iter()
        .map(|item| (item.id.as_str(), item.label.as_deref(), item.end))
        .collect();
    assert_eq!(
        ended,
        [
            (
                "b3",
                Some("Tail the log"),
                end(BackgroundWorkOutcome::Stopped, T0 + 30_000)
            ),
            (
                "b2",
                Some("Run the tests"),
                end(BackgroundWorkOutcome::Failed, T0 + 20_000)
            ),
            (
                "b1",
                Some("Build the app"),
                end(BackgroundWorkOutcome::Completed, T0 + 10_000)
            ),
        ]
    );
}

#[test]
fn a_subagent_that_hit_a_usage_limit_ended_failed() {
    let mut s = Session::new();
    s.tool_use(
        T0,
        "tu-a",
        "Agent",
        json!({"description":"Port the parser","prompt":"p","run_in_background":true}),
    )
    .tool_result(
        T0 + 5,
        "tu-a",
        json!({"isAsync":true,"status":"async_launched","agentId":"a1"}),
    );
    let content = "<task-notification>\n<task-id>a1</task-id>\n<tool-use-id>tu-a</tool-use-id>\n<status>failed</status>\n<summary>Agent \"Port the parser\" failed: Agent terminated early due to an API error: You've hit your limit</summary>\n</task-notification>";
    s.push(json!({"type":"queue-operation","operation":"enqueue","timestamp":iso(T0 + 90_000),"content":content}));
    let list = s.read(None, T0 + 100_000);

    assert!(list.items.is_empty());
    assert_eq!(list.ended.len(), 1);
    let item = &list.ended[0];
    assert_eq!(
        (item.id.as_str(), item.kind, item.label.as_deref()),
        ("a1", BackgroundWorkKind::Subagent, Some("Port the parser"))
    );
    assert_eq!(item.end, end(BackgroundWorkOutcome::Failed, T0 + 90_000));
    // The summary is the provider's text, never shown as a label.
    assert!(!format!("{list:?}").contains("API error"));
}

#[test]
fn a_foreground_subagent_ends_with_its_result() {
    let mut s = Session::new();
    s.tool_use(
        T0,
        "tu-f",
        "Agent",
        json!({"description":"Map the code","prompt":"p"}),
    )
    .tool_use(
        T0,
        "tu-g",
        "Agent",
        json!({"description":"Map the docs","prompt":"p"}),
    );
    assert_eq!(s.read(None, T0 + 1_000).counts.subagents, 2);
    s.tool_result(
        T0 + 2_000,
        "tu-f",
        json!({"status":"completed","agentId":"a9"}),
    );
    s.push(json!({"type":"user","timestamp":iso(T0 + 3_000),"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"tu-g","content":"API Error: 429","is_error":true}]},"toolUseResult":"Error: API Error: 429"}));
    let list = s.read(None, T0 + 4_000);

    assert!(list.items.is_empty());
    let ended: Vec<_> = list
        .ended
        .iter()
        .map(|item| (item.id.as_str(), item.kind, item.end))
        .collect();
    assert_eq!(
        ended,
        [
            (
                "tu-g",
                BackgroundWorkKind::Subagent,
                end(BackgroundWorkOutcome::Failed, T0 + 3_000)
            ),
            (
                "tu-f",
                BackgroundWorkKind::Subagent,
                end(BackgroundWorkOutcome::Completed, T0 + 2_000)
            ),
        ]
    );
}

#[test]
fn running_items_say_when_their_own_records_last_changed() {
    let mut s = Session::new();
    shell(&mut s, T0, "tu-1", "b1", "Build the app");
    s.tool_use(
        T0,
        "tu-a",
        "Agent",
        json!({"description":"Review the diff","prompt":"p","run_in_background":true}),
    )
    .tool_result(
        T0 + 5,
        "tu-a",
        json!({"isAsync":true,"status":"async_launched","agentId":"a1"}),
    )
    .tool_use(
        T0,
        "tu-m",
        "Monitor",
        json!({"command":"tail -f x","description":"CI result","persistent":true}),
    )
    .tool_result(
        T0 + 5,
        "tu-m",
        json!({"taskId":"m1","timeoutMs":600_000,"persistent":true}),
    );
    for at in [T0 + 60_000, T0 + 120_000] {
        let event = "<task-notification>\n<task-id>m1</task-id>\n<summary>Monitor event</summary>\n<event>build green</event>\n</task-notification>";
        s.push(json!({"type":"queue-operation","operation":"enqueue","timestamp":iso(at),"content":event}));
    }
    s.write_side(
        "subagents/agent-a1.jsonl",
        &json!({"type":"assistant","message":{"id":"x1","usage":{"output_tokens":10}}}).to_string(),
    );
    let written = modified_unix_ms(&s.side().join("subagents/agent-a1.jsonl")).unwrap();
    let list = s.read(None, T0 + 130_000);

    let activity = |id: &str| {
        list.items
            .iter()
            .find(|item| item.id == id)
            .unwrap()
            .last_activity_unix_ms
    };
    assert_eq!(activity("a1"), Some(written));
    assert_eq!(activity("m1"), Some(T0 + 120_000));
    assert_eq!(activity("b1"), None);
}

#[test]
fn ended_items_from_an_earlier_process_are_not_listed_and_the_list_is_bounded() {
    let mut s = Session::new();
    shell(&mut s, T0, "tu-old", "old", "Left by the previous process");
    s.notification(T0 + 1_000, "old", "tu-old", "completed");
    shell(
        &mut s,
        T0 + 6_000,
        "tu-new",
        "new",
        "Started by this process",
    );
    s.notification(T0 + 7_000, "new", "tu-new", "completed");
    let list = s.read(Some(T0 + 5_000), T0 + 8_000);
    let ended: Vec<_> = list.ended.iter().map(|item| item.id.as_str()).collect();
    assert_eq!(ended, ["new"]);

    let total = MAX_BACKGROUND_WORK_ITEMS + 6;
    for index in 0..total {
        let at = T0 + 10_000 + index as u64 * 1_000;
        let (id, task) = (format!("tu-{index}"), format!("b{index}"));
        shell(&mut s, at, &id, &task, "Short job");
        s.notification(at + 500, &task, &id, "completed");
    }
    let list = s.read(Some(T0 + 5_000), T0 + 1_000_000);

    assert_eq!(list.ended.len(), MAX_BACKGROUND_WORK_ITEMS);
    assert_eq!(list.ended[0].id, format!("b{}", total - 1));
    assert_eq!(
        list.ended[MAX_BACKGROUND_WORK_ITEMS - 1].id,
        format!("b{}", total - MAX_BACKGROUND_WORK_ITEMS)
    );
}

#[test]
fn beside_running_keeps_what_ended_since_the_earliest_running_item_started() {
    let mut s = Session::new();
    shell(&mut s, T0, "tu-1", "before", "Ended before the rest");
    s.notification(T0 + 1_000, "before", "tu-1", "completed");
    shell(&mut s, T0 + 5_000, "tu-2", "running", "Still running");
    shell(&mut s, T0 + 6_000, "tu-3", "failed", "Failed beside it");
    s.notification(T0 + 9_000, "failed", "tu-3", "failed");
    let list = s.read(None, T0 + 10_000).beside_running();

    let ids = |items: &[BackgroundWorkItem]| -> Vec<String> {
        items.iter().map(|item| item.id.clone()).collect()
    };
    assert_eq!(ids(&list.items), ["running"]);
    assert_eq!(ids(&list.ended), ["failed"]);

    // Once nothing runs, nothing that ended is kept either.
    s.notification(T0 + 11_000, "running", "tu-2", "completed");
    let list = s.read(None, T0 + 12_000).beside_running();
    assert!(list.items.is_empty());
    assert!(list.ended.is_empty());
}

/// A `ScheduleWakeup` call and its result, as Claude Code (2.1.353) writes
/// them: the result gives the time the wakeup is due, and no id.
fn wakeup(session: &mut Session, at: u64, id: &str, prompt: &str, delay_secs: u64) -> u64 {
    let due = at + delay_secs * 1000;
    session
        .tool_use(
            at,
            id,
            "ScheduleWakeup",
            json!({"delaySeconds":delay_secs,"reason":"Watch the deploy","prompt":prompt}),
        )
        .tool_result(
            at + 10,
            id,
            json!({"scheduledFor":due,"clampedDelaySeconds":delay_secs,"wasClamped":false,"endsTurnWhenAlone":false}),
        );
    due
}

fn pending_wakeup(session: &Session, as_of: u64) -> Option<PendingWakeup> {
    session.write();
    read_claude_pending_wakeup_at(&session.file, as_of, &Limits::default())
}

fn due(prompt: &str, due_unix_ms: u64) -> Option<PendingWakeup> {
    Some(PendingWakeup {
        prompt: prompt.into(),
        reason: Some("Watch the deploy".into()),
        due_unix_ms,
    })
}

/// Claude Code keeps one wakeup: a new one replaces it, and its fire, as a
/// terminal session records it, ends it.
#[test]
fn the_wakeup_last_set_is_pending_until_it_fires() {
    let mut s = Session::new();
    let first = wakeup(&mut s, T0, "tu-wake-1", "Check the deploy", 900);
    assert_eq!(
        pending_wakeup(&s, T0 + 1_000),
        due("Check the deploy", first)
    );
    let second = wakeup(&mut s, T0 + 5_000, "tu-wake-2", "Check it again", 60);
    assert_eq!(
        pending_wakeup(&s, T0 + 6_000),
        due("Check it again", second)
    );
    // A fire of another prompt, or before its time, is not its own.
    s.push(json!({"type":"system","subtype":"scheduled_task_fire","timestamp":iso(T0 + 20_000),"content":"Claude resumed as scheduled","taskId":"35ae81e6","prompt":"Check the deploy"}));
    assert_eq!(
        pending_wakeup(&s, T0 + 21_000),
        due("Check it again", second)
    );
    s.push(json!({"type":"system","subtype":"scheduled_task_fire","timestamp":iso(second),"content":"Claude resumed as scheduled","taskId":"2537c9d4","prompt":"Check it again"}));
    record(
        &mut s,
        second,
        json!("Check it again"),
        json!({"isMeta":true}),
    );
    assert_eq!(pending_wakeup(&s, second + 1_000), None);
    // A wakeup is not a cron job: it never counts among them.
    wakeup(&mut s, second + 2_000, "tu-wake-3", "Check the deploy", 900);
    assert!(scheduled(&s, None, second + 3_000).is_empty());
}

/// An SDK session records the fire only as the wakeup's own prompt.
#[test]
fn a_wakeup_is_over_once_its_prompt_came_back() {
    let mut s = Session::new();
    let at = wakeup(&mut s, T0, "tu-wake", "Check the deploy", 60);
    record(
        &mut s,
        at - 1_000,
        json!("Check the deploy"),
        json!({"isMeta":true}),
    );
    assert_eq!(pending_wakeup(&s, at), None);
}

/// `stop: true` cancels the wakeup; a refused call leaves it.
#[test]
fn a_stopped_loop_has_no_wakeup_and_a_refused_call_changes_nothing() {
    let mut s = Session::new();
    let at = wakeup(&mut s, T0, "tu-wake", "Check the deploy", 900);
    s.tool_use(T0 + 1_000, "tu-refused", "ScheduleWakeup", json!({"delaySeconds":60,"prompt":"Other"}))
        .push(json!({"type":"user","timestamp":iso(T0 + 1_010),"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"tu-refused","content":"`reason` is required","is_error":true}]},"toolUseResult":"Error: `reason` is required"}));
    assert_eq!(pending_wakeup(&s, T0 + 2_000), due("Check the deploy", at));
    s.tool_use(T0 + 3_000, "tu-stop", "ScheduleWakeup", json!({"stop":true}))
        .tool_result(
            T0 + 3_010,
            "tu-stop",
            json!({"scheduledFor":0,"clampedDelaySeconds":0,"wasClamped":false,"stopped":true,"cancelledWakeups":1}),
        );
    assert_eq!(pending_wakeup(&s, T0 + 4_000), None);
}

/// A compaction carries the wakeup beside the cron jobs, so one set before
/// the part read is still known; Esc, which cancels it, writes a carry
/// without it.
#[test]
fn a_carry_says_whether_a_wakeup_is_pending() {
    let mut s = Session::new();
    let at = wakeup(&mut s, T0, "tu-wake", "Check the deploy", 900);
    for i in 0..200 {
        s.push(json!({"type":"assistant","timestamp":iso(T0 + 100 + i),"message":{"id":format!("f{i}"),"content":[{"type":"text","text":"padding ".repeat(20)}]}}));
    }
    s.push(json!({"type":"attachment","timestamp":iso(T0 + 1_000),"attachment":{"type":"session_cron_carry","tasks":[],
        "wakeup":{"prompt":"Check the deploy","scheduledFor":at,"reason":"Watch the deploy"}}}));
    s.write();
    let limits = Limits {
        main_bytes: 8 * 1024,
        ..Limits::default()
    };
    assert_eq!(
        read_claude_pending_wakeup_at(&s.file, T0 + 2_000, &limits),
        due("Check the deploy", at)
    );
    assert!(scheduled(&s, None, T0 + 2_000).is_empty());
    s.push(json!({"type":"attachment","timestamp":iso(T0 + 3_000),"attachment":{"type":"session_cron_carry","tasks":[]}}));
    assert_eq!(pending_wakeup(&s, T0 + 4_000), None);
}

/// A live session fires a wakeup once its time comes, so one whose time had
/// passed well before is not pending: a resume dropped it, which leaves no
/// record. One due within the early-fire room still is.
#[test]
fn a_wakeup_long_past_its_time_is_not_pending() {
    let mut s = Session::new();
    let at = wakeup(&mut s, T0, "tu-wake", "Check the deploy", 600);
    assert_eq!(
        pending_wakeup(&s, at + EARLY_FIRE_ROOM_MS),
        due("Check the deploy", at)
    );
    assert_eq!(pending_wakeup(&s, at + EARLY_FIRE_ROOM_MS + 1), None);
}

/// A cron job's fire, and the prompt a terminal session writes after it,
/// are the job's own, even with the wakeup's prompt.
#[test]
fn a_cron_job_firing_with_the_wakeups_prompt_leaves_it() {
    let mut s = Session::new();
    cron(&mut s, T0, "tu-cron", "e5a8992b", "7 * * * *", true);
    let at = wakeup(
        &mut s,
        T0 + 1_000,
        "tu-wake",
        "Check the deploy secret-prompt",
        60,
    );
    fire(&mut s, at, "e5a8992b");
    record(
        &mut s,
        at,
        json!("Check the deploy secret-prompt"),
        json!({"isMeta":true}),
    );
    assert_eq!(
        pending_wakeup(&s, at + 1_000),
        due("Check the deploy secret-prompt", at)
    );
    s.push(json!({"type":"system","subtype":"scheduled_task_fire","timestamp":iso(at + 2_000),"content":"Claude resumed as scheduled","taskId":"2537c9d4","prompt":"Check the deploy secret-prompt"}));
    record(
        &mut s,
        at + 2_000,
        json!("Check the deploy secret-prompt"),
        json!({"isMeta":true}),
    );
    assert_eq!(pending_wakeup(&s, at + 3_000), None);
}

/// A prompt as Claude Code (2.1.353) records it, with what started its turn.
fn prompt(session: &mut Session, at: u64, origin: Option<&str>, more: serde_json::Value) {
    let mut record = json!({"type":"user","timestamp":iso(at),"message":{"role":"user","content":"Check the deploy"}});
    if let Some(origin) = origin {
        record["turnOrigin"] = origin.into();
    }
    for (field, value) in more.as_object().unwrap() {
        record[field] = value.clone();
    }
    session.push(record);
}

fn only_scheduled(session: &Session, limits: &Limits) -> bool {
    session.write();
    only_scheduled_claude_turns_since_at(&session.file, T0, true, limits)
}

#[test]
fn only_prompts_the_conversation_scheduled_leave_its_turns_scheduled() {
    let limits = Limits::default();
    let mut s = Session::new();
    prompt(&mut s, T0 - 1_000, Some("human"), json!({}));
    assert!(!only_scheduled(&s, &limits), "no turn came since");
    prompt(
        &mut s,
        T0 + 1_000,
        Some("scheduled"),
        json!({"isMeta": true}),
    );
    s.tool_use(T0 + 2_000, "tu-1", "Bash", json!({"command":"true"}))
        .tool_result(T0 + 3_000, "tu-1", json!({}));
    // What the turn adds of its own, and the work it left running.
    prompt(&mut s, T0 + 4_000, None, json!({"isMeta": true}));
    prompt(&mut s, T0 + 5_000, None, json!({"isCompactSummary": true}));
    prompt(&mut s, T0 + 6_000, Some("task_notification"), json!({}));
    s.push(json!({"type":"attachment","timestamp":iso(T0 + 7_000),"attachment":{"type":"queued_command","commandMode":"task-notification","prompt":"done"}}));
    assert!(only_scheduled(&s, &limits));
    let without_reports =
        |s: &Session| only_scheduled_claude_turns_since_at(&s.file, T0, false, &limits);
    assert!(!without_reports(&s), "a task reported back");
    let mut scheduled_alone = Session::new();
    prompt(
        &mut scheduled_alone,
        T0 + 1_000,
        Some("scheduled"),
        json!({"isMeta": true}),
    );
    scheduled_alone.write();
    assert!(without_reports(&scheduled_alone));

    let queued = json!({"type":"attachment","timestamp":iso(T0 + 8_000),"attachment":{"type":"queued_command","commandMode":"prompt","origin":{"kind":"human"},"prompt":"Stop"}});
    let interrupted = json!({"type":"user","timestamp":iso(T0 + 8_000),"interruptedMessageId":"msg-1","message":{"role":"user","content":[{"type":"text","text":"[Request interrupted by user]"}]}});
    let own_continue = json!({"type":"user","timestamp":iso(T0 + 8_000),"turnOrigin":"system","isMeta":true,"message":{"role":"user","content":"Your usage limit has reset."}});
    let typed = json!({"type":"user","timestamp":iso(T0 + 8_000),"turnOrigin":"human","message":{"role":"user","content":"Go on"}});
    // An older Claude Code names no origin.
    let unnamed = json!({"type":"user","timestamp":iso(T0 + 8_000),"message":{"role":"user","content":"Go on"}});
    for other in [queued, interrupted, own_continue, typed, unnamed] {
        let mut after = Session::new();
        after.lines.clone_from(&s.lines);
        after.push(other.clone());
        // A scheduled turn after it changes nothing.
        prompt(
            &mut after,
            T0 + 9_000,
            Some("scheduled"),
            json!({"isMeta": true}),
        );
        assert!(!only_scheduled(&after, &limits), "{other}");
    }
}

/// An answer as Claude Code (2.1.353) records it, with why it stopped.
fn answer(session: &mut Session, at: u64, stop_reason: &str, more: serde_json::Value) {
    let mut record = json!({"type":"assistant","timestamp":iso(at),"message":{"role":"assistant","stop_reason":stop_reason,"content":[{"type":"text","text":"Done"}]}});
    for (field, value) in more.as_object().unwrap() {
        record[field] = value.clone();
    }
    session.push(record);
}

#[test]
fn only_an_answer_that_ends_its_turn_finishes_one() {
    let mut s = Session::new();
    let finished_at = |s: &Session| {
        s.write();
        last_claude_turn_finished_at(&s.file)
    };
    prompt(&mut s, T0, Some("human"), json!({}));
    assert_eq!(finished_at(&s), None);
    answer(&mut s, T0 + 1_000, "end_turn", json!({}));
    assert_eq!(finished_at(&s), Some(T0 + 1_000));

    prompt(&mut s, T0 + 2_000, Some("scheduled"), json!({}));
    answer(&mut s, T0 + 3_000, "tool_use", json!({}));
    answer(&mut s, T0 + 4_000, "end_turn", json!({"isSidechain": true}));
    // A usage limit refused the rest of the turn.
    for stop_reason in ["stop_sequence", "end_turn"] {
        answer(
            &mut s,
            T0 + 5_000,
            stop_reason,
            json!({"isApiErrorMessage": true, "error": "rate_limit"}),
        );
    }
    assert_eq!(finished_at(&s), Some(T0 + 1_000));
}

#[test]
fn a_part_of_the_file_that_was_skipped_may_hold_any_prompt() {
    let mut s = Session::new();
    prompt(&mut s, T0 + 1_000, Some("human"), json!({}));
    prompt(
        &mut s,
        T0 + 2_000,
        Some("scheduled"),
        json!({"isMeta": true}),
    );
    prompt(
        &mut s,
        T0 + 3_000,
        Some("scheduled"),
        json!({"isMeta": true}),
    );
    let limits = Limits {
        main_bytes: s.lines[1].len() as u64 * 2 + 10,
        ..Limits::default()
    };
    assert!(!only_scheduled(&s, &limits));
}

/// A session that ended without being asked records no end: its last message
/// is the last time its records show the conversation going on. What a later
/// process wrote, and a record that is no message, don't count (#2954).
#[test]
fn the_last_message_before_a_time_is_the_newest_prompt_answer_or_result() {
    let mut s = Session::new();
    let last = |s: &Session, before: u64| {
        s.write();
        last_claude_message_before(&s.file, before)
    };
    assert_eq!(last_claude_message_before(&s.file, T0), None);
    assert_eq!(last(&s, T0), None);
    person(&mut s, T0, "start");
    answer(&mut s, T0 + 1_000, "end_turn", json!({}));
    s.push(json!({"type":"system","subtype":"turn_duration","timestamp":iso(T0 + 2_000)}));
    assert_eq!(last(&s, T0 + 60_000), Some(T0 + 1_000));
    s.tool_result(T0 + 3_000, "tool-1", json!({}));
    assert_eq!(last(&s, T0 + 60_000), Some(T0 + 3_000));
    // The process that came back writes from its start on.
    person(&mut s, T0 + 60_000, "after the restore");
    assert_eq!(last(&s, T0 + 60_000), Some(T0 + 3_000));
    assert_eq!(last(&s, T0 + 60_001), Some(T0 + 60_000));
    assert_eq!(last(&s, T0), None);
    // A message without a time, and a line that is cut off, are passed over.
    s.push(json!({"type":"user","message":{"role":"user","content":"no time"}}));
    s.lines.push("{\"type\":\"user\",\"timestamp\":\"".into());
    assert_eq!(last(&s, T0 + 120_000), Some(T0 + 60_000));
    // More than the usual span of records that are no message follows the
    // last one: the read goes as far back as the other readers do.
    let filler = "x".repeat(1_500_000);
    s.push(json!({"type":"system","subtype":"note","timestamp":iso(T0 + 61_000),"content":filler}));
    assert_eq!(last(&s, T0 + 120_000), Some(T0 + 60_000));
    // So does a last message that is itself larger than that span.
    person(&mut s, T0 + 62_000, &"y".repeat(1_500_000));
    assert_eq!(last(&s, T0 + 120_000), Some(T0 + 62_000));
}
