//! libcurl-impersonate brings a C++ runtime of its own. If parts of it take the place of Rust's, any panic ends the
//! process, and with it the caller's session.

use katik_net::http::Http;
use std::panic::{catch_unwind, resume_unwind};

#[test]
fn a_panic_can_be_caught_next_to_the_http_client() {
    assert!(Http::new().is_ok());
    assert!(catch_unwind(|| resume_unwind(Box::new("caught"))).is_err());
}
