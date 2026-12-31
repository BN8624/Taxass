use super::latest;
use crate::payroll_link::{Event, LedgerSite, Open, Trial, Wehago};
use crate::receiving::Wait;
use chrono::{Datelike, Months, NaiveDate};
use std::path::PathBuf;

#[derive(Default)]
pub(super) struct Receiver {
    pub stage: Stage,
    pub status: String,
    wait: Option<Wait>,
}

#[derive(Default)]
pub(super) enum Stage {
    #[default]
    Idle,
    Loading(Open),
    Choose {
        site: LedgerSite,
        index: Option<usize>,
        end: NaiveDate,
    },
    Receiving {
        request: ledger::DirectReview,
        code: String,
        label: String,
    },
}

#[derive(Clone)]
pub(super) struct Received {
    pub request: ledger::DirectReview,
    pub code: String,
    pub label: String,
    pub files: Vec<PathBuf>,
    pub notes: Vec<String>,
    pub verified: bool,
}

pub(super) fn month_ends(site: &LedgerSite, latest: NaiveDate) -> Vec<NaiveDate> {
    let mut month = site.from.with_day(1).unwrap();
    let mut days = vec![];
    while month <= latest && month <= site.to {
        month = month + Months::new(1);
        let end = month.pred_opt().unwrap();
        if end <= site.to {
            days.push(end);
        }
    }
    days
}

fn rank(name: &str) -> u8 {
    match name.replace(char::is_whitespace, "").as_str() {
        "카드미수금" => 0,
        "미수금" => 1,
        n if n.contains("카드") && n.contains("미수") => 2,
        _ => 3,
    }
}

impl Receiver {
    pub fn busy(&self) -> bool {
        self.wait.is_some()
    }

    /// 고르기만 하고 받지 않은 계정 목록을 버린다. 그사이 위하고의 업체가 바뀌었을 수 있다.
    pub fn forget_choice(&mut self) {
        if matches!(self.stage, Stage::Choose { .. }) {
            self.stage = Stage::Idle;
        }
    }

    pub fn probe(&mut self, w: &Wehago, open: Open) -> Result<(), String> {
        let gisu = open.gisu.ok_or("위하고 기수를 확인하세요.")?;
        w.link.probe_ledger(&open.company, gisu, &open.company_code)?;
        self.stage = Stage::Loading(open);
        self.status = "업체와 기수 확인 및 계정 조회 중".into();
        self.wait = Some(Wait::ledger());
        Ok(())
    }

    pub fn receive(&mut self, w: &Wehago) -> Result<(), String> {
        let Stage::Choose { site, index: Some(index), end } = &self.stage else {
            return Err("계정을 선택하세요.".into());
        };
        let account = site.accounts.get(*index).filter(|a| a.selectable).ok_or("받을 수 없는 계정입니다.")?;
        if !month_ends(site, latest()).contains(end) {
            return Err("마감이 끝난 달을 선택하세요.".into());
        }
        let code = account.code.clone();
        w.link.run_ledger(site, &[code.clone()].into())?;
        let request = ledger::DirectReview {
            company: site.company.clone(),
            company_code: site.company_code.clone(),
            gisu: site.gisu,
            start: site.from,
            end: site.to,
            cutoff: Some(*end),
        };
        let label = format!("{} · 제{}기 · [{}] {} · {} 기준", site.company, site.gisu, code, account.name, end);
        self.stage = Stage::Receiving { request, code, label };
        self.status = "계정별원장과 거래처별 초기이월 수신 중".into();
        self.wait = Some(Wait::ledger());
        Ok(())
    }

    pub fn poll(&mut self, w: &Wehago) -> Result<Option<Received>, String> {
        let Some(wait) = &mut self.wait else { return Ok(None) };
        let events = wait.poll(&w.link, &mut self.status, &mut vec![]);
        for event in events {
            if matches!(event, Event::Progress { .. }) {
                continue;
            }
            self.wait = None;
            return match (std::mem::take(&mut self.stage), event) {
                (_, Event::Failed(e)) => Err(e),
                (Stage::Loading(open), Event::LedgerAccounts(mut site))
                    if open.gisu == Some(site.gisu)
                        && open.company.replace(char::is_whitespace, "")
                            == site.company.replace(char::is_whitespace, "")
                        && (open.company_code.is_empty() || open.company_code == site.company_code) =>
                {
                    let end = month_ends(&site, latest()).pop().ok_or("선택한 기수에 마감된 달이 없습니다.")?;
                    site.accounts.sort_by_key(|a| rank(&a.name));
                    let index = site.accounts.iter().position(|a| a.selectable && rank(&a.name) < 3);
                    self.stage = Stage::Choose { site, index, end };
                    Ok(None)
                }
                (Stage::Receiving { request, code, label }, Event::Done { files, todo, notes, trial, .. }) => {
                    if files.len() != 2 || !todo.is_empty() {
                        return Err("계정별원장과 거래처별 초기이월을 모두 받지 못했습니다.".into());
                    }
                    Ok(Some(Received { request, code, label, files, notes, verified: trial == Trial::Match(1) }))
                }
                _ => Err("조회한 업체·기수 또는 위하고 응답이 다릅니다. 다시 조회하세요.".into()),
            };
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::payroll_link::{LedgerAccount, Link};
    use std::sync::Arc;
    fn site() -> LedgerSite {
        LedgerSite {
            company: "가상업체".into(),
            company_code: "123".into(),
            gisu: 4,
            tab_id: 1,
            from: "2024-10-01".parse().unwrap(),
            to: "2025-09-30".parse().unwrap(),
            accounts: vec![
                LedgerAccount::fit("10800", "외상매출금", 0),
                LedgerAccount::fit("12000", "미수금", 100),
                LedgerAccount::fit("12300", "카드 미수금", 50),
            ],
        }
    }

    #[test]
    fn fiscal_cutoff_never_includes_open_month() {
        let months = month_ends(&site(), "2025-02-01".parse().unwrap());
        assert_eq!(months.first().unwrap().to_string(), "2024-10-31");
        assert_eq!(months.last().unwrap().to_string(), "2025-02-28");
        assert!(month_ends(&site(), "2024-09-01".parse().unwrap()).is_empty());
    }

    #[test]
    fn probes_open_company_checks_code_and_requests_only_card_account() -> anyhow::Result<()> {
        let (link, mut channel) = Link::connected();
        let w = Wehago { link: Arc::new(link), extension: Ok(PathBuf::new()), register_error: None };
        let mut r = Receiver::default();
        let open = Open { company: site().company, company_code: site().company_code, gisu: Some(4), year: None };
        r.probe(&w, open.clone()).unwrap();
        let probe: serde_json::Value = serde_json::from_str(&channel.try_recv()?)?;
        assert_eq!(probe["type"], "probeLedger");
        assert_eq!(probe["companyCode"], "123");
        w.link.push_for_test(Event::LedgerAccounts(LedgerSite { company_code: "999".into(), ..site() }));
        assert!(r.poll(&w).is_err());
        assert!(!r.busy());
        r.probe(&w, open).unwrap();
        channel.try_recv()?;
        w.link.push_for_test(Event::LedgerAccounts(site()));
        assert!(r.poll(&w).unwrap().is_none());
        r.receive(&w).unwrap();
        let run: serde_json::Value = serde_json::from_str(&channel.try_recv()?)?;
        assert_eq!(run["type"], "runLedger");
        assert_eq!(run["codes"], serde_json::json!(["12300"]));
        assert_eq!(run["direct"], true);
        w.link.push_for_test(Event::Done {
            files: vec!["계정.xlsx".into(), "이월.xlsx".into()],
            todo: vec![],
            empty: vec![],
            results: Default::default(),
            trial: Trial::Unknown,
            range: None,
            notes: vec![],
        });
        let got = r.poll(&w).unwrap().unwrap();
        assert!(!got.verified);
        assert_eq!(got.request.cutoff, Some(site().to));
        assert_eq!(got.code, "12300");
        assert!(!r.busy());
        Ok(())
    }

    #[test]
    fn incomplete_delivery_cannot_start_comparison() {
        let link = Link::with_events(vec![Event::Done {
            files: vec!["원장.xlsx".into()],
            todo: vec![],
            empty: vec![],
            results: Default::default(),
            trial: Trial::Match(1),
            range: None,
            notes: vec![],
        }]);
        let w = Wehago { link: Arc::new(link), extension: Ok(PathBuf::new()), register_error: None };
        let request = ledger::DirectReview {
            company: "가상업체".into(),
            company_code: "123".into(),
            gisu: 4,
            start: site().from,
            end: site().to,
            cutoff: Some(site().to),
        };
        let mut r = Receiver {
            stage: Stage::Receiving { request, code: "12300".into(), label: String::new() },
            wait: Some(Wait::ledger()),
            status: String::new(),
        };
        assert!(r.poll(&w).is_err());
        assert!(!r.busy());
    }
}
