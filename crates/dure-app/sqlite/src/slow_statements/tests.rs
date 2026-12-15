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
            "SELECT a -- serve the agent's latest\n FROM \"it's\" /* don't 'x' */ \
             JOIN [a'b] JOIN `c'd` WHERE a = 'secret' AND b = \"x\"\"y\" - 1"
        ),
        "SELECT a FROM \"it's\" JOIN [a'b] JOIN `c'd` WHERE a = ? AND b = \"x\"\"y\" - ?"
    );
    // An unfinished comment or literal ends the shape there.
    assert_eq!(shape("SELECT 1 /* never closed 'secret'"), "SELECT ?");
    assert_eq!(shape("SELECT 'never closed secret"), "SELECT ?");
}

#[test]
fn a_long_statement_is_cut() {
    let sql = format!("SELECT {} FROM t", "column_name, ".repeat(1_000));
    let shaped = shape(&sql);
    assert!(shaped.len() <= MAX_SHAPE_BYTES + 4, "{}", shaped.len());
    assert!(shaped.starts_with("SELECT column_name, column_name,"));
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
