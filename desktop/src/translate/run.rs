//! One run over a page: read a part, translate it, write it, until nothing is
//! left. What it speaks to is a trait, so every way it can end is tested
//! without a page or a service.

use std::future::Future;
use std::time::Duration;

use zephium_engine::{TranslateOp, TranslateRefusal, TranslateReply};
use zephium_translate::{Limits, Segment, TranslateError};

use super::session::{Reason, Start};

/// The most characters one run sends.
const CEILING: usize = 200_000;
const MOVING_WAIT: Duration = Duration::from_millis(500);
const MOVING_TRIES: usize = 10;
/// When a finished page is looked over again for text that came late.
pub(super) const SWEEPS: [Duration; 2] = [Duration::from_millis(1500), Duration::from_millis(2500)];

/// The page and the service of one run.
pub(super) trait Work: Sync {
    /// `None` when the run is over: the person chose something else.
    fn page(
        &self,
        op: TranslateOp,
    ) -> impl Future<Output = Option<Result<TranslateReply, TranslateRefusal>>> + Send;

    /// Translations for the segments, as many as it could make, and why the
    /// rest is missing. Each part is handed to `write` as soon as it is there.
    fn translate(
        &self,
        segments: Vec<Segment>,
        write: &mut Vec<Segment>,
    ) -> impl Future<Output = Result<(), TranslateError>> + Send;

    /// Whether the tab came into sight since the last call.
    fn came_back(&self) -> bool;

    fn limits(&self) -> Limits;

    fn rtl(&self) -> bool;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum End {
    Done,
    /// A newer choice took over.
    Over,
    /// The document is gone.
    Gone,
    /// The tab went out of sight.
    Hidden,
    Short(Reason),
}

/// A copy to ask with again; texts are written once and never again.
fn again(op: &TranslateOp) -> Option<TranslateOp> {
    Some(match op {
        TranslateOp::Probe => TranslateOp::Probe,
        TranslateOp::Collect {
            restart,
            items,
            chars,
        } => TranslateOp::Collect {
            restart: *restart,
            items: *items,
            chars: *chars,
        },
        TranslateOp::Show { translated } => TranslateOp::Show {
            translated: *translated,
        },
        TranslateOp::Apply { items, rtl } => TranslateOp::Apply {
            items: items.clone(),
            rtl: *rtl,
        },
    })
}

/// Asks the page, patiently while it may be leaving.
pub(super) async fn ask(work: &impl Work, op: TranslateOp) -> Result<TranslateReply, End> {
    let (mut moving, mut failed) = (0, false);
    loop {
        let copy = again(&op).ok_or(End::Over)?;
        let refusal = match work.page(copy).await.ok_or(End::Over)? {
            Ok(reply) => return Ok(reply),
            Err(refusal) => refusal,
        };
        match refusal {
            TranslateRefusal::Gone => return Err(End::Gone),
            TranslateRefusal::Hidden if work.came_back() => {}
            TranslateRefusal::Hidden => return Err(End::Hidden),
            TranslateRefusal::Moving if moving < MOVING_TRIES => {
                moving += 1;
                tokio::time::sleep(MOVING_WAIT).await;
            }
            TranslateRefusal::Script if !failed => failed = true,
            TranslateRefusal::Moving | TranslateRefusal::Script | TranslateRefusal::Unavailable => {
                return Err(End::Short(Reason::Page))
            }
        }
    }
}

/// Translates what the page shows. `sent` counts what the run has sent, over
/// all of its passes; `wrote` whether anything reached the page.
pub(super) async fn pass(work: &impl Work, sent: &mut usize, wrote: &mut bool) -> End {
    let limits = work.limits();
    let (mut restart, mut parts) = (true, 1);
    loop {
        // What is in view first and alone, then two requests' worth.
        let op = TranslateOp::Collect {
            restart,
            items: u32::try_from(limits.items * parts).unwrap_or(u32::MAX),
            chars: u32::try_from(limits.chars * parts).unwrap_or(u32::MAX),
        };
        let (items, more) = match ask(work, op).await {
            Ok(TranslateReply::Collected { items, more }) => (items, more),
            Ok(_) => return End::Short(Reason::Page),
            Err(end) => return end,
        };
        (restart, parts) = (false, 2);
        *sent += items
            .iter()
            .map(|(_, text)| text.chars().count())
            .sum::<usize>();
        let segments = items
            .into_iter()
            .map(|(id, text)| Segment { id, text })
            .collect::<Vec<_>>();
        if !segments.is_empty() {
            let mut ready = Vec::new();
            let made = work.translate(segments, &mut ready).await;
            if !ready.is_empty() {
                let op = TranslateOp::Apply {
                    items: ready.into_iter().map(|done| (done.id, done.text)).collect(),
                    rtl: work.rtl(),
                };
                match ask(work, op).await {
                    Ok(TranslateReply::Applied(count)) => *wrote |= count > 0,
                    Ok(_) => return End::Short(Reason::Page),
                    Err(end) => return end,
                }
            }
            if let Err(error) = made {
                return End::Short(Reason::Service(error));
            }
        }
        if !more {
            return End::Done;
        }
        if *sent >= CEILING {
            return End::Short(Reason::Long);
        }
    }
}

/// Prepares the page for a run.
pub(super) async fn begin(work: &impl Work, start: Start) -> Result<(), End> {
    ask(
        work,
        TranslateOp::Show {
            translated: start == Start::Resume,
        },
    )
    .await
    .map(drop)
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use super::*;

    /// A page and a service that follow a script.
    #[derive(Default)]
    struct Fake {
        page: Mutex<VecDeque<Option<Result<TranslateReply, TranslateRefusal>>>>,
        asked: Mutex<Vec<String>>,
        back: Mutex<VecDeque<bool>>,
        fails: Option<TranslateError>,
    }

    impl Fake {
        fn new(page: Vec<Option<Result<TranslateReply, TranslateRefusal>>>) -> Self {
            Self {
                page: Mutex::new(page.into()),
                ..Self::default()
            }
        }

        fn asked(&self) -> Vec<String> {
            self.asked.lock().unwrap().clone()
        }
    }

    impl Work for Fake {
        async fn page(&self, op: TranslateOp) -> Option<Result<TranslateReply, TranslateRefusal>> {
            self.asked.lock().unwrap().push(match op {
                TranslateOp::Probe => "probe".into(),
                TranslateOp::Collect { restart, items, .. } => format!("collect {restart} {items}"),
                TranslateOp::Apply { items, rtl } => format!("apply {items:?} {rtl}"),
                TranslateOp::Show { translated } => format!("show {translated}"),
            });
            self.page
                .lock()
                .unwrap()
                .pop_front()
                .expect("asked too often")
        }

        async fn translate(
            &self,
            segments: Vec<Segment>,
            write: &mut Vec<Segment>,
        ) -> Result<(), TranslateError> {
            let keep = if self.fails.is_some() { 1 } else { usize::MAX };
            write.extend(segments.into_iter().take(keep).map(|segment| Segment {
                text: segment.text.to_uppercase(),
                ..segment
            }));
            self.fails.map_or(Ok(()), Err)
        }

        fn came_back(&self) -> bool {
            self.back.lock().unwrap().pop_front().unwrap_or(false)
        }

        fn limits(&self) -> Limits {
            Limits {
                items: 10,
                chars: 100,
                bytes: 1000,
            }
        }

        fn rtl(&self) -> bool {
            false
        }
    }

    fn collected(
        items: &[(u32, &str)],
        more: bool,
    ) -> Option<Result<TranslateReply, TranslateRefusal>> {
        Some(Ok(TranslateReply::Collected {
            items: items
                .iter()
                .map(|(id, text)| (*id, (*text).to_owned()))
                .collect(),
            more,
        }))
    }

    fn applied(count: u32) -> Option<Result<TranslateReply, TranslateRefusal>> {
        Some(Ok(TranslateReply::Applied(count)))
    }

    async fn run(fake: &Fake) -> (End, usize, bool) {
        let (mut sent, mut wrote) = (0, false);
        let end = pass(fake, &mut sent, &mut wrote).await;
        (end, sent, wrote)
    }

    #[tokio::test]
    async fn a_page_is_read_and_written_until_nothing_is_left() {
        let fake = Fake::new(vec![
            collected(&[(1, "a"), (2, "bc")], true),
            applied(2),
            collected(&[(3, "d")], false),
            applied(1),
        ]);
        assert_eq!(run(&fake).await, (End::Done, 4, true));
        assert_eq!(
            fake.asked(),
            [
                "collect true 10",
                "apply [(1, \"A\"), (2, \"BC\")] false",
                "collect false 20",
                "apply [(3, \"D\")] false"
            ]
        );
    }

    #[tokio::test]
    async fn an_empty_page_ends_with_nothing_sent() {
        let fake = Fake::new(vec![collected(&[], false)]);
        assert_eq!(run(&fake).await, (End::Done, 0, false));
    }

    #[tokio::test]
    async fn a_newer_choice_or_a_new_document_stops_it_before_it_writes() {
        let fake = Fake::new(vec![collected(&[(1, "a")], true), None]);
        assert_eq!(run(&fake).await, (End::Over, 1, false));
        let fake = Fake::new(vec![
            collected(&[(1, "a")], true),
            Some(Err(TranslateRefusal::Gone)),
        ]);
        assert_eq!(run(&fake).await, (End::Gone, 1, false));
    }

    #[tokio::test(start_paused = true)]
    async fn a_link_that_became_a_download_only_delays_it() {
        let moving = || Some(Err(TranslateRefusal::Moving));
        let fake = Fake::new(vec![
            moving(),
            moving(),
            collected(&[(1, "a")], false),
            moving(),
            applied(1),
        ]);
        assert_eq!(run(&fake).await, (End::Done, 1, true));
        let fake = Fake::new((0..=MOVING_TRIES).map(|_| moving()).collect());
        assert_eq!(run(&fake).await.0, End::Short(Reason::Page));
    }

    #[tokio::test]
    async fn out_of_sight_it_waits_unless_the_tab_is_back_already() {
        let hidden = || Some(Err(TranslateRefusal::Hidden));
        let fake = Fake::new(vec![hidden()]);
        assert_eq!(run(&fake).await.0, End::Hidden);
        let fake = Fake::new(vec![hidden(), collected(&[], false)]);
        fake.back.lock().unwrap().push_back(true);
        assert_eq!(run(&fake).await.0, End::Done);
    }

    #[tokio::test]
    async fn a_script_that_fails_gets_one_more_try() {
        let script = || Some(Err(TranslateRefusal::Script));
        let fake = Fake::new(vec![script(), collected(&[], false)]);
        assert_eq!(run(&fake).await.0, End::Done);
        let fake = Fake::new(vec![script(), script()]);
        assert_eq!(run(&fake).await.0, End::Short(Reason::Page));
        let fake = Fake::new(vec![Some(Err(TranslateRefusal::Unavailable))]);
        assert_eq!(run(&fake).await.0, End::Short(Reason::Page));
    }

    #[tokio::test]
    async fn what_was_made_before_a_service_failed_is_kept() {
        let mut fake = Fake::new(vec![collected(&[(1, "a"), (2, "b")], true), applied(1)]);
        fake.fails = Some(TranslateError::Quota);
        assert_eq!(
            run(&fake).await,
            (End::Short(Reason::Service(TranslateError::Quota)), 2, true)
        );
        assert_eq!(fake.asked()[1], "apply [(1, \"A\")] false");
    }

    #[tokio::test]
    async fn a_very_long_page_stops_at_the_ceiling() {
        let long = "x".repeat(CEILING / 2);
        let fake = Fake::new(vec![
            collected(&[(1, &long)], true),
            applied(1),
            collected(&[(2, &long)], true),
            applied(1),
        ]);
        assert_eq!(run(&fake).await, (End::Short(Reason::Long), CEILING, true));
    }

    #[tokio::test]
    async fn another_language_starts_from_the_pages_own_text() {
        for (start, asked) in [(Start::Afresh, "show false"), (Start::Resume, "show true")] {
            let fake = Fake::new(vec![Some(Ok(TranslateReply::Shown))]);
            assert_eq!(begin(&fake, start).await, Ok(()));
            assert_eq!(fake.asked(), [asked]);
        }
    }
}
