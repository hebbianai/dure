//! Media failures are observations of the captured document, never input authority.
use serde::Serialize;
use serde_json::Value;

#[derive(PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum MediaFailure {
    Decode,
    Unsupported,
}

#[derive(Serialize)]
pub(super) struct MediaObservation {
    failures: Vec<MediaFailure>,
}

impl MediaObservation {
    pub(super) fn from_codes(codes: &Value) -> Self {
        let mut failures = Vec::new();
        for code in codes.as_array().into_iter().flatten() {
            let failure = match code.as_u64() {
                Some(3) => MediaFailure::Decode,
                Some(4) => MediaFailure::Unsupported,
                // Aborted requests and network failures do not establish a
                // decoding problem. Autoplay denial is not a MediaError either.
                _ => continue,
            };
            if !failures.contains(&failure) {
                failures.push(failure);
            }
        }
        Self { failures }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reports_decode_failures_once_without_mislabeling_network_errors() {
        let observation = MediaObservation::from_codes(&json!([0, 1, 2, 3, 4, 4, 3]));
        assert_eq!(
            serde_json::to_value(observation).unwrap(),
            json!({"failures":["decode","unsupported"]})
        );
        assert_eq!(
            serde_json::to_value(MediaObservation::from_codes(&json!([0, 1, 2]))).unwrap(),
            json!({"failures":[]})
        );
    }
}
