//! What Moss has to say: a line over the tracks that goes away by itself, and a
//! list of all of them for those who were not looking.

use std::collections::VecDeque;
use std::time::{Duration, Instant, SystemTime};

use gpui::SharedString;
use moss_project_session::Offer;
use moss_ui_kit::words;

use crate::presenters::wave_synth::with_pairs;

/// Long enough to read two sentences.
const PROBLEM_SHOWN_FOR: Duration = Duration::from_secs(9);
/// Good news is short, and lies over the tracks.
const NEWS_SHOWN_FOR: Duration = Duration::from_secs(4);
/// What the session says may be news or a problem, but problems need more words.
const READING_A_LETTER: Duration = Duration::from_millis(60);
/// From here on a character is a word or half of one, as in Chinese.
const FIRST_WIDE: char = '\u{2e80}';
const LETTERS_IN_A_WIDE_ONE: u32 = 3;
const KEPT: usize = 200;

#[derive(Clone, Debug)]
pub struct Notice {
    pub text: SharedString,
    /// Something went wrong, or was refused.
    pub is_problem: bool,
    pub offer: Option<Offer>,
    pub at: SystemTime,
}

impl Notice {
    /// To draw it. Chinese has no space between two names in quotes, so a line could only end
    /// inside of a name.
    pub fn with_breaks(&self) -> SharedString {
        match self.text.contains("、“") {
            true => self.text.replace("、“", "、\u{200b}“").into(),
            false => self.text.clone(),
        }
    }
}

#[derive(Default)]
pub struct Notices {
    /// The newest is the last.
    all: VecDeque<Notice>,
    /// The banner shows the newest one until then.
    until: Option<Instant>,
    /// How many have come since the list was last looked at.
    unread: usize,
}

impl Notices {
    /// Something that happened by itself.
    pub fn tell(&mut self, notice: impl Into<moss_project_session::Notice>) {
        self.add(notice.into(), false, &[]);
    }

    /// Why something did not work, and what to do.
    pub fn complain(&mut self, notice: impl Into<moss_project_session::Notice>) {
        self.add(notice.into(), true, &[]);
    }

    /// `labels` are what agents called their changes, see [`words::say_except`].
    pub fn add(
        &mut self,
        notice: moss_project_session::Notice,
        is_problem: bool,
        labels: &[String],
    ) {
        let moss_project_session::Notice { text, offer } = notice;
        let shown_for = match is_problem {
            true => PROBLEM_SHOWN_FOR,
            false => NEWS_SHOWN_FOR,
        };
        let text = words::say_except(&with_pairs(&text), labels);
        let letters = (text.chars()).map(|c| {
            if c < FIRST_WIDE {
                1
            } else {
                LETTERS_IN_A_WIDE_ONE
            }
        });
        let reading = READING_A_LETTER * letters.sum();
        self.until = Some(Instant::now() + shown_for.max(reading));
        let notice = Notice {
            text: text.into(),
            is_problem,
            offer,
            at: SystemTime::now(),
        };
        // Pressing a key again and again must not fill the list.
        match self.all.back_mut() {
            Some(last) if last.text == notice.text => *last = notice,
            _ => {
                self.all.push_back(notice);
                self.unread += 1;
            }
        }
        if self.all.len() > KEPT {
            self.all.pop_front();
        }
    }

    pub fn banner(&self) -> Option<&Notice> {
        self.until.and_then(|_| self.all.back())
    }

    /// Another alternative is open. What a button does to the song would be done there.
    pub fn song_changed(&mut self) {
        for notice in &mut self.all {
            notice.offer.take_if(|it| match it {
                Offer::Unfreeze(_) | Offer::FreezeAgain | Offer::UseMine(_) => true,
                Offer::MonitorAnyway | Offer::RestoreAlternative(_) => false,
            });
        }
    }

    pub fn dismiss(&mut self) -> bool {
        self.until.take().is_some()
    }

    /// Returns whether the banner has had its time just now.
    pub fn expire(&mut self) -> bool {
        self.until.is_some_and(|until| Instant::now() >= until) && self.dismiss()
    }

    pub fn newest_first(&self) -> impl Iterator<Item = &Notice> {
        self.all.iter().rev()
    }

    pub fn unread(&self) -> usize {
        self.unread
    }

    pub fn read(&mut self) {
        self.unread = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_can_end_between_two_names_in_quotes() {
        let mut notices = Notices::default();
        notices.tell("“Kit”、“Bass”和“Keys”已冻结。");
        let drawn = notices.banner().unwrap().with_breaks();
        assert_eq!(drawn.as_ref(), "“Kit”、\u{200b}“Bass”和“Keys”已冻结。");
        notices.tell("“Kit”, “Bass” and “Keys” are frozen.");
        let notice = notices.banner().unwrap();
        assert_eq!(notice.with_breaks(), notice.text);
    }

    #[test]
    fn a_banner_goes_away_but_stays_in_the_list() {
        let mut notices = Notices::default();
        assert!(notices.banner().is_none());
        notices.tell("Jo has joined.");
        notices.complain("Record something first.");
        notices.complain("Record something first.");
        assert!(notices.banner().unwrap().is_problem);
        assert!(!notices.expire());
        notices.until = Some(Instant::now());
        assert!(notices.expire() && !notices.expire());
        assert!(notices.banner().is_none());
        let texts: Vec<_> = notices.newest_first().map(|n| n.text.as_ref()).collect();
        assert_eq!(texts, ["Record something first.", "Jo has joined."]);
        assert_eq!(notices.unread(), 2);
        notices.read();
        assert_eq!(notices.unread(), 0);
    }

    #[test]
    fn a_button_that_edits_the_song_goes_away_with_its_alternative() {
        let mut notices = Notices::default();
        for offer in [Offer::UseMine(Vec::new()), Offer::MonitorAnyway] {
            let text = format!("{offer:?}");
            notices.tell(moss_project_session::Notice::offering(text, offer));
        }
        notices.song_changed();
        let offers: Vec<_> = notices.newest_first().map(|n| n.offer.clone()).collect();
        assert_eq!(offers, [Some(Offer::MonitorAnyway), None]);
    }

    #[test]
    fn a_long_notice_stays_long_enough_to_read_it() {
        let mut notices = Notices::default();
        let mut shown_for = |text: String| {
            notices.tell(text);
            notices.until.unwrap() - Instant::now()
        };
        assert!(shown_for("Jo has joined.".into()) <= NEWS_SHOWN_FOR);
        assert!(shown_for("a".repeat(160)) > Duration::from_secs(9));
        assert!(shown_for("好".repeat(60)) > Duration::from_secs(9));
    }

    #[test]
    fn the_list_does_not_grow_for_ever() {
        let mut notices = Notices::default();
        for number in 0..KEPT + 5 {
            notices.tell(number.to_string());
        }
        assert_eq!(notices.newest_first().count(), KEPT);
        assert_eq!(notices.newest_first().last().unwrap().text.as_ref(), "5");
    }
}
