//! The date and greeting on Home. The words change with the time of day and from day to day,
//! but stay put while Home is open.

use chrono::{DateTime, Datelike, Local, Timelike};

const QUESTIONS: [&str; 6] = [
    "Time to write?",
    "What's on your mind?",
    "Where were we?",
    "Shall we pick up the pen?",
    "What wants to be written?",
    "A fresh page, or an old friend?",
];

pub fn today() -> String {
    date(Local::now())
}

pub fn line() -> String {
    greeting(Local::now())
}

fn date(now: DateTime<Local>) -> String {
    now.format("%A, %B %-d").to_string()
}

fn greeting(now: DateTime<Local>) -> String {
    let hello = match now.hour() {
        5..=11 => "Good morning.",
        12..=16 => "Good afternoon.",
        17..=21 => "Good evening.",
        _ => "Up late?",
    };
    format!("{hello} {}", QUESTIONS[now.ordinal0() as usize % QUESTIONS.len()])
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(day: u32, hour: u32) -> DateTime<Local> {
        Local.with_ymd_and_hms(2026, 12, day, hour, 5, 0).unwrap()
    }

    #[test]
    fn the_date_and_greeting_follow_the_clock() {
        assert_eq!(date(at(3, 9)), "Thursday, December 3");
        for (hour, hello) in [(5, "Good morning."), (12, "Good afternoon."), (17, "Good evening."), (23, "Up late?"), (3, "Up late?")] {
            assert!(greeting(at(3, hour)).starts_with(hello));
        }
        assert_eq!(greeting(at(3, 6)), greeting(at(3, 11)));
        assert_ne!(greeting(at(3, 9)), greeting(at(4, 9)));
    }
}
