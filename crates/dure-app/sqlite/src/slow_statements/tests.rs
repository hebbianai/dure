use super::*;

#[test]
fn a_shape_keeps_no_literal_and_keeps_names_placeholders_and_keywords() {
    assert_eq!(
        shape(
            "SELECT agent_id, json_extract(record_json, '$.plan.request.parent')\n   FROM t2\n\
             WHERE name = 'it''s a secret' AND n > 42 AND x < -1.5e3 AND v = x'00ff'\n\
             AND (?1 IS NULL OR agent_id > ?12) LIMIT 64"
        ),
        "SELECT agent_id, json_extract(record_json, ?) FROM t2 WHERE name = ? AND n > ? \
         AND x < -? AND v = x? AND (?1 IS NULL OR agent_id > ?12) LIMIT ?"
    );
}

#[test]
fn comments_are_left_out_and_quoted_names_kept_whole() {
    // An apostrophe in a comment or a quoted name starts no literal.
    assert_eq!(
        shape(
            "SELECT a -- serve the agent's latest\n FROM t /* don't 'x' */ \
             JOIN [a'b] JOIN `c'd` WHERE a = 'secret' AND b = `x``y` - 1"
        ),
        "SELECT a FROM t JOIN [a'b] JOIN `c'd` WHERE a = ? AND b = `x``y` - ?"
    );
    // SQLite reads a double-quoted word that names no column as a string.
    assert_eq!(
        shape("SELECT \"it's\" FROM t WHERE name = \"double quoted secret 123\""),
        "SELECT ? FROM t WHERE name = ?"
    );
    // An unfinished comment, literal or name ends the shape there.
    assert_eq!(shape("SELECT 1 /* never closed 'secret'"), "SELECT ?");
    assert_eq!(shape("SELECT 'never closed secret"), "SELECT ?");
    assert_eq!(shape("SELECT \"x FROM t WHERE a = 'secret'"), "SELECT ?");
    assert_eq!(shape("SELECT [x FROM t WHERE a = 'secret'"), "SELECT ?");
}

#[test]
fn a_long_statement_is_cut() {
    let sql = format!("SELECT {} FROM t", "column_name, ".repeat(1_000));
    let shaped = shape(&sql);
    assert!(shaped.len() <= MAX_SHAPE_BYTES, "{}", shaped.len());
    assert!(shaped.starts_with("SELECT column_name, column_name,"));
    // Also a long name in one quoted run.
    let quoted = format!("SELECT [{}] FROM t", "ü".repeat(3_000));
    assert!(shape(&quoted).len() <= MAX_SHAPE_BYTES);
}

#[test]
fn the_stores_connections_report_slow_statements_only() {
    let options = format!(
        "{:?}",
        crate::schema::writable_connect_options(std::path::Path::new("/tmp/store.sqlite"))
    );
    assert!(options.contains("statements_level: Off"), "{options}");
    assert!(options.contains("slow_statements_level: Warn"), "{options}");
    assert!(
        options.contains("slow_statements_duration: 50ms"),
        "{options}"
    );
}
