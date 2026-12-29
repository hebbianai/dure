//! Generated from the CLI catalog by pnpm contracts:providers. A standalone
//! backend also refuses providers that never had a native adapter here.
use std::{collections::BTreeMap, sync::LazyLock};

const DATA: &str = include_str!("../../../../src/contracts/generated/providerShutdowns.json");

static MESSAGES: LazyLock<BTreeMap<String, String>> = LazyLock::new(|| {
    let entries: BTreeMap<String, serde_json::Value> =
        serde_json::from_str(DATA).expect("valid provider shutdowns");
    entries
        .into_iter()
        .map(|(id, entry)| {
            let label = entry["label"].as_str().expect("provider label");
            let date = entry["date"].as_str().expect("shutdown date");
            (id, message(label, date))
        })
        .collect()
});

pub fn provider_shutdown_message(id: &str) -> Option<&'static str> {
    MESSAGES.get(id).map(String::as_str)
}

fn message(label: &str, date: &str) -> String {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    // The generator validates the calendar date before writing it.
    let year = &date[..4];
    let month = MONTHS[date[5..7].parse::<usize>().expect("month") - 1];
    let day = date[8..].parse::<u8>().expect("day");
    format!("{label} shut down on {month} {day}, {year}. Choose another agent.")
}
