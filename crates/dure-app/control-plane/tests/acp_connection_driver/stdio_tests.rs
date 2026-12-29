use serde_json::json;

use crate::drivers::stdio_connection_driver::{Admission, MAX_PROMPTS, PromptReceipts};

#[test]
fn a_full_book_of_receipts_gives_up_its_oldest_answered_one() {
    let mut receipts = PromptReceipts::default();
    for index in 0..MAX_PROMPTS {
        let key = format!("m{index}");
        receipts.insert(key.clone(), "digest".into());
        receipts.answer(&key, json!({"result": index}));
    }
    receipts.insert("next".into(), "digest".into());
    assert_eq!(receipts.get("m0"), None);
    assert_eq!(receipts.get("m1"), Some(Some(&json!({"result": 1}))));
    assert_eq!(receipts.get("next"), Some(None));
    assert_eq!(receipts.admission("other", "digest"), Admission::Busy);
    assert_eq!(receipts.admission("next", "else"), Admission::Conflict);
    assert_eq!(receipts.admission("next", "digest"), Admission::Pending);
    receipts.answer("next", json!({"result": "done"}));
    assert_eq!(
        receipts.admission("next", "digest"),
        Admission::Answered(json!({"result": "done"}))
    );
    assert_eq!(receipts.admission("other", "digest"), Admission::New);
}
