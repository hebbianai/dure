use super::*;
use serde_json::json;
use std::io::{Seek, Write};

const END: i64 = 1_800_000_000_000;

fn stopped(seconds: i64) -> Stop {
    Stop {
        end: END,
        start: END - seconds * 1000,
    }
}

#[test]
fn strictly_more_than_a_quarter_and_only_inside_the_window() {
    let read = |seconds| measure(&[stopped(seconds)], END, END - WINDOW);
    assert_eq!(read(2700).until, None);
    assert_eq!(read(2701).until, Some(END + WINDOW - 2_700_000));
    let across = Stop {
        start: END - WINDOW - 90_000,
        end: END - WINDOW + 15_000,
    };
    let reading = measure(&[across, stopped(2700)], END, END - WINDOW);
    assert_eq!(reading.held_ms, 2_715_000);
    assert_eq!(reading.until, Some(END + 15_000));
    assert_eq!(
        measure(&[across, stopped(2700)], END + 15_000, END).until,
        None
    );
}

#[test]
fn forty_fast_compactions_are_frequent_and_today_begins_on_the_persons_clock() {
    let stops: Vec<_> = (0..40)
        .map(|i| Stop {
            start: END - i * 60_000 - 10_000,
            end: END - i * 60_000,
        })
        .collect();
    let reading = measure(&stops, END, END - 65_000);
    assert_eq!(reading.until, Some(END - 5 * 60_000 + WINDOW));
    assert_eq!(reading.long_until, None);
    assert_eq!((reading.today_count, reading.today_ms), (2, 15_000));
    assert_eq!(measure(&stops, END + 5000, END + 1).today_count, 0);
}

fn boundary() -> serde_json::Value {
    json!({"type":"system","subtype":"compact_boundary","isSidechain":false,
        "timestamp":"2027-01-15T08:00:00Z","compactMetadata":{"trigger":"auto","durationMs":2701000}})
}

#[test]
fn all_main_boundaries_count_but_only_foreground_time_is_lost() {
    assert_eq!(stop("claude", &boundary()), Some(stopped(2701)));
    let mut record = boundary();
    record["compactMetadata"]["precomputed"] = json!(true);
    assert_eq!(stop("claude", &record), Some(stopped(0)));
    let mut record = boundary();
    record["isSidechain"] = json!(true);
    assert_eq!(stop("claude", &record), None);
    let mut record = boundary();
    record["compactMetadata"]["durationMs"] = json!(null);
    assert_eq!(stop("claude", &record), Some(stopped(0)));
    for (provider, record) in [
        (
            "codex",
            json!({"type":"compacted","timestamp":boundary()["timestamp"],"payload":{"message":"summary","replacement_history":[]}}),
        ),
        (
            "pi",
            json!({"type":"compaction","timestamp":boundary()["timestamp"],"summary":"summary","tokensBefore":1234}),
        ),
    ] {
        assert_eq!(stop(provider, &record), None);
    }
}

#[test]
fn follows_only_new_bytes_including_a_split_boundary_and_resets_on_replacement() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    let line = format!("{}\n", boundary());
    write!(file, "{}{}", line, &line[..22]).unwrap();
    let mut reader = Reader::default();
    let mut read = || reader.read(file.path(), END - WINDOW).unwrap();
    assert_eq!(read().bytes, line.len() + 22);
    assert_eq!(read().bytes, 0);
    assert_eq!(reader.stops.len(), 1);
    write!(file, "{}", &line[22..]).unwrap();
    assert_eq!(
        reader.read(file.path(), END - WINDOW).unwrap().bytes,
        line.len() - 22
    );
    assert_eq!(reader.stops.len(), 2);
    // Release the fixture's writer before replacing its file on Windows.
    let path = file.into_temp_path();
    let mut replacement = tempfile::NamedTempFile::new().unwrap();
    writeln!(replacement, "{}", " ".repeat(line.len() * 3)).unwrap();
    replacement.persist(&path).unwrap();
    reader.read(&path, END - WINDOW).unwrap();
    assert!(reader.stops.is_empty());
}

#[test]
fn a_gigabyte_read_stops_at_an_old_record_or_at_the_byte_bound() {
    for old in [true, false] {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.as_file_mut().set_len(1 << 30).unwrap();
        file.as_file_mut().seek(std::io::SeekFrom::End(0)).unwrap();
        if old {
            writeln!(file, "\n{{\"timestamp\":\"2020-01-01T00:00:00Z\"}}").unwrap();
        }
        writeln!(file, "\n{}", boundary()).unwrap();
        let mut reader = Reader::default();
        let read = reader.read(file.path(), END - WINDOW).unwrap();
        assert_eq!(read.bytes, if old { BLOCK } else { MAX_BYTES });
        assert_eq!(reader.stops, [stopped(2701)]);
    }
}

#[test]
fn opening_about_after_a_headless_read_extends_history_without_rereading_the_tail() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    let mut early = boundary();
    early["timestamp"] = json!("2027-01-15T02:00:00Z");
    writeln!(file, "{early}\n{}", " ".repeat(BLOCK)).unwrap();
    writeln!(file, "{early}\n{}", boundary()).unwrap();
    let mut reader = Reader::default();
    let first = reader.read(file.path(), END - WINDOW).unwrap();
    assert_eq!(first.bytes, BLOCK);
    assert_eq!(reader.stops.len(), 1);
    let more = reader.read(file.path(), END - 8 * 3_600_000).unwrap();
    assert_eq!(
        first.bytes + more.bytes,
        file.as_file().metadata().unwrap().len() as usize
    );
    assert_eq!(reader.stops.len(), 3);
    // Two viewers on different clocks must not invalidate one another.
    assert!(!more.changed);
    let later = reader.read(file.path(), END - WINDOW).unwrap();
    assert_eq!((later.bytes, later.changed), (0, false));
    let earlier = reader.read(file.path(), END - 8 * 3_600_000).unwrap();
    assert_eq!((earlier.bytes, earlier.changed), (0, false));
    assert_eq!(reader.stops.len(), 3);
    assert_eq!(
        reader.read(file.path(), END - 8 * 3_600_000).unwrap().bytes,
        0
    );
}

#[test]
fn five_background_compactions_are_quiet_and_six_are_frequent() {
    for count in 4..=6 {
        let r = measure(&vec![stopped(0); count], END, END - WINDOW);
        assert_eq!((r.count, r.today_count, r.today_ms), (count, count, 0));
        assert_eq!(r.until.is_some(), count > 5);
        assert_eq!(r.long_until, None);
    }
    assert_eq!(measure(&[stopped(2699)], END, END).until, None);
    assert_eq!(measure(&[stopped(0); 6], END + WINDOW, END).count, 0);
}

#[test]
fn counts_main_tool_calls_once_even_across_appends_and_ignores_results() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    let mut call = json!({"type":"assistant","timestamp":boundary()["timestamp"],
        "message":{"content":[{"type":"tool_use"},{"type":"text"},{"type":"tool_use"}]}});
    writeln!(file, "{call}").unwrap();
    let mut reader = Reader::default();
    assert!(!reader.read(file.path(), END - WINDOW).unwrap().changed);
    call["isSidechain"] = json!(true);
    writeln!(file, "{call}").unwrap();
    call["isSidechain"] = json!(false);
    call["type"] = json!("user");
    writeln!(file, "{call}").unwrap();
    reader.read(file.path(), END - WINDOW).unwrap();
    assert_eq!(reader.commands(END), 2);
    assert_eq!(reader.commands(END + WINDOW), 0);
}

#[test]
fn only_a_main_user_notice_at_the_start_of_a_prompt_is_a_receipt() {
    let text = "Dure: you may have too much to do. In the last 3 hours you compacted 6 times.";
    for (content, sidechain, expected) in [
        (json!(format!("Dure · helper\n\n{text}")), false, Some(END)),
        (json!([{"type":"text","text":text}]), false, Some(END)),
        (json!(text), true, None),
        (json!(format!("quoted: {text}")), false, None),
        (json!([{"type":"tool_result","content":text}]), false, None),
    ] {
        let mut reader = Reader::default();
        let line = json!({"type":"user","message":{"content":content},"timestamp":boundary()["timestamp"],"isSidechain":sidechain});
        reader.append(format!("{line}\n").as_bytes());
        assert_eq!(reader.advice_at, expected);
    }
}

#[test]
fn a_queued_human_prompt_or_paste_can_carry_the_typed_advice() {
    let notice = format!("Dure · helper\n\n{ADVICE_OPENING}you compacted 6 times.");
    let paste =
        format!("\n\n<pasted_content id=\"49de\">\n{notice}\n</pasted_content id=\"49de\">\n");
    for prompt in [json!(notice), json!([{"type":"text","text":paste}])] {
        let mut line = json!({"type":"attachment","timestamp":boundary()["timestamp"],
            "isSidechain":false,"attachment":{"type":"queued_command","commandMode":"prompt",
            "origin":{"kind":"human"},"prompt":prompt}});
        let mut reader = Reader::default();
        reader.append(format!("{line}\n").as_bytes());
        assert_eq!(reader.advice_at, Some(END));
        line["isSidechain"] = json!(true);
        assert_eq!(typed_advice(&line), None);
        line["isSidechain"] = json!(false);
        line["attachment"]["origin"]["kind"] = json!("task-notification");
        assert_eq!(typed_advice(&line), None);
    }
    let user =
        json!({"type":"user","message":{"content":paste},"timestamp":boundary()["timestamp"]});
    assert_eq!(typed_advice(&user), Some(END));
}
