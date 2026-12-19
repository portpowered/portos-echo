/// A failing exchange waits 1 s, doubling to a one-minute cap for as long
/// as it fails: the schedule `Attempts::backoff` gave before A7.
#[test]
fn exchange_retry_waits_one_second_doubling_to_a_minute() {
    let mut failures = super::Attempts::default();
    let mut backoff = super::EXCHANGE_BACKOFF;
    let delays: Vec<_> = (0..200)
        .map(|_| {
            failures.failed("server_error");
            let delay = backoff.next_delay();
            assert_eq!(delay, failures.backoff());
            delay.as_secs()
        })
        .collect();
    assert_eq!(delays[..8], [1, 2, 4, 8, 16, 32, 60, 60]);
    assert!(delays[8..].iter().all(|&delay| delay == 60));
}
