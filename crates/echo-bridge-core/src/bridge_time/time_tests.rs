//! T0 correction rules.
use super::corrected;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn at(unix_ms: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(unix_ms)
}

#[test]
fn time_uses_the_measured_time_only_while_the_system_clock_is_off_by_seconds() {
    let system = at(1_000_000_000);
    assert_eq!(corrected(system, None), system);
    // Network time 17.5 h ahead of, then behind, the system clock.
    assert_eq!(corrected(system, Some(1_063_000_000)), at(1_063_000_000));
    assert_eq!(corrected(system, Some(937_000_000)), at(937_000_000));
    assert_eq!(corrected(system, Some(1_000_002_001)), at(1_000_002_001));
    // Within two seconds the system clock is right, also once root has set it mid-run.
    for reference in [1_000_002_000, 999_998_000, 1_000_000_000] {
        assert_eq!(corrected(system, Some(reference)), system);
    }
    assert_eq!(corrected(system, Some(-5)), system);
}
