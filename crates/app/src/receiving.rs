//! 급여·부가세·원장이 함께 쓰는 '위하고에서 받기'의 기다림과 공통 소식 처리. [EXT-D11]

use std::time::{Duration, Instant};

use crate::payroll_link::{Event, Link};

#[derive(Clone, Copy, Debug)]
struct Limits {
    /// 받기가 시작될 때까지
    answer: Duration,
    /// 시작한 뒤 소식이 없는 동안
    quiet: Option<Duration>,
    /// 받는 시간 전체
    total: Option<Duration>,
}

// 급여·부가세는 한 단계에 요청이 여럿이라 무소식만으로 끊김을 알 수 없다. 연결이 끊기면 Link가 Failed로 알린다.
const PAGE: Limits = Limits { answer: Duration::from_secs(30), quiet: None, total: None };
// 원장은 단계마다 요청이 하나이고 요청 하나는 다시 시도까지 길어야 93초(content.js wehago)다. 단계마다 소식이 온다.
const LEDGER: Limits = Limits {
    answer: Duration::from_secs(75),
    quiet: Some(Duration::from_secs(160)),
    total: Some(Duration::from_secs(600)),
};

/// 받기 한 번의 시계.
#[derive(Clone, Debug)]
pub struct Wait {
    begun: Instant,
    heard: Instant,
    started: bool,
    limits: Limits,
}

impl Wait {
    fn new(limits: Limits) -> Self {
        let now = Instant::now();
        Self { begun: now, heard: now, started: false, limits }
    }

    /// 급여·부가세
    pub fn page() -> Self {
        Self::new(PAGE)
    }

    pub fn ledger() -> Self {
        Self::new(LEDGER)
    }

    fn over(&self, now: Instant) -> Option<&'static str> {
        let past = |from: Instant, limit: Option<Duration>| limit.is_some_and(|l| now.duration_since(from) > l);
        if !self.started {
            return past(self.begun, Some(self.limits.answer))
                .then_some("위하고 탭이 답하지 않습니다. 탭을 새로 고친 뒤 다시 눌러 주세요.");
        }
        if past(self.heard, self.limits.quiet) {
            return Some("위하고에서 소식이 끊겨 멈췄습니다. 업체 메인화면을 새로 고친 뒤 다시 받아 주세요.");
        }
        past(self.begun, self.limits.total)
            .then_some("받는 데 너무 오래 걸려 멈췄습니다. 계정을 나눠서 다시 받아 주세요.")
    }

    /// 새 소식을 꺼낸다. 시작·상태·기록은 여기서 처리하고, 거절과 제한 시간은 Failed 하나로 모아 돌려준다.
    pub fn poll(&mut self, link: &Link, status: &mut String, log: &mut Vec<(String, bool)>) -> Vec<Event> {
        self.poll_at(link, status, log, Instant::now())
    }

    fn poll_at(&mut self, link: &Link, status: &mut String, log: &mut Vec<(String, bool)>, now: Instant) -> Vec<Event> {
        let mut rest = vec![];
        for event in link.take_events() {
            self.heard = now;
            match event {
                Event::Started => {
                    self.started = true;
                    *status = "받는 중".into();
                }
                Event::Status(text) => *status = text,
                Event::Log { text, bad } => log.push((text, bad)),
                Event::Refused(why) => rest.push(Event::Failed(why)),
                other => rest.push(other),
            }
        }
        if rest.is_empty()
            && let Some(why) = self.over(now)
        {
            link.cancel();
            rest.push(Event::Failed(why.into()));
        }
        rest
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn poll(wait: &mut Wait, link: &Link, after: u64) -> Vec<Event> {
        let now = wait.begun + Duration::from_secs(after);
        wait.poll_at(link, &mut String::new(), &mut vec![], now)
    }

    fn failed(events: &[Event], text: &str) -> bool {
        matches!(events, [Event::Failed(why)] if why.contains(text))
    }

    #[test]
    fn ledger_keeps_going_while_news_arrives_and_stops_when_it_ends() {
        let (link, _rx) = Link::connected();
        let mut wait = Wait::ledger();
        link.push_for_test(Event::Started);
        assert!(poll(&mut wait, &link, 1).is_empty());
        for after in [150, 300, 450] {
            link.push_for_test(Event::Status("조회 중".into()));
            assert!(poll(&mut wait, &link, after).is_empty(), "{after}초: 소식이 오면 계속 받는다");
        }
        assert!(poll(&mut wait, &link, 605).len() == 1, "전체 제한은 남는다");
        let mut wait = Wait::ledger();
        link.push_for_test(Event::Started);
        assert!(poll(&mut wait, &link, 1).is_empty());
        assert!(poll(&mut wait, &link, 160).is_empty());
        assert!(failed(&poll(&mut wait, &link, 162), "소식이 끊겨"));
    }

    #[test]
    fn news_that_came_with_the_limit_is_not_thrown_away() {
        let (link, _rx) = Link::connected();
        let mut wait = Wait::ledger();
        link.push_for_test(Event::Started);
        assert!(poll(&mut wait, &link, 1).is_empty());
        link.push_for_test(Event::Progress { kind: "monthly".into(), month: 1, state: "got".into() });
        assert!(matches!(poll(&mut wait, &link, 700)[..], [Event::Progress { .. }]));
        assert!(failed(&poll(&mut wait, &link, 701), "너무 오래"));
    }

    #[test]
    fn no_answer_stops_every_screen_but_a_started_page_receive_has_no_quiet_limit() {
        for (mut wait, limit) in [(Wait::page(), 30), (Wait::ledger(), 75)] {
            let (link, _rx) = Link::connected();
            assert!(poll(&mut wait, &link, limit).is_empty());
            assert!(failed(&poll(&mut wait, &link, limit + 1), "답하지 않습니다"));
        }
        let (link, _rx) = Link::connected();
        let mut wait = Wait::page();
        link.push_for_test(Event::Started);
        assert!(poll(&mut wait, &link, 1).is_empty());
        assert!(poll(&mut wait, &link, 3600).is_empty());
        link.push_for_test(Event::Refused("거절".into()));
        assert!(failed(&poll(&mut wait, &link, 3601), "거절"));
    }

    #[test]
    fn status_and_log_go_to_the_screen() {
        let (link, _rx) = Link::connected();
        let (mut status, mut log) = (String::new(), vec![]);
        link.push_for_test(Event::Started);
        link.push_for_test(Event::Log { text: "한 줄".into(), bad: true });
        assert!(Wait::page().poll(&link, &mut status, &mut log).is_empty());
        assert_eq!((status.as_str(), log), ("받는 중", vec![("한 줄".to_string(), true)]));
    }
}
