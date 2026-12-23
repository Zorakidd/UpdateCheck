//! Night light's schedule, "Schedule night light" in Settings. Windows keeps it for each account in a binary value,
//! and drops a new one whose time isn't newer than the one stored. So putting old bytes back would do nothing, and
//! the switch is written anew each way. The hours, the color and all else in the value stay as they are.
//!
//! What Windows 11 writes:
//!
//! ```text
//! 43 42 01 00 0A 02 01 00 2A 06 <seconds since 1970> 2A 2B 0E <length>
//!     43 42 01 00 [02 01] [C2 0A 00] CA 14 <from> CA 1E <to> … 00
//! 00 00 00
//! ```
//!
//! `02 01` is there while the schedule is on, and `C2 0A 00` while it goes by set hours rather than the sun. The
//! seconds are a number of 7 bits in each byte, the lowest first. A value of any other form is left alone, and none
//! is made where there is none, as on a PC where Night light was never used: that is for Settings to do.

use std::io;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::system::{self, Hive, RegData};

pub const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\CloudStore\Store\DefaultAccount\Current\default$windows.data.bluelightreduction.settings\windows.data.bluelightreduction.settings";
const VALUE: &str = "Data";

const HEAD: &[u8] = &[0x43, 0x42, 0x01, 0x00, 0x0A, 0x02, 0x01, 0x00, 0x2A, 0x06];
const BODY: &[u8] = &[0x2A, 0x2B, 0x0E];
const INNER: &[u8] = &[0x43, 0x42, 0x01, 0x00];
const TAIL: &[u8] = &[0x00, 0x00, 0x00];
const ON: &[u8] = &[0x02, 0x01];
const SET_HOURS: &[u8] = &[0xC2, 0x0A, 0x00];
const FROM: &[u8] = &[0xCA, 0x14];

/// Whether Night light comes on by its schedule. None where Windows keeps no value of the form this app knows.
pub fn scheduled() -> Option<bool> {
    scheduled_in(KEY)
}

/// Turns the schedule on or off.
pub fn schedule(on: bool) -> io::Result<()> {
    schedule_in(KEY, on)
}

fn scheduled_in(key: &str) -> Option<bool> {
    Some(Plan::read(&system::reg_binary(Hive::CurrentUser, key, VALUE)?)?.on)
}

fn schedule_in(key: &str, on: bool) -> io::Result<()> {
    let stored = system::reg_binary(Hive::CurrentUser, key, VALUE);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs());
    let next = stored.as_deref().and_then(Plan::read).and_then(|plan| plan.switched(on, now));
    let next = next.ok_or_else(|| io::Error::other("Night light's settings aren't in a form this app knows"))?;
    system::create_reg_data(Hive::CurrentUser, key, VALUE, &RegData::binary(&next))
}

/// What the value says.
#[derive(Debug, PartialEq, Eq)]
struct Plan<'a> {
    /// When it was written, in seconds since 1970.
    written: u64,
    on: bool,
    /// What comes after the switch, down to its last zero.
    rest: &'a [u8],
}

impl Plan<'_> {
    fn read(data: &[u8]) -> Option<Plan<'_>> {
        let (written, data) = take_number(data.strip_prefix(HEAD)?)?;
        let (&length, data) = data.strip_prefix(BODY)?.split_first()?;
        let (inner, tail) = data.split_at_checked(length.into())?;
        let inner = inner.strip_prefix(INNER)?;
        let (on, rest) = inner.strip_prefix(ON).map_or((false, inner), |rest| (true, rest));
        let known = rest.strip_prefix(SET_HOURS).unwrap_or(rest).starts_with(FROM) && rest.ends_with(&[0]);
        (known && tail == TAIL).then_some(Plan { written, on, rest })
    }

    /// The value with the schedule on or off, newer than this one.
    fn switched(&self, on: bool, now: u64) -> Option<Vec<u8>> {
        let inner = [INNER, if on { ON } else { &[] }, self.rest].concat();
        let mut data = HEAD.to_vec();
        push_number(&mut data, now.max(self.written + 1));
        data.extend_from_slice(BODY);
        // One byte holds the length up to 127.
        data.push(u8::try_from(inner.len()).ok().filter(|length| *length < 0x80)?);
        data.extend_from_slice(&inner);
        data.extend_from_slice(TAIL);
        Some(data)
    }
}

fn take_number(data: &[u8]) -> Option<(u64, &[u8])> {
    let mut number = 0;
    // Five bytes hold 35 bits, which is enough for the next thousand years.
    for (index, byte) in data.iter().enumerate().take(5) {
        number |= u64::from(byte & 0x7F) << (7 * index);
        if byte & 0x80 == 0 {
            return Some((number, &data[index + 1..]));
        }
    }
    None
}

fn push_number(data: &mut Vec<u8>, mut number: u64) {
    while number >= 0x80 {
        data.push(number as u8 | 0x80);
        number >>= 7;
    }
    data.push(number as u8);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::TestKey;

    /// As Windows wrote it, with the schedule on from 21:00 to 9:00.
    const SCHEDULED: &str = "43 42 01 00 0A 02 01 00 2A 06 85 CC A7 D9 06 2A 2B 0E 23 43 42 01 00 02 01 CA 14 0E 15 00 \
                             CA 1E 0E 09 00 CF 28 D6 39 CA 32 0E 13 2E 31 00 CA 3C 0E 07 2E 02 00 00 00 00 00";
    const WRITTEN: u64 = 1_797_907_973;

    fn bytes(text: &str) -> Vec<u8> {
        text.split_whitespace().map(|byte| u8::from_str_radix(byte, 16).unwrap()).collect()
    }

    #[test]
    fn only_the_switch_and_the_time_change() {
        let on = bytes(SCHEDULED);
        let plan = Plan::read(&on).unwrap();
        assert_eq!((plan.on, plan.written), (true, WRITTEN));
        // The next second, as the clock says no later time than the value does.
        let off = plan.switched(false, 0).unwrap();
        let without = SCHEDULED.replace("0E 23 43 42 01 00 02 01", "0E 21 43 42 01 00").replace("85 CC", "86 CC");
        assert_eq!(off, bytes(&without));

        let read = Plan::read(&off).unwrap();
        assert_eq!((read.on, read.written, read.rest), (false, WRITTEN + 1, plan.rest));
        let later = WRITTEN + 100_000;
        let again = read.switched(true, later).unwrap();
        assert_eq!(Plan::read(&again), Some(Plan { written: later, on: true, rest: plan.rest }));
        assert_eq!(read.switched(true, WRITTEN).unwrap().len(), on.len());
    }

    #[test]
    fn a_value_of_another_form_is_left_alone() {
        let good = bytes(SCHEDULED);
        assert!(
            Plan::read(&bytes(&SCHEDULED.replace("02 01 CA 14", "C2 0A 00 CA 14").replace("0E 23", "0E 24"))).is_some()
        );
        for length in 0..good.len() {
            assert_eq!(Plan::read(&good[..length]), None, "cut off after {length}");
        }
        for (from, to) in
            [("43 42 01 00 0A", "43 42 02 00 0A"), ("CA 14", "CB 14"), ("0E 23", "0E 22"), ("0E 23", "0E 24")]
        {
            assert_eq!(Plan::read(&bytes(&SCHEDULED.replacen(from, to, 1))), None, "{to}");
        }

        let key = TestKey::new("night-light");
        assert_eq!(scheduled_in(&key), None);
        assert!(schedule_in(&key, true).is_err(), "there is nothing to go by");
        system::create_reg_binary(Hive::CurrentUser, &key, VALUE, &[1, 2, 3]).unwrap();
        assert!(schedule_in(&key, true).is_err());
        assert_eq!(system::reg_binary(Hive::CurrentUser, &key, VALUE), Some(vec![1, 2, 3]));
    }

    #[test]
    fn the_schedule_is_switched_in_the_registry() {
        let key = TestKey::new("night-light-switch");
        system::create_reg_binary(Hive::CurrentUser, &key, VALUE, &bytes(SCHEDULED)).unwrap();
        assert_eq!(scheduled_in(&key), Some(true));
        for on in [false, true] {
            schedule_in(&key, on).unwrap();
            assert_eq!(scheduled_in(&key), Some(on));
        }
    }

    /// Looks at the real setting and prints it: cargo nextest run --run-ignored only look_at_this_pcs_night_light --no-capture
    #[test]
    #[ignore]
    fn look_at_this_pcs_night_light() {
        println!("schedule on: {:?}", scheduled());
    }
}
