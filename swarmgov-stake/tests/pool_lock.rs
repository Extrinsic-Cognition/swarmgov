//! "$POOL is unlocked all at once 5 years down the line").

use swarmgov_stake::{pool_lock_left, pool_unlocked, pool_unlocks_at, POOL_LOCK_YEARS};

/// 2026-11-22 16:49:00 UTC (date -u -r 1795366140)
const BORN: i64 = 1_795_366_140;
/// 2031-11-22 16:49:00 UTC
const FIVE_YEARS_ON: i64 = 1_953_132_540;

#[test]
fn the_lock_is_five_calendar_years() {
    assert_eq!(POOL_LOCK_YEARS, 5);
    assert_eq!(pool_unlocks_at(BORN), Some(FIVE_YEARS_ON));
    // one leap day lies between (Feb 29 2028): 5 * 365 + 1 days
    assert_eq!(FIVE_YEARS_ON - BORN, (5 * 365 + 1) * 86_400);
}

#[test]
fn all_at_once_never_a_second_early() {
    assert!(!pool_unlocked(BORN, BORN));
    assert!(!pool_unlocked(BORN, FIVE_YEARS_ON - 1));
    assert!(pool_unlocked(BORN, FIVE_YEARS_ON));
    assert!(pool_unlocked(BORN, FIVE_YEARS_ON + 86_400 * 3650));
    assert_eq!(pool_lock_left(BORN, BORN), Some((FIVE_YEARS_ON - BORN) as u64));
    assert_eq!(pool_lock_left(BORN, FIVE_YEARS_ON - 1), Some(1));
    assert_eq!(pool_lock_left(BORN, FIVE_YEARS_ON), Some(0));
    assert_eq!(pool_lock_left(BORN, i64::MAX), Some(0));
}

#[test]
fn a_leap_day_birth_never_unlocks_early() {
    // 2028-02-29 12:00:00 UTC; 2033 has no Feb 29, so the lock ends 2033-03-01 12:00:00 UTC, never Feb 28
    let born = 1_835_438_400;
    assert_eq!(pool_unlocks_at(born), Some(1_993_291_200));
    // 2032-02-29 06:00 UTC -> 2037-03-01 06:00 UTC
    assert_eq!(pool_unlocks_at(1_961_647_200), Some(2_119_500_000));
    // a Feb 28 birth stays Feb 28, even in a leap fifth year: 2027-02-28 -> 2032-02-28
    assert_eq!(pool_unlocks_at(1_803_816_000), Some(1_961_582_400));
}

#[test]
fn the_epoch_and_before_it() {
    assert_eq!(pool_unlocks_at(0), Some(157_766_400)); // 1970-01-01 -> 1975-01-01 (1972 leap)
    assert_eq!(pool_unlocks_at(-1), Some(157_766_399)); // 1969-12-31 23:59:59 -> 1974-12-31 23:59:59
}

#[test]
fn past_what_can_be_said_is_none() {
    assert_eq!(pool_unlocks_at(i64::MAX), None);
    assert!(!pool_unlocked(i64::MAX, i64::MAX));
    assert_eq!(pool_lock_left(i64::MAX, 0), None);
}
