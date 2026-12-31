mod output;
mod payout;
mod receive;
mod wehago;
use crate::{
    style,
    widgets::{main_button, section, won},
};
use chrono::{Datelike, FixedOffset, Months, NaiveDate, Utc};
use eframe::egui::{self, Color32, RichText, Ui};
use ledger::model::Unassigned;
use ledger::receivables::{self, Card, Daily, Review, Status};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
    thread::JoinHandle,
};

fn last_closed(today: NaiveDate) -> NaiveDate {
    today.with_day(1).unwrap() - Months::new(1)
}

fn latest() -> NaiveDate {
    last_closed(Utc::now().with_timezone(&FixedOffset::east_opt(9 * 3600).unwrap()).date_naive())
}

type Report = Result<Vec<Card>, String>;

#[derive(Default, Clone)]
struct Groups(BTreeMap<String, bool>);

impl Groups {
    fn issuer(&self, card: &Card) -> bool {
        if let Some(&active) = self.0.get(&card.name) {
            return active;
        }
        let name = card.name.replace(char::is_whitespace, "").to_uppercase();
        name.contains("카드")
            || name.ends_with("CARD")
            || matches!(
                name.as_str(),
                "비씨"
                    | "BC"
                    | "KB국민"
                    | "NH농협"
                    | "신한"
                    | "농협"
                    | "국민"
                    | "하나"
                    | "우리"
                    | "현대"
                    | "삼성"
                    | "롯데"
            )
            || card.scheduled.as_ref().is_some_and(|daily| !daily.is_empty())
    }
    fn split<'a>(&self, all: &'a [Card]) -> (Vec<&'a Card>, Vec<&'a Card>) {
        all.iter().partition(|card| self.issuer(card))
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
enum Way {
    #[default]
    Wehago,
    Excel,
    Payout,
}

/// 원장으로 대조한 결과. 위하고와 엑셀 직접이 따로 가진다.
#[derive(Default)]
struct Book {
    result: Option<Report>,
    selected: Option<usize>,
    groups: Groups,
    owner: Option<String>,
    unassigned: Arc<Vec<Unassigned>>,
    /// `result`를 만들 때 읽은 원장
    ledgers: ledger::Sources,
}

impl Book {
    fn balances(&self) -> Option<payout::Balances> {
        let cards = self.result.as_ref()?.as_ref().ok()?;
        cards.iter().map(|c| Some((c.name.clone(), c.balance?))).collect()
    }

    fn clear_result(&mut self) {
        self.result = None;
        self.selected = None;
    }
}

/// 세 방법은 서로의 자료 없이 결과까지 간다. 방법을 옮겨도 각자의 결과가 남는다.
#[derive(Default)]
pub struct Tab {
    output: output::Output,
    way: Way,
    wehago: Book,
    excel: Book,
    payout: Option<payout::Panel>,
    receiver: receive::Receiver,
    received: Option<receive::Received>,
    /// 열린 업체의 계정을 저절로 한 번 조회했는지. 실패하거나 멈춘 뒤에는 눌러야 다시 조회한다.
    probed: bool,
    month: Option<NaiveDate>,
    account: Option<PathBuf>,
    partners: Option<PathBuf>,
    /// 지금 고른 방법(위하고·엑셀 직접)의 대조. 도는 동안에는 방법을 바꿀 수 없다.
    task: Option<JoinHandle<Result<Review, String>>>,
    /// 끌어다 놓은 파일을 받지 못한 까닭
    dropped: String,
}

/// 엑셀을 끌어다 놓는 자리. 줄마다 (자료 이름, 무엇인지, 받은 파일)을 보인다.
fn drop_zone(ui: &mut Ui, title: &str, rows: &[(&str, &str, Option<&Path>)]) {
    let hovering = ui.is_enabled() && ui.input(|i| !i.raw.hovered_files.is_empty());
    let (fill, line) = if hovering {
        (style::ACCENT_SOFT, style::ACCENT)
    } else {
        (style::PANEL, Color32::from_rgb(0xA9, 0xBC, 0xDB))
    };
    ui.add_space(4.);
    egui::Frame::new()
        .fill(fill)
        .stroke(egui::Stroke::new(2., line))
        .corner_radius(8.)
        .inner_margin(egui::Margin::symmetric(18, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(title).font(style::bold(15.)));
            for (name, help, file) in rows {
                ui.horizontal_wrapped(|ui| {
                    if let Some(path) = file {
                        ui.colored_label(style::OK, format!("✓ {name}"));
                        ui.label(path.file_name().unwrap_or_default().to_string_lossy())
                            .on_hover_text(path.display().to_string());
                    } else {
                        ui.strong(format!("· {name}"));
                        ui.label(RichText::new(*help).color(style::MUTED));
                    }
                });
            }
        });
    ui.add_space(4.);
}

fn month_boxes(ui: &mut Ui, id: &str, month: &mut NaiveDate) {
    let latest = latest();
    egui::ComboBox::from_id_salt((id, "year")).width(85.).selected_text(format!("{}년", month.year())).show_ui(
        ui,
        |ui| {
            for year in (1900..=latest.year()).rev() {
                if ui.selectable_label(month.year() == year, format!("{year}년")).clicked() {
                    *month = month.with_year(year).unwrap().min(latest);
                }
            }
        },
    );
    egui::ComboBox::from_id_salt((id, "month")).width(66.).selected_text(format!("{}월", month.month())).show_ui(
        ui,
        |ui| {
            for m in 1..=12 {
                let choice = month.with_month(m).unwrap();
                if choice <= latest {
                    ui.selectable_value(month, choice, format!("{m}월"));
                }
            }
        },
    );
}

impl Tab {
    pub fn resume(&mut self) {
        if let Some(panel) = &mut self.payout {
            panel.resume();
        }
        self.receiver.forget_choice();
        self.probed &= self.wehago.result.is_some();
    }

    /// 받기와 대조의 소식 처리. 화면이 보이지 않아도 부른다. [EXT-D14]
    pub fn tick(&mut self) {
        if self.is_busy() {
            self.dropped.clear();
        }
        self.output.poll();
        if let Some(panel) = &mut self.payout {
            panel.settle();
        }
        if self.task.as_ref().is_some_and(JoinHandle::is_finished) {
            let done = self.task.take().unwrap().join();
            let book = if self.way == Way::Excel { &mut self.excel } else { &mut self.wehago };
            book.result =
                Some(done.unwrap_or_else(|_| Err("원장 처리 중 오류가 발생했습니다.".into())).map(|report| {
                    book.owner = report.company;
                    book.unassigned = Arc::new(report.unassigned);
                    book.ledgers = report.ledgers;
                    report.cards
                }));
        }
        if self.receiver.busy() {
            match self.receiver.poll(&crate::payroll_link::shared()) {
                Ok(Some(data)) => {
                    self.received = Some(data);
                    self.compare_received();
                }
                Ok(None) => (),
                Err(e) => self.wehago.result = Some(Err(e)),
            }
        }
    }

    /// 끌어다 놓은 파일을 열 이름으로 가려 지금 고른 방법의 자리에 넣는다. 방법은 바꾸지 않는다.
    fn drop_files(&mut self, files: Vec<PathBuf>) {
        if files.is_empty() || self.is_busy() {
            return;
        }
        self.dropped = match self.place(files) {
            Ok(()) => String::new(),
            Err(e) => format!("{e:#}"),
        };
    }

    fn place(&mut self, files: Vec<PathBuf>) -> anyhow::Result<()> {
        use receivables::Kind;
        anyhow::ensure!(self.way != Way::Wehago, "엑셀은 ‘엑셀 직접’이나 ‘지급예정일’을 고른 뒤 놓으세요.");
        let (mut account, mut partners, mut purchases) = (vec![], vec![], vec![]);
        for file in files {
            match receivables::kind(&file)? {
                Kind::Account => account.push(file),
                Kind::Partners => partners.push(file),
                Kind::Purchases => purchases.push(file),
            }
        }
        anyhow::ensure!(account.len() < 2 && partners.len() < 2, "계정별원장과 거래처원장은 하나씩만 놓으세요.");
        if self.way == Way::Payout {
            anyhow::ensure!(
                account.is_empty(),
                "‘지급예정일’에는 매입내역을 놓으세요. 계정별원장은 ‘엑셀 직접’에 놓으세요."
            );
            return self.panel().upload(purchases, partners.pop());
        }
        anyhow::ensure!(
            purchases.is_empty(),
            "‘엑셀 직접’에는 계정별원장과 거래처원장만 놓으세요. 매입내역은 ‘지급예정일’에 놓으세요."
        );
        self.account = account.pop().or(self.account.take());
        self.partners = partners.pop().or(self.partners.take());
        self.excel = Default::default();
        Ok(())
    }

    /// 지급예정일 화면. 처음 열 때만 앞서 쓴 업체와 마감월을 골라 두고, 그 뒤로는 따로 움직인다.
    fn panel(&mut self) -> &mut payout::Panel {
        let received = self.received.as_ref();
        let company = received.map(|d| (d.request.company_code.clone(), d.request.company.clone()));
        let month = received.and_then(|d| d.request.cutoff).or(self.month);
        self.payout.get_or_insert_with(|| payout::Panel::new(month.unwrap_or_else(latest), company.as_ref()))
    }

    /// 지급예정일과 비교할 수 있는, 다른 두 방법의 원장.
    fn offers(&self) -> Vec<(Way, String, NaiveDate)> {
        let mut offers = vec![];
        if let Some(cutoff) = self.received.as_ref().and_then(|d| d.request.cutoff)
            && self.wehago.balances().is_some_and(|b| !b.is_empty())
        {
            offers.push((Way::Wehago, "위하고에서 받은 원장".to_owned(), cutoff));
        }
        if let Some(month) = self.month
            && self.excel.balances().is_some_and(|b| !b.is_empty())
        {
            offers.push((Way::Excel, "엑셀로 넣은 원장".to_owned(), month));
        }
        offers
    }

    fn basis(&self, way: Way) -> Option<payout::Basis> {
        let (book, company, label) = if way == Way::Wehago {
            let request = &self.received.as_ref()?.request;
            let company = (request.company_code.clone(), request.company.clone());
            let label = format!("위하고에서 받은 원장 · {}", request.company);
            (&self.wehago, Some(company), label)
        } else {
            let name = self.partners.as_ref()?.file_name()?.to_string_lossy();
            (&self.excel, None, format!("엑셀로 넣은 원장 · {name}"))
        };
        Some(payout::Basis {
            label,
            balances: book.balances()?,
            owner: company.as_ref().map(|(_, name)| name.clone()).or(book.owner.clone()),
            company,
            groups: book.groups.clone(),
            source: book.ledgers.clone(),
            unassigned: book.unassigned.clone(),
            path: None,
        })
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        self.drop_files(ui.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect()));
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            section(ui, "방법", |ui| {
                ui.add_enabled_ui(!self.is_busy(), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for (way, label) in
                            [(Way::Wehago, "위하고"), (Way::Excel, "엑셀 직접"), (Way::Payout, "지급예정일")]
                        {
                            if ui.selectable_label(self.way == way, label).clicked() && self.way != way {
                                self.dropped.clear();
                                self.way = way;
                            }
                        }
                    });
                });
                ui.add_space(6.);
                match self.way {
                    Way::Wehago => ui.add_enabled_ui(self.task.is_none(), |ui| self.direct_ui(ui)).inner,
                    Way::Excel => ui.add_enabled_ui(self.task.is_none(), |ui| self.inputs(ui)).inner,
                    Way::Payout => self.panel().inputs(ui),
                }
                if !self.dropped.is_empty() {
                    ui.colored_label(style::ERROR, &self.dropped);
                }
                if self.task.is_some() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("카드사별 매출과 입금을 대조하고 있습니다.");
                    });
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
                }
            });
            ui.add_space(12.);
            self.result_ui(ui);
            if self.way == Way::Payout {
                let offers = self.offers();
                let names = offers.iter().map(|(_, label, month)| (label.clone(), *month)).collect::<Vec<_>>();
                if let Some(i) = self.panel().compare_ui(ui, &names)
                    && let Some(basis) = self.basis(offers[i].0)
                {
                    self.panel().compare_with(basis);
                }
            }
        });
    }

    fn result_ui(&mut self, ui: &mut Ui) {
        let way = self.way;
        let panel = self.payout.as_mut().filter(|_| way == Way::Payout);
        // 원장 없이 지급예정액만 보일 때
        let plain = panel.as_ref().is_some_and(|p| p.basis.is_none());
        let account = panel.as_ref().and_then(|p| p.other_account()).map(|(_, account)| account);
        let missing_note = panel.as_ref().and_then(|p| p.missing_note());
        let cutoff = self.received.as_ref().and_then(|d| d.request.cutoff);
        let (owner, month) = match (&panel, way) {
            (Some(p), _) => (p.owner().map(str::to_owned), p.month),
            (_, Way::Wehago) => {
                (self.received.as_ref().map(|d| d.request.company.clone()), cutoff.unwrap_or_else(latest))
            }
            _ => (self.excel.owner.clone(), self.month.unwrap_or_else(latest)),
        };
        let none = ledger::Sources::default();
        let (result, selected, groups, read, unassigned, partner) = if let Some(p) = panel {
            let (read, unassigned, path) = match &p.basis {
                Some(b) => (&b.source, b.unassigned.clone(), b.path.as_deref()),
                None => (&none, Default::default(), None),
            };
            (&p.result, &mut p.selected, &mut p.groups, read, unassigned, path)
        } else {
            let b = if way == Way::Excel { &mut self.excel } else { &mut self.wehago };
            (&b.result, &mut b.selected, &mut b.groups, &b.ledgers, b.unassigned.clone(), None)
        };
        let separate = !unassigned.is_empty();
        match result {
            None => (),
            Some(Err(error)) => {
                ui.colored_label(style::ERROR, error);
            }
            Some(Ok(all)) => {
                let (cards, others) = groups.split(all);
                if cards.is_empty() {
                    ui.label(if plain {
                        "이 달의 거래 가운데 월말 뒤에 지급될 금액이 없습니다."
                    } else {
                        "대조할 카드사가 없습니다. 기타 거래처에서 카드사를 선택할 수 있습니다."
                    });
                } else {
                    let title = if plain {
                        "지급예정일로 본 카드미수금  (원)"
                    } else {
                        "거래일별 카드미수금  (원)"
                    };
                    section(ui, title, |ui| {
                        if plain {
                            let total = cards.iter().copied().filter_map(amounts).flat_map(|d| d.values()).sum();
                            ui.strong(format!("전체 {}개사   ·   {PLAIN_TOTAL} {}원", cards.len(), won(total)));
                        } else {
                            let count = cards.iter().filter(|c| c.status != Status::Matched).count();
                            ui.label(format!("전체 {}개사   ·   확인 필요 {count}개사", cards.len()));
                            ui.strong(summary(&cards, separate));
                        }
                        if let Some(note) = &missing_note {
                            ui.colored_label(style::ERROR, note);
                        }
                        if plain {
                            for issue in plain_issues(&cards, missing_note.is_some()) {
                                ui.colored_label(style::ERROR, issue);
                            }
                        }
                        if way != Way::Payout
                            && cards.iter().any(|c| matches!(c.status, Status::Check | Status::NeedDetails))
                        {
                            ui.colored_label(style::ACCENT, ADVICE);
                        }
                        if !plain {
                            ui.small("카드사 이름이나 확인 사유를 선택하면 상세 내역이 열립니다.");
                        }
                        egui::ScrollArea::horizontal()
                            .id_salt("card-matrix")
                            .show(ui, |ui| matrix(ui, &cards, selected, plain));
                        ui.small(match way {
                            Way::Payout if plain => "이 달의 거래 가운데 월말 뒤에 지급될 금액입니다.",
                            Way::Payout => "차액 = 지급예정액 − 원장 잔액",
                            _ => "차액 = 거래일별 합계 − 원장 잔액",
                        });
                        for line in late_lines(&cards) {
                            ui.label(line);
                        }
                        let sources = self
                            .account
                            .iter()
                            .chain(&self.partners)
                            .map(|p| p.as_path())
                            .chain(partner)
                            .collect::<Vec<_>>();
                        self.output.buttons(
                            ui,
                            &cards,
                            [owner.as_deref(), account.as_deref()],
                            month,
                            &sources,
                            read,
                            plain,
                        );
                    });
                    if !plain && let Some(c) = selected.and_then(|i| cards.get(i)) {
                        ui.add_space(12.);
                        section(ui, &format!("{} 검증 상세", c.name), |ui| {
                            if ui.button("기타 거래처로 이동").clicked() {
                                groups.0.insert(c.name.clone(), false);
                                *selected = None;
                            }
                            detail(ui, c);
                        });
                    }
                }
                if !others.is_empty() && !plain {
                    ui.add_space(10.);
                    if let Some(name) = show_others(ui, &others) {
                        groups.0.insert(name, true);
                        *selected = None;
                    }
                }
            }
        }
        if separate {
            ui.add_space(10.);
            show_unassigned(ui, &unassigned);
        }
    }

    fn inputs(&mut self, ui: &mut Ui) {
        let mut date = *self.month.get_or_insert_with(latest);
        let mut run = false;
        ui.horizontal_wrapped(|ui| {
            month_boxes(ui, "receivable", &mut date);
            run = ui.add_enabled(self.account.is_some() && self.partners.is_some(), main_button("대조하기")).clicked();
        });
        if self.month != Some(date) {
            self.month = Some(date);
            self.excel.clear_result();
        }
        let span = format!("{0}년 1월 1일 ~ {1}월 말", date.year(), date.month());
        drop_zone(
            ui,
            "엑셀 두 개를 여기에 끌어다 놓으세요",
            &[
                (
                    "계정별원장",
                    &format!("카드미수금 계정 · {span} · 일자, 적요, 거래처, 차변, 대변이 있는 엑셀"),
                    self.account.as_deref(),
                ),
                (
                    "거래처원장",
                    &format!("같은 계정 · {span} · 거래처, 전기이월, 차변, 대변, 잔액이 있는 엑셀"),
                    self.partners.as_deref(),
                ),
            ],
        );
        if run && let (Some(account), Some(partners)) = (self.account.clone(), self.partners.clone()) {
            self.excel.clear_result();
            self.task = Some(std::thread::spawn(move || {
                receivables::review_files(&account, &partners, &[], date).map_err(|e| format!("{e:#}"))
            }));
        }
    }
}

const ADVICE: &str = "‘입금 확인’·‘자료 필요’는 원장만으로 확정할 수 없습니다. 위쪽 ‘지급예정일’에서 확인하세요.";
const PLAIN_TOTAL: &str = "지급예정 미수금";

/// 원장 없는 표에는 카드사별 확인 사유 줄이 없으므로 표 위에 모아 적는다.
fn plain_issues<'a>(cards: &[&'a Card], missing: bool) -> BTreeSet<&'a str> {
    let all = cards.iter().flat_map(|c| c.issues.iter().map(String::as_str));
    all.filter(|issue| !missing || *issue != payout::CHECK_RANGE).collect()
}

fn amounts(card: &Card) -> Option<&Daily> {
    card.scheduled.as_ref().or(card.reverse.as_ref()).or(card.forward.as_ref())
}

fn summary(cards: &[&Card], separate: bool) -> String {
    let balance = cards.iter().map(|c| c.balance).sum::<Option<i64>>();
    let dated = cards.iter().copied().filter_map(amounts).flat_map(|d| d.values()).sum::<i64>();
    let label = if separate { "카드사 원장 잔액 (미지정 제외)" } else { "카드사 원장 잔액" };
    let balance = balance.map_or_else(|| "일부 원장 없음".into(), |v| format!("{}원", won(v)));
    if cards.iter().all(|c| amounts(c).is_none()) {
        return format!("{label} {balance}  ·  거래일별 합계 계산 보류");
    }
    let date_label = if cards.iter().any(|c| amounts(c).is_none()) {
        "거래일별 합계 (일부만 계산)"
    } else {
        "거래일별 합계"
    };
    format!("{label} {balance}  ·  {date_label} {}원", won(dated))
}

/// 합계에서 뺀 마감 뒤 취소를 한 줄씩.
fn late_lines(cards: &[&Card]) -> Vec<String> {
    let line = |c: &Card, l: &receivables::LateCancel| {
        let (trade, bought) = (l.trade.format("%m/%d"), l.bought.format("%m/%d"));
        format!("마감 뒤 취소 · {} {trade} 결제 · {}원 ({bought} 매입)", c.name, won(l.amount))
    };
    cards.iter().flat_map(|c| c.late_cancels.iter().map(move |l| line(c, l))).collect()
}

fn show_others(ui: &mut Ui, others: &[&Card]) -> Option<String> {
    let amount = |balance: Option<i64>| balance.map_or_else(|| "원장 없음".into(), |n| format!("{}원", won(n)));
    let title = if let [c] = others {
        format!("기타 거래처 · {}  {}", c.name, amount(c.balance))
    } else {
        format!("기타 거래처 · {}곳 · {}", others.len(), amount(others.iter().map(|c| c.balance).sum()))
    };
    let mut include = None;
    ui.collapsing(RichText::new(title).strong(), |ui| {
        ui.small("카드사 합계에서 제외한 거래처입니다. 이 원장에서만 분류를 바꿀 수 있습니다.");
        for c in others {
            ui.push_id(&c.name, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(&c.name);
                    ui.label(amount(c.balance));
                    if ui.button("카드사에 포함").clicked() {
                        include = Some(c.name.clone());
                    }
                })
            });
        }
    });
    include
}

fn show_unassigned(ui: &mut Ui, rows: &[Unassigned]) {
    let debit = rows.iter().map(|r| r.transaction.debit).sum::<i64>();
    let credit = rows.iter().map(|r| r.transaction.credit).sum::<i64>();
    let title =
        RichText::new(format!("거래처 미지정·이월 차액 · {}건 · {}원", rows.len(), won(debit - credit))).strong();
    let title = if rows.iter().any(|r| r.transaction.debit != 0 || r.transaction.credit != 0) {
        title.color(style::ERROR)
    } else {
        title
    };
    ui.collapsing(title, |ui| {
        ui.label(format!("카드사 합계에서 제외 · 차변 {}원 · 대변 {}원", won(debit), won(credit)));
        egui::ScrollArea::both().id_salt("unassigned").max_height(210.).show(ui, |ui| {
            egui::Grid::new("unassigned-rows").striped(true).show(ui, |ui| {
                for header in ["날짜", "적요", "차변", "대변"] {
                    ui.strong(header);
                }
                ui.end_row();
                for row in rows {
                    let t = &row.transaction;
                    ui.label(t.date.to_string());
                    ui.label(&t.memo);
                    number(ui, Some(t.debit), false);
                    number(ui, Some(t.credit), false);
                    ui.end_row();
                }
            });
        });
    });
}

fn reason(status: &Status) -> (&'static str, Color32, Color32) {
    match status {
        Status::Difference => ("금액 차이", style::ERROR, style::ERROR_SOFT),
        Status::NoLedger => ("원장 없음", style::ERROR, style::ERROR_SOFT),
        Status::NeedDetails => ("자료 필요", style::ACCENT, style::ACCENT_SOFT),
        Status::MissingPurchases => ("매입내역 부족", style::ACCENT, style::ACCENT_SOFT),
        Status::Check => ("입금 확인", Color32::from_rgb(128, 78, 0), Color32::from_rgb(255, 244, 200)),
        Status::Matched => ("정상", style::MUTED, Color32::TRANSPARENT),
    }
}

fn number(ui: &mut Ui, value: Option<i64>, highlight: bool) {
    let label = value.map(won).unwrap_or_else(|| "미확정".into());
    let mut text = RichText::new(label);
    if highlight {
        text = text.color(style::ERROR).background_color(style::ERROR_SOFT).strong();
    }
    ui.allocate_ui_with_layout(egui::vec2(70., 22.), egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.add(egui::Label::new(text).extend());
    });
}

const LABELS: [(usize, &str); 3] = [(0, "원장 잔액"), (1, "거래일별 합계"), (2, "차액")];
fn metric(c: &Card, i: usize) -> Option<i64> {
    if i == 0 {
        return c.balance;
    }
    let sum = amounts(c)?.values().sum::<i64>();
    if i == 1 { Some(sum) } else { Some(sum - c.balance?) }
}
fn missing(i: usize, total: bool) -> &'static str {
    match (i, total) {
        (2, _) => "계산 보류",
        (_, true) => "일부만 계산",
        (1, _) => "날짜 확인",
        _ => "미확정",
    }
}

/// 원장 없이 지급예정액만 보일 때는 합계 줄 하나만 둔다.
fn labels(plain: bool) -> &'static [(usize, &'static str)] {
    if plain { &[(1, PLAIN_TOTAL)] } else { &LABELS }
}

fn matrix(ui: &mut Ui, cards: &[&Card], selected: &mut Option<usize>, plain: bool) {
    let dates: BTreeSet<_> = cards.iter().copied().filter_map(amounts).flat_map(|map| map.keys().copied()).collect();
    egui::Grid::new("receivables").striped(true).min_col_width(64.).spacing([6., 9.]).show(ui, |ui| {
        ui.strong("거래일자");
        for (i, c) in cards.iter().enumerate() {
            if plain {
                ui.strong(&c.name);
            } else if ui.selectable_label(*selected == Some(i), &c.name).clicked() {
                *selected = Some(i);
            }
        }
        ui.strong("합계");
        ui.end_row();
        for day in dates {
            ui.label(day.format("%m/%d").to_string());
            let mut total = 0;
            for c in cards {
                if let Some(&value) = amounts(c).and_then(|a| a.get(&day)) {
                    total += value;
                    let mismatch =
                        c.scheduled.is_some() && c.reverse.as_ref().is_some_and(|r| r.get(&day) != Some(&value));
                    number(ui, Some(value), mismatch);
                } else {
                    ui.label("");
                }
            }
            number(ui, Some(total), false);
            ui.end_row();
        }
        for &(i, label) in labels(plain) {
            ui.strong(label);
            let mut total = Some(0);
            for c in cards {
                let value = metric(c, i);
                if value.is_none() {
                    ui.label(missing(i, false));
                } else {
                    number(ui, value, i == 2 && value.is_some_and(|v| v != 0));
                }
                total = total.zip(value).map(|(a, b)| a + b);
            }
            if total.is_none() {
                ui.label(missing(i, true));
            } else {
                number(ui, total, i == 2 && total.is_some_and(|v| v != 0));
            }
            ui.end_row();
        }
        if plain {
            return;
        }
        ui.strong("확인 사유");
        for (i, c) in cards.iter().enumerate() {
            let (text, fg, bg) = reason(&c.status);
            if ui.add(egui::Button::new(RichText::new(text).color(fg)).fill(bg)).clicked() {
                *selected = Some(i);
            }
        }
        ui.end_row();
    });
}

fn detail(ui: &mut Ui, c: &Card) {
    let (text, fg, _) = reason(&c.status);
    ui.colored_label(fg, text);
    for issue in &c.issues {
        ui.label(issue);
    }
    if c.status == Status::NeedDetails {
        ui.label("위쪽 ‘지급예정일’에서 확인하세요.");
    }
    if let Some(scheduled) = &c.scheduled
        && c.forward.is_none()
        && c.reverse.is_none()
        && c.payments.is_empty()
    {
        ui.label(format!("지급예정액 {}원", won(scheduled.values().sum())));
        return;
    }
    for (title, data) in [("역순 검증", &c.reverse), ("순차 검증", &c.forward)] {
        ui.horizontal_wrapped(|ui| {
            ui.strong(title);
            if let Some(data) = data {
                ui.label(format!("{}원", won(data.values().sum())));
                for (d, v) in data {
                    ui.label(format!("{}  {}원", d.format("%m/%d"), won(*v)));
                }
            } else {
                ui.label(match title {
                    "순차 검증" if c.reverse.is_some() => "역순 일치 · 순차 검증 생략",
                    _ => "미확정",
                });
            }
        });
    }
    if c.payments.is_empty() {
        return;
    }
    ui.push_id(&c.name, |ui| {
        ui.collapsing("입금에 대응한 매출 보기", |ui| {
            for p in c.payments.iter().rev() {
                let parts = p
                    .sources
                    .iter()
                    .map(|(date, v)| {
                        let label = date.map_or_else(|| "전기이월".into(), |d| d.format("%m/%d").to_string());
                        format!("{label} {}원", won(*v))
                    })
                    .collect::<Vec<_>>()
                    .join(" + ");
                ui.label(format!("{} 입금 {}원   ←   {parts}", p.date.format("%m/%d"), won(p.amount)));
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn non_card_balances_are_separate_and_overrides_stay_with_the_ledger() {
        let date = latest();
        let all = receivables::compare_payouts(
            Some(&[("기타상사".into(), 900000), ("비씨카드".into(), 0), ("농협카드".into(), 36703)]),
            date,
            [("농협카드", date, date + Months::new(1), 36703)],
            [],
            None,
        )
        .unwrap();
        let mut tab = Book::default();
        let (cards, other) = tab.groups.split(&all);
        assert_eq!(cards.iter().map(|c| &*c.name).collect::<Vec<_>>(), ["비씨카드", "농협카드"]);
        assert_eq!(other[0].balance, Some(900000));
        assert!(summary(&cards, true).contains("36,703원"));
        tab.groups.0.insert("기타상사".into(), true);
        tab.groups.0.insert("비씨카드".into(), false);
        let (cards, other) = tab.groups.split(&all);
        assert_eq!(cards[0].name, "기타상사");
        assert_eq!(other[0].name, "비씨카드");
        tab = Book::default();
        assert_eq!(tab.groups.split(&all).1[0].name, "기타상사");
    }

    #[test]
    fn each_way_keeps_its_own_result() {
        let mut tab = Tab { way: Way::Excel, month: Some(latest()), ..Default::default() };
        tab.excel.result = Some(Ok(vec![]));
        tab.wehago.result = Some(Err("받기 실패".into()));
        tab.way = Way::Wehago;
        tab.refresh_company();
        assert!(tab.wehago.result.is_none() && matches!(&tab.excel.result, Some(Ok(_))));
        tab.way = Way::Excel;
        egui::__run_test_ui(|ui| tab.ui(ui));
        assert!(matches!(&tab.excel.result, Some(Ok(_))));
        assert!(tab.payout.is_none(), "지급예정일은 고를 때 연다");
    }

    #[test]
    fn a_ledger_is_offered_for_comparison_only_after_its_own_check() {
        let mut tab = Tab { month: Some(latest()), partners: Some("거래처.xlsx".into()), ..Default::default() };
        assert!(tab.offers().is_empty());
        tab.excel.result = Some(
            receivables::compare_payouts(
                Some(&[("비씨카드".into(), 700)]),
                latest(),
                [("비씨카드", latest(), latest() + Months::new(1), 700)],
                [],
                None,
            )
            .map_err(|e| e.to_string()),
        );
        let offers = tab.offers();
        assert_eq!((offers.len(), offers[0].0, offers[0].2), (1, Way::Excel, latest()));
        let basis = tab.basis(Way::Excel).unwrap();
        assert_eq!(basis.balances, [("비씨카드".to_owned(), 700)]);
        assert!(basis.company.is_none() && basis.label.contains("거래처.xlsx"));
        assert!(tab.basis(Way::Wehago).is_none());
    }

    #[test]
    fn shows_external_discrepancy_and_keeps_unknown_amounts_distinct_from_zero() {
        let date = latest();
        let mut card = Card {
            name: "가카드".into(),
            balance: Some(100),
            reverse: None,
            forward: None,
            scheduled: None,
            late_cancels: vec![],
            issues: vec!["미확정".into()],
            payments: vec![],
            status: Status::NeedDetails,
        };
        assert!(amounts(&card).is_none());
        assert!(summary(&[&card], false).contains("계산 보류"));
        assert_eq!(reason(&card.status).0, "자료 필요");
        card.status = Status::Difference;
        card.scheduled = Some(Daily::from([(date, 90)]));
        assert_eq!(amounts(&card).unwrap()[&date], 90);
        let line = summary(&[&card], true);
        assert!(line.contains("미지정 제외") && line.contains("100원") && line.contains("90원"));
        assert_eq!(reason(&card.status).0, "금액 차이");
        assert_eq!(reason(&Status::NoLedger).0, "원장 없음");
        card.late_cancels = vec![receivables::LateCancel {
            trade: "2026-11-22".parse().unwrap(),
            bought: "2026-12-18".parse().unwrap(),
            amount: -1500,
        }];
        assert_eq!(late_lines(&[&card]), ["마감 뒤 취소 · 가카드 11/22 결제 · -1,500원 (12/18 매입)"]);
        let excel = Book { result: Some(Ok(vec![card])), selected: Some(0), ..Default::default() };
        let mut tab = Tab { way: Way::Excel, month: Some(date), excel, ..Default::default() };
        egui::__run_test_ui(|ui| tab.ui(ui));
        assert_eq!(tab.excel.selected, Some(0));
    }

    #[test]
    fn refreshing_company_removes_old_ledger_and_unassigned_rows() {
        use ledger::model::{Account, BalanceSide, Location, Transaction};
        let date = latest();
        let mut tab = Tab {
            received: Some(receive::Received {
                request: ledger::DirectReview {
                    company: "이전 업체".into(),
                    company_code: "123".into(),
                    gisu: 1,
                    start: date,
                    end: date,
                    cutoff: Some(date),
                },
                code: "12000".into(),
                label: "이전 업체".into(),
                files: vec![],
                notes: vec![],
                verified: true,
            }),
            wehago: Book {
                unassigned: Arc::new(vec![Unassigned {
                    account: Account { code: "120".into(), name: "미수금".into(), side: BalanceSide::Debit },
                    transaction: Transaction {
                        date,
                        memo: "거래처 없음".into(),
                        debit: 80,
                        credit: 0,
                        source: Location { sheet: 0, row: 5 },
                    },
                    name: String::new(),
                    balance: 80,
                }]),
                result: Some(Ok(vec![])),
                selected: Some(0),
                ..Default::default()
            },
            ..Default::default()
        };
        egui::__run_test_ui(|ui| tab.ui(ui));
        tab.refresh_company();
        assert!(tab.received.is_none() && tab.wehago.result.is_none() && tab.wehago.selected.is_none());
        assert!(tab.wehago.unassigned.is_empty() && !tab.receiving());
    }

    #[test]
    fn dropped_workbooks_go_to_the_slot_their_columns_name() -> anyhow::Result<()> {
        let folder = tempfile::tempdir()?;
        let file = |name: &str, headers: [&str; 5]| -> anyhow::Result<PathBuf> {
            let path = folder.path().join(name);
            let mut book = rust_xlsxwriter::Workbook::new();
            book.add_worksheet().write_row(1, 0, headers)?;
            book.save(&path)?;
            Ok(path)
        };
        let account = file("a.xlsx", ["일자", "적요", "거래처", "차변", "대변"])?;
        let partners = file("b.xlsx", ["거래처", "전기(월)이월", "차변", "대변", "잔액"])?;
        let bought = file("c.xlsx", ["거래일자", "카드사", "승인번호", "지급금액(A-B-C)", "지급예정일"])?;
        let other = file("d.xlsx", ["사번", "성명", "급여", "소득세", "지방세"])?;

        let mut tab = Tab::default();
        tab.drop_files(vec![account.clone()]);
        assert!(tab.way == Way::Wehago && tab.account.is_none() && tab.dropped.contains("엑셀 직접"));

        tab.way = Way::Excel;
        tab.excel.result = Some(Ok(vec![]));
        tab.drop_files(vec![partners.clone(), account.clone()]);
        assert!(tab.dropped.is_empty() && tab.excel.result.is_none());
        assert_eq!((&tab.account, &tab.partners), (&Some(account.clone()), &Some(partners.clone())));
        // 하나라도 받을 수 없으면 아무것도 바꾸지 않는다.
        tab.excel.result = Some(Ok(vec![]));
        tab.drop_files(vec![partners.clone(), other]);
        assert!(tab.dropped.contains("d.xlsx"));
        tab.drop_files(vec![account.clone(), account.clone()]);
        assert!(tab.dropped.contains("하나씩만"));
        tab.drop_files(vec![account.clone(), bought]);
        assert!(tab.dropped.contains("지급예정일"));
        assert!(tab.excel.result.is_some());
        assert_eq!((&tab.account, &tab.partners), (&Some(account), &Some(partners)));
        Ok(())
    }

    #[test]
    fn defaults_to_previous_complete_month() {
        for (today, expected) in
            [("2026-12-28", "2026-11-01"), ("2027-01-01", "2026-12-01"), ("2024-02-29", "2024-01-01")]
        {
            assert_eq!(last_closed(today.parse().unwrap()), expected.parse::<NaiveDate>().unwrap());
        }
    }
}
