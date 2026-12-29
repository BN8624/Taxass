mod output;
mod payout;
mod receive;
mod wehago;
use crate::{
    style,
    widgets::{section, won},
};
use chrono::{Datelike, FixedOffset, Months, NaiveDate, Utc};
use eframe::egui::{self, Color32, RichText, Ui};
use ledger::model::Unassigned;
use ledger::receivables::{self, Card, Daily, Review, Status};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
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

#[derive(Default)]
pub struct Tab {
    output: output::Output,
    owner: Option<String>,
    groups: Groups,
    manual: bool,
    return_to_payout: bool,
    payout: Option<payout::Panel>,
    receiver: receive::Receiver,
    received: Option<receive::Received>,
    month: Option<NaiveDate>,
    account: Option<PathBuf>,
    partners: Option<PathBuf>,
    purchases: Vec<PathBuf>,
    task: Option<JoinHandle<Result<Review, String>>>,
    unassigned: Vec<Unassigned>,
    result: Option<Report>,
    /// `result`를 만들 때 읽은 원장과 매입내역
    ledgers: ledger::Sources,
    bought: ledger::Sources,
    selected: Option<usize>,
    /// 끌어다 놓은 파일을 받지 못한 까닭
    dropped: String,
}

fn dialog() -> rfd::FileDialog {
    rfd::FileDialog::new().add_filter("엑셀", &["xls", "xlsx"])
}

impl Tab {
    pub fn resume(&mut self) {
        if let Some(panel) = &mut self.payout {
            panel.resume();
        }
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
            self.result = Some(
                self.task
                    .take()
                    .unwrap()
                    .join()
                    .unwrap_or_else(|_| Err("원장 처리 중 오류가 발생했습니다.".into()))
                    .map(|report| {
                        self.owner = report.company;
                        self.unassigned = report.unassigned;
                        self.ledgers = report.ledgers;
                        self.bought = report.purchases;
                        report.cards
                    }),
            );
        }
        if self.return_to_payout && matches!(self.result, Some(Ok(_))) && self.task.is_none() {
            self.open_payout();
        }
        if self.receiver.busy() {
            match self.receiver.poll(&crate::payroll_link::shared()) {
                Ok(Some(data)) => {
                    self.received = Some(data);
                    self.compare_received();
                }
                Ok(None) => (),
                Err(e) => self.result = Some(Err(e)),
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
        anyhow::ensure!(
            self.payout.is_some() || self.manual,
            "엑셀은 ‘엑셀 직접 업로드’나 ‘지급예정일 대조’를 고른 뒤 놓으세요."
        );
        let (mut account, mut partners, mut purchases) = (vec![], vec![], vec![]);
        for file in files {
            match receivables::kind(&file)? {
                Kind::Account => account.push(file),
                Kind::Partners => partners.push(file),
                Kind::Purchases => purchases.push(file),
            }
        }
        anyhow::ensure!(account.len() < 2 && partners.len() < 2, "계정별원장과 거래처원장은 하나씩만 놓으세요.");
        if let Some(panel) = &mut self.payout {
            anyhow::ensure!(account.is_empty(), "지급예정일 대조에는 거래처원장과 매입내역만 놓으세요.");
            anyhow::ensure!(
                partners.is_empty() || purchases.is_empty(),
                "거래처원장을 먼저 놓고 계정을 고른 뒤 매입내역을 놓으세요."
            );
            if let Some(file) = partners.pop() {
                panel.choose_partner(file);
            } else {
                panel.upload(purchases)?;
            }
            return Ok(());
        }
        if !account.is_empty() || !partners.is_empty() {
            self.groups = Default::default();
        }
        self.account = account.pop().or(self.account.take());
        self.partners = partners.pop().or(self.partners.take());
        for file in purchases {
            if !self.purchases.contains(&file) {
                self.purchases.push(file);
            }
        }
        self.result = None;
        self.selected = None;
        Ok(())
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        self.drop_files(ui.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect()));
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            section(ui, "마감월과 원장", |ui| {
                ui.add_enabled_ui(!self.is_busy(), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for (manual, label) in [(false, "위하고 자동 수신"), (true, "엑셀 직접 업로드")] {
                            if ui.selectable_label(self.payout.is_none() && self.manual == manual, label).clicked() {
                                if let Some(panel) = self.payout.take()
                                    && panel.uses_original()
                                {
                                    self.groups = panel.groups;
                                    self.selected = None;
                                }
                                self.dropped.clear();
                                if self.manual != manual {
                                    self.reset_source();
                                    self.manual = manual;
                                }
                            }
                        }
                        if ui
                            .add_enabled(
                                !self.receiving(),
                                egui::Button::selectable(self.payout.is_some(), "지급예정일 대조"),
                            )
                            .clicked()
                            && self.payout.is_none()
                        {
                            self.open_payout();
                        }
                    });
                });
                if let Some(panel) = &mut self.payout {
                    if panel.inputs(ui, &self.purchases) {
                        self.payout = None;
                        self.manual = false;
                        self.refresh_company();
                        self.return_to_payout = true;
                    }
                } else if self.manual {
                    ui.add_enabled_ui(self.task.is_none(), |ui| self.inputs(ui));
                } else {
                    ui.add_enabled_ui(self.task.is_none(), |ui| self.direct_ui(ui));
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
            let separate = !self.unassigned.is_empty() && self.payout.as_ref().is_none_or(|p| p.unassigned.is_some());
            let (owner, month, partner) = if let Some(panel) = &self.payout {
                let (owner, month, partner) = panel.output_info();
                (if panel.uses_original() { self.owner.as_deref() } else { owner }, month, partner)
            } else if let Some(r) = &self.received {
                (Some(r.request.company.as_str()), r.request.cutoff.unwrap_or_else(latest), None)
            } else {
                (self.owner.as_deref(), self.month.unwrap_or_else(latest), None)
            };
            let owner = owner.map(str::to_owned);
            let partner = partner.map(|p| p.to_owned());
            let by_ledger = self.payout.is_none();
            let account = self.payout.as_ref().and_then(|p| p.other_account()).map(|(_, account)| account);
            let missing_note = self.payout.as_ref().and_then(|p| p.missing_note());
            let none = ledger::Sources::default();
            let original = self.payout.as_ref().is_some_and(|p| p.uses_original());
            let (result, selected, groups, read) = if let Some(panel) = &mut self.payout {
                let read = if original { &self.ledgers } else { &panel.source };
                (&panel.result, &mut panel.selected, &mut panel.groups, [read, &none])
            } else {
                (&self.result, &mut self.selected, &mut self.groups, [&self.ledgers, &self.bought])
            };
            match result {
                None => (),
                Some(Err(error)) => {
                    ui.colored_label(style::ERROR, error);
                }
                Some(Ok(all)) => {
                    let (cards, others) = groups.split(all);
                    if cards.is_empty() {
                        ui.label("대조할 카드사가 없습니다. 기타 거래처에서 카드사를 선택할 수 있습니다.");
                    } else {
                        section(ui, "거래일별 카드미수금  (원)", |ui| {
                            let count = cards.iter().filter(|c| c.status != Status::Matched).count();
                            ui.label(format!("전체 {}개사   ·   확인 필요 {count}개사", cards.len()));
                            ui.strong(summary(&cards, separate));
                            if let Some(note) = &missing_note {
                                ui.colored_label(style::ERROR, note);
                            }
                            if by_ledger
                                && cards.iter().any(|c| matches!(c.status, Status::Check | Status::NeedDetails))
                            {
                                ui.colored_label(style::ACCENT, ADVICE);
                            }
                            ui.small("카드사 이름이나 확인 사유를 선택하면 상세 내역이 열립니다.");
                            egui::ScrollArea::horizontal()
                                .id_salt("card-matrix")
                                .show(ui, |ui| matrix(ui, &cards, selected));
                            ui.small("차액 = 거래일별 합계 − 원장 잔액. 매입내역을 넣으면 지급예정액 기준입니다.");
                            for line in late_lines(&cards) {
                                ui.label(line);
                            }
                            let sources = self
                                .account
                                .iter()
                                .chain(&self.partners)
                                .chain(&self.purchases)
                                .map(|p| p.as_path())
                                .chain(partner.as_deref());
                            self.output.buttons(
                                ui,
                                &cards,
                                [owner.as_deref(), account.as_deref()],
                                month,
                                sources,
                                read,
                            );
                        });
                        if let Some(c) = selected.and_then(|i| cards.get(i)) {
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
                    if !others.is_empty() {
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
                show_unassigned(ui, &self.unassigned);
            }
        });
    }

    fn open_payout(&mut self) {
        self.return_to_payout = false;
        self.dropped.clear();
        let source = self
            .result
            .as_ref()
            .and_then(|r| r.as_ref().ok())
            .and_then(|cards| cards.iter().map(|c| Some((c.name.clone(), c.balance?))).collect::<Option<Vec<_>>>());
        let date = if self.manual { self.month } else { self.received.as_ref().and_then(|d| d.request.cutoff) };
        let company = self.received.as_ref().map(|d| (d.request.company_code.clone(), d.request.company.clone()));
        let mut panel = payout::Panel::new(source, date.unwrap_or_else(latest), company);
        panel.groups = self.groups.clone();
        panel.source = self.ledgers.clone();
        panel.partner_name = self.owner.clone();
        let net = self.unassigned.iter().map(|r| r.transaction.debit - r.transaction.credit).sum();
        panel.unassigned = (!self.unassigned.is_empty()).then_some(net);
        self.payout = Some(panel);
    }

    fn update_inputs(&mut self, date: NaiveDate, files_changed: bool) {
        if files_changed || self.month != Some(date) {
            self.result = None;
            self.selected = None;
            self.month = Some(date);
        }
    }

    fn purchase_buttons(&mut self, ui: &mut Ui) -> bool {
        let mut changed = false;
        if ui.button("매입내역 추가 (이번만)").clicked()
            && let Some(paths) = dialog().pick_files()
        {
            for path in paths {
                // 같은 파일을 다시 고르면 바뀐 내용으로 다시 대조한다.
                changed = true;
                if !self.purchases.contains(&path) {
                    self.purchases.push(path);
                }
            }
        }
        if !self.purchases.is_empty() && ui.button("매입내역 비우기").clicked() {
            self.purchases.clear();
            changed = true;
        }

        changed
    }

    fn inputs(&mut self, ui: &mut Ui) {
        let latest = latest();
        let mut date = *self.month.get_or_insert(latest);
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("receivable_year")
                .selected_text(format!("{}년", date.year()))
                .width(85.)
                .show_ui(ui, |ui| {
                    for year in (1900..=latest.year()).rev() {
                        let choice = date.with_year(year).unwrap().min(latest);
                        if ui.selectable_label(date.year() == year, format!("{year}년")).clicked() {
                            date = choice;
                        }
                    }
                });
            egui::ComboBox::from_id_salt("receivable_month")
                .selected_text(format!("{}월", date.month()))
                .width(66.)
                .show_ui(ui, |ui| {
                    for m in 1..=12 {
                        let choice = date.with_month(m).unwrap();
                        if choice <= latest {
                            ui.selectable_value(&mut date, choice, format!("{m}월"));
                        }
                    }
                });
            for (label, slot) in [("계정별원장", &mut self.account), ("거래처원장", &mut self.partners)] {
                let text = if slot.is_some() { format!("{label} 변경") } else { format!("{label} 선택") };
                if ui.button(text).clicked()
                    && let Some(path) = dialog().set_title(label).pick_file()
                {
                    self.groups = Default::default();
                    *slot = Some(path);
                    changed = true;
                }
            }
            changed |= self.purchase_buttons(ui);
            self.update_inputs(date, changed);
            if ui
                .add_enabled(
                    self.account.is_some() && self.partners.is_some(),
                    egui::Button::new(RichText::new("대조하기").color(Color32::WHITE)).fill(style::ACCENT),
                )
                .clicked()
                && let (Some(account), Some(partners)) = (self.account.clone(), self.partners.clone())
            {
                self.result = None;
                self.selected = None;
                let purchases = self.purchases.clone();
                self.task = Some(std::thread::spawn(move || {
                    receivables::review_files(&account, &partners, &purchases, date).map_err(|e| format!("{e:#}"))
                }));
            }
        });
        ui.small(
            "같은 업체의 연초부터 마감월 말까지 원장을 선택하세요. 매입내역은 다음 달 매입분까지 함께 넣어 주세요.",
        );
        ui.horizontal_wrapped(|ui| {
            for path in self.account.iter().chain(&self.partners).chain(&self.purchases) {
                ui.colored_label(style::ACCENT, path.file_name().unwrap_or_default().to_string_lossy())
                    .on_hover_text(path.display().to_string());
            }
        });
    }
}

const ADVICE: &str = "‘입금 확인’·‘자료 필요’는 원장만으로 확정할 수 없습니다. 위쪽 ‘지급예정일 대조’로 확인하세요.";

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

const LABELS: [&str; 3] = ["원장 잔액", "거래일별 합계", "차액"];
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

fn matrix(ui: &mut Ui, cards: &[&Card], selected: &mut Option<usize>) {
    let dates: BTreeSet<_> = cards.iter().copied().filter_map(amounts).flat_map(|map| map.keys().copied()).collect();
    egui::Grid::new("receivables").striped(true).min_col_width(64.).spacing([6., 9.]).show(ui, |ui| {
        ui.strong("거래일자");
        for (i, c) in cards.iter().enumerate() {
            if ui.selectable_label(*selected == Some(i), &c.name).clicked() {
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
        for (i, label) in LABELS.into_iter().enumerate() {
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
        ui.label("매입내역을 추가하고 다시 대조하세요.");
    }
    if let Some(scheduled) = &c.scheduled
        && c.forward.is_none()
        && c.reverse.is_none()
        && c.payments.is_empty()
    {
        ui.label(format!("지급예정액 {}원", won(scheduled.values().sum())));
        return;
    }
    for (title, data) in [("역순 검증", &c.reverse), ("순차 검증", &c.forward), ("매입내역", &c.scheduled)]
    {
        ui.horizontal_wrapped(|ui| {
            ui.strong(title);
            if let Some(data) = data {
                ui.label(format!("{}원", won(data.values().sum())));
                for (d, v) in data {
                    ui.label(format!("{}  {}원", d.format("%m/%d"), won(*v)));
                }
            } else {
                ui.label(match title {
                    "매입내역" => "미사용",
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
            &[("기타상사".into(), 900000), ("비씨카드".into(), 0), ("농협카드".into(), 36703)],
            date,
            [("농협카드", date, date + Months::new(1), 36703)],
            [],
            None,
        )
        .unwrap();
        let mut tab = Tab::default();
        let (cards, other) = tab.groups.split(&all);
        assert_eq!(cards.iter().map(|c| &*c.name).collect::<Vec<_>>(), ["비씨카드", "농협카드"]);
        assert_eq!(other[0].balance, Some(900000));
        assert!(summary(&cards, true).contains("36,703원"));
        tab.groups.0.insert("기타상사".into(), true);
        tab.groups.0.insert("비씨카드".into(), false);
        let (cards, other) = tab.groups.split(&all);
        assert_eq!(cards[0].name, "기타상사");
        assert_eq!(other[0].name, "비씨카드");
        tab.reset_source();
        assert_eq!(tab.groups.split(&all).1[0].name, "기타상사");
    }

    #[test]
    fn replacing_files_or_period_invalidates_the_selected_result() {
        let mut tab = Tab::default();
        let date = latest();
        for (month, files_changed) in [(date, true), (date - Months::new(1), false)] {
            tab.month = Some(date);
            tab.result = Some(Ok(vec![]));
            tab.selected = Some(0);
            tab.update_inputs(month, files_changed);
            assert!(tab.result.is_none() && tab.selected.is_none());
        }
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
        let mut tab = Tab {
            manual: true,
            month: Some(date),
            result: Some(Ok(vec![card])),
            selected: Some(0),
            ..Default::default()
        };
        egui::__run_test_ui(|ui| tab.ui(ui));
        assert_eq!(tab.selected, Some(0));
    }

    #[test]
    fn refreshing_company_removes_old_ledger_purchases_and_unassigned_rows() {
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
            unassigned: vec![Unassigned {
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
            }],
            result: Some(Ok(vec![])),
            selected: Some(0),
            purchases: vec!["old.xls".into()],
            ..Default::default()
        };
        egui::__run_test_ui(|ui| tab.ui(ui));
        tab.refresh_company();
        assert!(tab.received.is_none() && tab.result.is_none() && tab.selected.is_none());
        assert!(tab.purchases.is_empty() && tab.unassigned.is_empty() && !tab.receiving());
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
        assert!(!tab.manual && tab.account.is_none() && tab.dropped.contains("엑셀 직접 업로드"));

        tab.manual = true;
        tab.result = Some(Ok(vec![]));
        tab.drop_files(vec![bought.clone(), partners.clone(), account.clone()]);
        assert!(tab.dropped.is_empty() && tab.result.is_none());
        assert_eq!((&tab.account, &tab.partners), (&Some(account.clone()), &Some(partners.clone())));
        assert_eq!(tab.purchases, std::slice::from_ref(&bought));
        // 하나라도 받을 수 없으면 아무것도 바꾸지 않는다.
        tab.drop_files(vec![partners.clone(), other]);
        assert!(tab.dropped.contains("d.xlsx"));
        tab.drop_files(vec![account.clone(), account.clone()]);
        assert!(tab.dropped.contains("하나씩만"));
        assert_eq!((&tab.account, &tab.purchases), (&Some(account.clone()), &vec![bought.clone()]));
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
