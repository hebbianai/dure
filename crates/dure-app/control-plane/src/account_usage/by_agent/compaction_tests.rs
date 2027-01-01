use super::*;
use std::fs;
use std::io::Write;

#[test]
fn observed_pairs_ignore_sidechains_copies_and_a_missing_next_call() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join(".claude/projects");
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("chat.jsonl");
    let call = |minute, input, side| {
        json!({
            "timestamp":format!("2026-01-01T00:{minute:02}:00Z"),
            "sessionId":"chat", "isSidechain":side,
            "message":{"id":format!("m{minute}"),"model":"one","usage":{
                "input_tokens":input,"cache_read_input_tokens":1000,"cache_creation_input_tokens":100
            }}
        })
    };
    let stop = |minute, side| {
        json!({
            "timestamp":format!("2026-01-01T00:{minute:02}:00Z"),
            "type":"system","subtype":"compact_boundary","sessionId":"chat","isSidechain":side
        })
    };
    let records = [
        call(7, 243900, false),
        stop(9, false),
        stop(9, false),
        call(10, 77, true),
        call(11, 86900, false),
        stop(15, true),
        stop(25, false),
    ];
    fs::write(
        &file,
        records.iter().map(|v| format!("{v}\n")).collect::<String>(),
    )
    .unwrap();
    let start = 1_767_225_600_000;
    let mut cache = CallCache::default();
    let mut read = |from| {
        let mut history = History::default();
        history.by_conversation.insert(
            "chat".into(),
            vec![UsageBinding {
                conversation: "chat".into(),
                agent_id: "a".into(),
                account: "acc-a".into(),
                name: "A".into(),
                at: start,
            }],
        );
        let scan = cache.scan_bound(
            home.path(),
            Some("claude"),
            from..=start + 3600000,
            &[],
            std::time::Instant::now() + Duration::from_secs(2),
            &|_, _| Some(start),
        );
        let bytes = scan.bytes;
        let result = report(
            scan,
            BTreeMap::from([("claude", history)]),
            None,
            from,
            start + 3600000,
            Some(false),
            true,
        );
        assert_eq!(result["complete"], true);
        (result["agents"][0]["models"][0].clone(), bytes)
    };
    let (row, _) = read(start);
    assert_eq!(row["calls"], 3);
    assert_eq!(
        row["compaction"],
        json!({
            "count":2,"paired":1,"medianBeforeTokens":245000,"medianAfterTokens":88000,
            "intervals":1,"medianIntervalMs":960000
        })
    );
    assert_eq!(read(start), (row.clone(), 0));
    writeln!(
        fs::OpenOptions::new().append(true).open(&file).unwrap(),
        "{}",
        call(26, 900, false)
    )
    .unwrap();
    let (grown, bytes) = read(start);
    assert!(bytes > 0 && bytes < fs::metadata(&file).unwrap().len());
    assert_eq!(grown["compaction"]["paired"], 2);
    assert_eq!(grown["compaction"]["medianAfterTokens"], 45000);
    assert_eq!(read(start + 600000).0["compaction"]["count"], 1);
    assert_eq!(read(start).0, grown);
}

#[test]
fn codex_deltas_stay_with_the_writer_and_within_each_complete_window() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join(".codex/sessions");
    fs::create_dir_all(&dir).unwrap();
    let call = |minute, input, cached| {
        json!({
            "timestamp":format!("2026-01-01T00:{minute:02}:00Z"),
            "type":"event_msg","payload":{"type":"token_count","info":{
                "total_token_usage":{"input_tokens":input,"cached_input_tokens":cached}
            }}
        })
    };
    let stop = |minute| {
        json!({
            "timestamp":format!("2026-01-01T00:{minute:02}:00Z"), "type":"compacted"
        })
    };
    let model = |name: &str| json!({"type":"turn_context","payload":{"model":name}});
    for (id, records) in [
        (
            "main",
            vec![
                model("one"),
                call(7, 245000, 5000),
                stop(9),
                call(12, 333000, 8000),
                stop(29),
                call(31, 400000, 9000),
                stop(35),
                model("two"),
                call(39, 500000, 19000),
            ],
        ),
        (
            "helper",
            vec![model("one"), call(8, 52, 0), stop(10), call(11, 60, 0)],
        ),
    ] {
        let mut out = fs::File::create(dir.join(format!("{id}.jsonl"))).unwrap();
        let meta = json!({"type":"session_meta","payload":{"id":id,"session_id":"main"}});
        writeln!(out, "{meta}").unwrap();
        for record in records {
            writeln!(out, "{record}").unwrap();
        }
    }
    let start = 1_767_225_600_000;
    let mut cache = CallCache::default();
    let mut read = |complete, models| {
        let mut history = History::default();
        history.by_conversation.insert(
            "main".into(),
            vec![UsageBinding {
                conversation: "main".into(),
                agent_id: "a".into(),
                account: "acc-a".into(),
                name: "A".into(),
                at: start,
            }],
        );
        let mut scan = cache.scan_bound(
            home.path(),
            Some("codex"),
            start..=start + 3600000,
            &[],
            std::time::Instant::now() + Duration::from_secs(2),
            &|_, id| (id == "main").then_some(start),
        );
        assert!(scan.complete);
        scan.complete = complete;
        report(
            scan,
            BTreeMap::from([("codex", history)]),
            None,
            start + 1800000,
            start + 3600000,
            Some(true),
            models,
        )
    };
    let view = read(true, true);
    let previous = &view["previous"]["agents"][0]["models"][0];
    assert_eq!(previous["breakdown"]["forks"]["calls"], 2);
    assert_eq!(
        previous["compaction"],
        json!({
            "count":2,"paired":1,"medianBeforeTokens":245000,"medianAfterTokens":88000,
            "intervals":1,"medianIntervalMs":1200000
        })
    );
    assert_eq!(
        view["agents"][0]["models"][0]["compaction"],
        json!({
            "count":1,"paired":0,"medianBeforeTokens":null,"medianAfterTokens":null,
            "intervals":0,"medianIntervalMs":null
        })
    );
    assert!(view["agents"][0]["models"][1].get("compaction").is_none());
    assert!(
        read(false, true)["previous"]["agents"][0]["models"][0]
            .get("compaction")
            .is_none()
    );
    assert!(read(true, false).get("agents").is_none());
}
