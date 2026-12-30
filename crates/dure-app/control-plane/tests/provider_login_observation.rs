// Compile the private reader with its fixtures in a separate test program.
// The nested module keeps the library's test names for existing filters.
#[path = "../../provider-runtime/src/provider_login_observation.rs"]
mod observation;

// The listing tests supply a sign-in directly and don't call signed_out.
#[allow(dead_code)]
#[path = "../../provider-runtime/src/listed_sign_ins.rs"]
mod sign_ins;

mod listed_sign_ins {
    mod tests;
}

mod provider_login_observation {
    pub(crate) use crate::observation::{LoginSignedOutV1, StoredLoginV1};

    mod tests;
}
