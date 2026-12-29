#[path = "../../../src/team/attested.rs"]
mod attested;

mod cursor {
    include!("../../../src/team/cursor.rs");

    mod tests;
}

#[path = "../../../src/team/gate.rs"]
mod gate;

#[path = "../../../src/team/home.rs"]
mod home;

mod host;

mod ports {
    include!("../../../src/team/ports.rs");

    mod tests;
}

mod test_keys {
    include!("../../../src/team/test_keys.rs");

    mod tests;
}

mod watch {
    include!("../../../src/team/watch.rs");

    mod tests;
}

use gate::Gate;

mod tests;
