use std::{net::TcpListener, time::Duration};

use super::super::host::egress::reachable;

#[test]
fn egress_probe_connects_in_process_and_fails_closed() {
    let budget = Duration::from_secs(2);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    assert!(
        reachable("127.0.0.1", port, budget),
        "an accepting address is reachable"
    );
    drop(listener);
    assert!(
        !reachable("127.0.0.1", port, budget),
        "a refused connection is not egress"
    );
    assert!(
        !reachable("unresolvable.invalid", 443, budget),
        "an unresolvable name is not egress"
    );
    assert!(
        !reachable("127.0.0.1", port, Duration::ZERO),
        "an exhausted budget is not egress"
    );
}
