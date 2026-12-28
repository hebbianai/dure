use crate::source::managed_claude_hook::short_summary::{PART, last_summary_is_long};
use std::io::{self, Read, Seek, SeekFrom};

#[test]
fn a_deadline_stops_the_search_after_one_part() {
    use std::{cell::Cell, io::Cursor};
    assert_eq!(PART, 1024 * 1024);
    let mut data =
        br#"{"type":"user","isCompactSummary":true,"message":{"content":"short"}}"#.to_vec();
    data.push(b'\n');
    data.resize(3 * PART, b'x');
    let mut record = Cursor::new(data);
    let checked = Cell::new(false);
    assert_eq!(
        last_summary_is_long(&mut record, "current", || checked.replace(true)),
        None
    );
    assert_eq!(record.position(), (3 * PART) as u64);
    assert_eq!(
        last_summary_is_long(&mut record, "current", || false),
        Some(false)
    );
}

mod large_records {
    use super::*;
    use std::io::Cursor;

    struct Record(Cursor<Vec<u8>>);

    impl Read for Record {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            assert!(buf.len() <= PART, "read requested {} bytes", buf.len());
            self.0.read(buf)
        }
    }

    impl Seek for Record {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            self.0.seek(to)
        }
    }

    fn scan(data: Vec<u8>) -> Option<bool> {
        last_summary_is_long(&mut Record(Cursor::new(data)), "current", || false)
    }

    fn summary_line(bytes: usize) -> Vec<u8> {
        let mut line = br#"{"type":"user","isCompactSummary":true,"message":{"content":""#.to_vec();
        let suffix = br#""}}"#;
        line.resize(bytes - suffix.len(), b'x');
        line.extend_from_slice(suffix);
        line
    }

    #[test]
    fn searches_past_many_records_or_one_giant_line_in_parts() {
        let mut data = summary_line(110_000);
        data.push(b'\n');
        let first = data.len();
        let row = br#"{"type":"assistant","message":{"content":"no summary here"}}
"#;
        while data.len() - first <= 30 * PART {
            data.extend_from_slice(row);
        }
        assert_eq!(scan(data), Some(true));

        let mut data = summary_line(110_000);
        data.push(b'\n');
        data.resize(data.len() + 32 * PART, b'y');
        assert_eq!(scan(data), Some(true));
    }

    #[test]
    fn only_the_candidate_line_is_limited_to_eight_mib() {
        let mut exact = summary_line(8 * PART);
        exact.push(b'\n');
        assert_eq!(scan(exact), Some(true));
        assert_eq!(scan(summary_line(8 * PART + 1)), None);
    }
}
