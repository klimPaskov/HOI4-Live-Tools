// The game clock: a signed hour count from a fixed epoch over a 365-day year without leap days.
// The epoch and the text hour convention (hours shown 1..=24) were measured on the current builds.
//
// The date gate. A read date is accepted only inside a calendar WINDOW of years:
// - CAMPAIGN (the default, and always in a campaign session): the verified base-game window
//   1936..=2000 (the 1.20.1 install's earliest start and its end date plus the verified
//   continuation span).
// - In a TESTING session the window of the LOADED GAME (5 Dec 2026: a mod starting centuries
//   before 1936 had every read refused as 'Outside verified campaign calendar'): the earliest of its
//   `NGame.START_DATE` and bookmark dates to the latest of its `NGame.END_DATE` and bookmark dates
//   plus the same continuation span the verified window allows past the base game's end date.
//   For the base game this is exactly the CAMPAIGN window. When the game's calendar cannot be read
//   from its files the CAMPAIGN window stays.
// A date outside the active window (a torn or impossible read: garbage, a pointer, a date before
// the game can start) always fails explicitly with `invalid_date`.
use crate::error::{Error, Result};
use serde::Serialize;
use std::path::Path;
const EPOCH: i64 = 43_800_000;
const HOURS_PER_DAY: i64 = 24;
const DAYS_PER_YEAR: i64 = 365;
/// Day of the year (0-based) on which each month begins, followed by the year's length.
/// Month `m` (1-based) covers days `MONTH_START[m - 1]..MONTH_START[m]`.
const MONTH_START: [i64; 13] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334, 365];
/// Number of days in month `m` (1..=12).
fn month_days(m: usize) -> i64 {
    MONTH_START[m] - MONTH_START[m - 1]
}
/// The base game's `NGame.END_DATE` year (1.20.1 `common/defines/00_defines.lua`).
const BASE_END_YEAR: i64 = 1949;
/// A window of calendar years a read date must fall in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    pub first_year: i64,
    pub last_year: i64,
    /// true: read from the loaded game's files; false: the verified campaign window.
    pub from_game: bool,
}
/// The verified base-game campaign window.
pub const CAMPAIGN: Window = Window {
    first_year: 1936,
    last_year: 2000,
    from_game: false,
};
impl Window {
    pub fn contains(&self, year: i64) -> bool {
        (self.first_year..=self.last_year).contains(&year)
    }
    fn refusal(&self) -> Error {
        if self.from_game {
            Error::new(
                "invalid_date",
                format!(
                    "Outside the loaded game's calendar {}..{} (its defines and bookmarks)",
                    self.first_year, self.last_year
                ),
            )
        } else {
            Error::new("invalid_date", "Outside verified campaign calendar")
        }
    }
}

/// The gate's state: whether this call runs in a testing session, and the loaded game's calendar
/// window once read from its files.
#[derive(Clone, Copy, Debug, Default)]
struct Gate {
    testing: bool,
    game: Option<Window>,
}
#[cfg(not(test))]
static ACTIVE: std::sync::RwLock<Gate> = std::sync::RwLock::new(Gate {
    testing: false,
    game: None,
});
#[cfg(test)]
thread_local! {
    // per test thread, so tests that set a game calendar never disturb each other
    static ACTIVE: std::cell::Cell<Gate> = const { std::cell::Cell::new(Gate { testing: false, game: None }) };
}
fn gate() -> Gate {
    #[cfg(not(test))]
    return *ACTIVE.read().unwrap_or_else(|p| p.into_inner());
    #[cfg(test)]
    return ACTIVE.with(|a| a.get());
}
fn update(f: impl FnOnce(&mut Gate)) {
    #[cfg(not(test))]
    f(&mut ACTIVE.write().unwrap_or_else(|p| p.into_inner()));
    #[cfg(test)]
    ACTIVE.with(|a| {
        let mut g = a.get();
        f(&mut g);
        a.set(g);
    });
}
/// The active window: the loaded game's in a testing session (once read), else the verified
/// campaign window.
pub fn window() -> Window {
    let g = gate();
    session_window(g.testing, g.game).unwrap_or(CAMPAIGN)
}
/// Set the session kind of the current call (true: testing).
pub fn set_testing(testing: bool) {
    update(|g| g.testing = testing);
}
/// Set (Some) or clear (None) the loaded game's calendar window.
pub fn set_game_window(w: Option<Window>) {
    update(|g| g.game = w);
}
/// Whether a day number (`year * 365 + day of year`, as the daily journals store it) lies in the
/// active window.
pub fn day_in_window(day: i64) -> bool {
    let w = window();
    (w.first_year * 365..(w.last_year + 1) * 365).contains(&day)
}
/// Whether a testing session still waits for the loaded game's calendar to be read.
pub fn wants_game_window() -> bool {
    let g = gate();
    g.testing && g.game.is_none()
}
/// The window for a session: a testing session follows the loaded game's calendar when it is
/// known; a campaign keeps the verified window (None: the campaign window). Pure.
pub fn session_window(testing: bool, game: Option<Window>) -> Option<Window> {
    if testing {
        game
    } else {
        None
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Date {
    pub raw: i32,
    pub year: i64,
    pub month: usize,
    pub day: i64,
    pub display_hour: i64,
    pub text: String,
}
/// Decode a read date inside the active window.
pub fn decode(raw: i32) -> Result<Date> {
    decode_in(raw, window())
}
pub fn decode_in(raw: i32, window: Window) -> Result<Date> {
    let since_epoch = i64::from(raw) - EPOCH;
    let days = since_epoch.div_euclid(HOURS_PER_DAY);
    let display_hour = since_epoch.rem_euclid(HOURS_PER_DAY) + 1;
    let year = days.div_euclid(DAYS_PER_YEAR);
    if !window.contains(year) {
        return Err(window.refusal());
    }
    let day_of_year = days.rem_euclid(DAYS_PER_YEAR);
    // The month is the last one whose first day is not after `day_of_year`.
    let month = MONTH_START[..12].partition_point(|&first| first <= day_of_year);
    let day = day_of_year - MONTH_START[month - 1] + 1;
    Ok(Date {
        raw,
        year,
        month,
        day,
        display_hour,
        text: format!("{year:04}.{month:02}.{day:02}.{display_hour:02}"),
    })
}
/// Encode a date inside the active window.
pub fn encode(year: i64, month: usize, day: i64) -> Result<i32> {
    encode_in(year, month, day, window())
}
pub fn encode_in(year: i64, month: usize, day: i64, window: Window) -> Result<i32> {
    if !window.contains(year)
        || !(1..=12).contains(&month)
        || !(1..=month_days(month)).contains(&day)
    {
        return Err(Error::new(
            "invalid_date",
            if window.from_game {
                "Expected a date in the loaded game's 365-day calendar"
            } else {
                "Expected a date in the verified 365-day calendar"
            },
        ));
    }
    let days = year * DAYS_PER_YEAR + MONTH_START[month - 1] + (day - 1);
    Ok((EPOCH + days * HOURS_PER_DAY) as i32)
}

/// Year of a Clausewitz date text ("1936.1.1.12", "1612.01.01"); None when not a date.
fn date_year(text: &str) -> Option<i64> {
    let t = text.trim().trim_matches('"');
    let mut parts = t.split('.');
    let year = parts.next()?.trim().parse::<i64>().ok()?;
    let month = parts.next()?.trim().parse::<i64>().ok()?;
    let day = parts.next()?.trim().parse::<i64>().ok()?;
    ((1..=12).contains(&month) && (1..=31).contains(&day) && year >= 0).then_some(year)
}
/// `key = value` assignments on the lines of `text` whose key, after the last `.`, is exactly
/// `name` (`START_DATE = "1936.1.1.12"`, `NDefines.NGame.START_DATE = "1612.1.1.12"`); comments
/// (`--` in Lua, `#` in game script) removed.
fn assignments<'a>(text: &'a str, name: &str, comment: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.split(comment).next().unwrap_or("");
        // several assignments may share a line (`NGame = { START_DATE = "..." END_DATE = "..." }`)
        let mut rest = line;
        while let Some(eq) = rest.find('=') {
            let key = rest[..eq]
                .trim_end()
                .rsplit(|c: char| c.is_whitespace() || c == '{' || c == ',')
                .next()
                .unwrap_or("");
            let key = key.rsplit('.').next().unwrap_or("");
            let after = rest[eq + 1..].trim_start();
            let end = if let Some(quoted) = after.strip_prefix('"') {
                quoted.find('"').map_or(after.len(), |i| i + 2)
            } else {
                after
                    .find(|c: char| c.is_whitespace() || c == ',' || c == '}')
                    .unwrap_or(after.len())
            };
            if key == name {
                out.push(&after[..end]);
            }
            rest = &after[end..];
        }
    }
    out
}
/// The calendar window of game content: `defines` are the `common/defines/*.lua` texts in the
/// game's load order (file name order: a later assignment wins), `bookmarks` the
/// `common/bookmarks/*.txt` texts. None when no start date is declared. Pure.
pub fn content_window_of(defines: &[String], bookmarks: &[String]) -> Option<Window> {
    let last = |name: &str| {
        defines
            .iter()
            .flat_map(|t| assignments(t, name, "--"))
            .filter_map(date_year)
            .next_back()
    };
    let (start, end) = (last("START_DATE"), last("END_DATE"));
    let marks: Vec<i64> = bookmarks
        .iter()
        .flat_map(|t| assignments(t, "date", "#"))
        .filter_map(date_year)
        .collect();
    let first = start.into_iter().chain(marks.iter().copied()).min()?;
    let latest = end
        .into_iter()
        .chain(start)
        .chain(marks.iter().copied())
        .max()?;
    // the verified window's own span past the base game's end date (play goes on after it)
    let continuation = CAMPAIGN.last_year - BASE_END_YEAR;
    Some(Window {
        first_year: first,
        last_year: latest + continuation,
        from_game: true,
    })
}
/// The calendar window of a content folder (the install, or the merged mod view).
pub fn content_window(dir: &Path) -> Option<Window> {
    let read = |sub: &str, ext: &str| -> Vec<String> {
        let mut files: Vec<_> = std::fs::read_dir(dir.join(sub))
            .map(|d| {
                d.flatten()
                    .map(|e| e.path())
                    .filter(|p| p.extension().is_some_and(|x| x == ext))
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        files
            .iter()
            .filter_map(|p| std::fs::read(p).ok())
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .collect()
    };
    content_window_of(
        &read("common/defines", "lua"),
        &read("common/bookmarks", "txt"),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actual_initial_clock() {
        assert_eq!(decode(60_759_371).unwrap().text, "1936.01.01.12");
    }
    #[test]
    fn every_day_of_a_year_round_trips_and_follows_the_last() {
        let lengths = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
        let mut previous = encode(1939, 1, 1).unwrap() - 24;
        for (index, length) in lengths.into_iter().enumerate() {
            let month = index + 1;
            assert_eq!(month_days(month), length);
            for day in 1..=length {
                let raw = encode(1939, month, day).unwrap();
                assert_eq!(raw - previous, 24);
                previous = raw;
                let date = decode(raw + 23).unwrap();
                assert_eq!((date.year, date.month, date.day), (1939, month, day));
                assert_eq!(date.text, format!("1939.{month:02}.{day:02}.24"));
            }
            assert!(encode(1939, month, length + 1).is_err());
        }
        assert_eq!(decode(previous + 24).unwrap().text, "1940.01.01.01");
    }
    #[test]
    fn calendar_boundaries() {
        assert!(encode(1936, 2, 29).is_err());
        assert!(encode(1936, 0, 1).is_err());
        assert!(encode(1936, 13, 1).is_err());
        assert!(encode(1935, 12, 31).is_err());
        assert_eq!(
            decode(encode(1936, 3, 1).unwrap() - 1).unwrap().text,
            "1936.02.28.24"
        );
        assert_eq!(
            decode(encode(1937, 1, 1).unwrap() - 1).unwrap().text,
            "1936.12.31.24"
        );
    }

    fn game_1748() -> Window {
        content_window_of(
            &["NDefines.NGame.START_DATE = \"1748.1.1.12\"\nNDefines.NGame.END_DATE = \"1800.1.1.1\"\n".into()],
            &["bookmarks = {\n bookmark = {\n  name = \"E244\"\n  date = 1748.1.1.12\n }\n}\n".into()],
        )
        .unwrap()
    }
    #[test]
    fn base_game_files_give_exactly_the_verified_window() {
        // 1.20.1 common/defines/00_defines.lua and both bookmarks (the tension define must not count)
        let defines = "NDefines = {\n\nNGame = {\n\tSTART_DATE = \"1936.1.1.12\",\n\tEND_DATE = \"1949.1.1.1\",\n\tTENSION_TIME_SCALE_START_DATE = \"1900.1.1.12\",\t-- note\n".to_string();
        let marks = vec![
            "bookmarks = {\n\tbookmark = {\n\t\tname = \"BLITZKRIEG_NAME\"\n\t\tdate = 1939.8.14.12\n".to_string(),
            "bookmarks = {\n\tbookmark = {\n\t\tdate = 1936.1.1.12 # start\n".to_string(),
        ];
        let w = content_window_of(&[defines], &marks).unwrap();
        assert_eq!(
            (w.first_year, w.last_year),
            (CAMPAIGN.first_year, CAMPAIGN.last_year)
        );
    }
    #[test]
    fn a_content_folder_is_read_in_file_name_order() {
        let dir = std::env::temp_dir().join(format!("e244-calendar-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("common/defines")).unwrap();
        std::fs::create_dir_all(dir.join("common/bookmarks")).unwrap();
        let w = |p: &str, t: &str| std::fs::write(dir.join(p), t).unwrap();
        w(
            "common/defines/00_defines.lua",
            "NDefines = {\nNGame = {\n\tSTART_DATE = \"1936.1.1.12\",\n\tEND_DATE = \"1949.1.1.1\",\n",
        );
        w(
            "common/defines/zz_e244_calendar.lua",
            "NDefines.NGame.START_DATE = \"1748.1.1.12\"\n",
        );
        w("common/defines/notes.txt", "START_DATE = \"1000.1.1.1\"\n");
        w(
            "common/bookmarks/the_gathering_storm.txt",
            "bookmarks = {\n\tbookmark = {\n\t\tdate = 1748.1.1.12\n\t}\n}\n",
        );
        let got = content_window(&dir).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            (got.first_year, got.last_year, got.from_game),
            (1748, 2000, true)
        );
        assert_eq!(content_window(&dir), None);
    }
    #[test]
    fn a_later_defines_file_overrides_the_start_date() {
        let base =
            "NGame = {\n START_DATE = \"1936.1.1.12\",\n END_DATE = \"1949.1.1.1\",\n".to_string();
        let modded = "NDefines.NGame.START_DATE = \"1748.1.1.12\" -- the mod\n".to_string();
        let w = content_window_of(&[base, modded], &[]).unwrap();
        assert_eq!(w.first_year, 1748);
        assert!(w.from_game);
        assert_eq!(content_window_of(&[], &[]), None);
    }
    #[test]
    fn a_1748_date_passes_in_a_testing_session_of_a_1748_game() {
        let raw = encode_in(1748, 1, 1, game_1748()).unwrap() + 11;
        // the base-game window refuses it (a total conversion's start, 4 Dec)
        assert!(decode(raw)
            .unwrap_err()
            .to_string()
            .contains("Outside verified campaign calendar"));
        set_testing(true);
        set_game_window(Some(game_1748()));
        assert_eq!(decode(raw).unwrap().text, "1748.01.01.12");
        assert_eq!(
            encode(1748, 3, 1).unwrap(),
            encode_in(1748, 3, 1, game_1748()).unwrap()
        );
        set_game_window(None);
        assert!(decode(raw).is_err());
    }
    #[test]
    fn torn_or_impossible_reads_still_fail_in_a_testing_session() {
        set_testing(true);
        set_game_window(Some(game_1748()));
        let start = encode(1748, 1, 1).unwrap();
        // garbage words, a pointer's low half, a date before the game can start, far future
        for raw in [
            0,
            -1,
            i32::MIN,
            i32::MAX,
            0x7fff_1234,
            start - 1,
            60_759_371 + 200 * 8760,
        ] {
            let e = decode(raw).unwrap_err();
            assert_eq!(e.code, "invalid_date", "{raw}");
            assert!(
                e.to_string().contains("loaded game's calendar 1748.."),
                "{e}"
            );
        }
        set_game_window(None);
    }
    /// Encodes any year (to build raw words for the gate tests).
    const ANY: Window = Window {
        first_year: 0,
        last_year: 9999,
        from_game: false,
    };
    #[test]
    fn a_campaign_keeps_the_verified_window_whatever_the_game_declares() {
        // a campaign session never takes the game's window
        assert_eq!(session_window(false, Some(game_1748())), None);
        set_testing(false);
        set_game_window(Some(game_1748()));
        assert!(decode(encode_in(1748, 1, 1, game_1748()).unwrap()).is_err());
        // a base-game campaign read outside its bookmark still fails
        assert!(decode(encode_in(1935, 12, 31, ANY).unwrap()).is_err());
        assert!(decode(encode_in(2001, 1, 1, ANY).unwrap()).is_err());
        assert_eq!(decode(60_759_371).unwrap().text, "1936.01.01.12");
        // and a testing session on the base game is exactly as strict
        let base = content_window_of(
            &["NGame = { START_DATE = \"1936.1.1.12\" END_DATE = \"1949.1.1.1\" }".into()],
            &[],
        )
        .unwrap();
        set_testing(true);
        set_game_window(Some(base));
        assert!(decode(encode_in(1935, 12, 31, ANY).unwrap()).is_err());
        assert!(decode(60_759_371).is_ok());
        set_game_window(None);
    }
}
