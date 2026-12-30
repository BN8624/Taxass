//! 업종별 집계표 틀의 열 구성·계정 규칙·결제 채널·입력 칸(원본 `tally/profiles.py`).

use std::collections::{BTreeMap, BTreeSet};

pub const TAXABLE_PAYMENT_DEFAULT: [&str; 3] = ["카드", "현영", "제로페이"];
pub const ZERO_PAYMENT: [&str; 2] = ["카드영세", "현영영세"];
pub const EXEMPT_PAYMENT: [&str; 3] = ["카드면세", "현영면세", "면세현금"];
pub const INPUT_DEEMED: &str = "의제";
pub const INPUT_COMMON: &str = "공통매입 면세사업분";
pub const INPUT_CARD_EXEMPT: &str = "카드매출 면세분";
/// 의제매입세액 계산을 위해 업종마다 세금계산서·면세 매입에 하나씩만 쓰는 상품·원재료 계정
pub const REVIEW_ACCOUNTS: [&str; 3] = ["146", "153", "156"];
pub const EXEMPT_REVIEW_TYPES: [&str; 8] = ["면세", "의제", "의제매입", "의제매입세액", "카면", "카영", "현면", "현영"];
pub const EXEMPT_CARD_COLUMNS: [&str; 4] = ["카면", "현면", "카드면세", "현영면세"];

pub const INDUSTRIES: [&str; 6] = ["기본", "건설", "도소매", "음식점", "제조", "택시"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub name: &'static str,
    pub purchase_columns: Vec<&'static str>,
    pub first_label: &'static str,
    pub first_codes: Vec<&'static str>,
    pub exempt_label: &'static str,
    pub exempt_codes: Vec<&'static str>,
    pub contractor_label: Option<&'static str>,
    pub card_columns: Vec<&'static str>,
    pub payment_columns: Vec<&'static str>,
    pub channels: Vec<(&'static str, Vec<&'static str>)>,
    pub sales_exempt_fixed: bool,
    pub inputs: Vec<&'static str>,
    pub taxi_relief: bool,
    pub contractor_prefix: &'static str,
    pub exempt_contractor: bool,
    pub invoice_account: &'static str,
    pub exempt_account: &'static str,
    /// 면세 매입의 `exempt_label` 열을 의제에 채우는지. 면세로 산 상품(146)은 의제매입이 아니다. [VAT-D09]
    pub fills_deemed: bool,
}

fn is_three_digits(code: &str) -> bool {
    code.chars().count() == 3 && code.chars().all(|c| c.is_ascii_digit())
}

/// 위하고 세목 5자리의 앞 3자리가 계정과목이다. 원천 코드와 업체별 상세 예외는 그대로 둔다.
pub(crate) fn account_parent(code: &str) -> &str {
    let code = code.trim();
    if code.len() == 5 && code.bytes().all(|b| b.is_ascii_digit()) { &code[..3] } else { code }
}

impl Profile {
    pub fn reviews_accounts(&self) -> bool {
        !self.invoice_account.is_empty()
    }

    /// 원본 모양(`Form::Classic`)은 면세 상품(146)도 의제에 넣었다. [VAT-D09]
    pub(crate) fn original(mut self) -> Self {
        if matches!(self.name, "기본" | "택시") {
            self.exempt_codes = self.first_codes.clone();
        }
        self.fills_deemed = true;
        self
    }

    pub fn has_input(&self, name: &str) -> bool {
        self.inputs.contains(&name)
    }

    /// 146·153·156 중 이 업종의 세금계산서(카드 과세 포함)·면세 매입에 맞지 않는 계정인지
    pub fn needs_review(&self, original_type: &str, code: &str) -> bool {
        let code = account_parent(code);
        if !self.reviews_accounts() || !REVIEW_ACCOUNTS.contains(&code) {
            return false;
        }
        let expected =
            if EXEMPT_REVIEW_TYPES.contains(&original_type) { self.exempt_account } else { self.invoice_account };
        code != expected
    }

    pub fn exempt_columns(&self) -> Vec<&'static str> {
        match (self.exempt_contractor, self.contractor_label) {
            (true, Some(c)) => vec![self.exempt_label, c, "기타"],
            _ => vec![self.exempt_label, "기타"],
        }
    }

    /// 세금계산서 매입의 열과, 틀에 없는 예외로 기타에 넣었다면 그 설명
    pub fn purchase_column(
        &self,
        code: &str,
        fixed_codes: &BTreeSet<String>,
        overrides: &BTreeMap<String, String>,
    ) -> (String, String) {
        let code = code.trim();
        let parent = account_parent(code);
        for lookup in std::iter::once(code).chain((parent != code).then_some(parent)) {
            if let Some(target) = overrides.get(lookup) {
                if self.purchase_columns.contains(&target.as_str()) {
                    return (target.clone(), String::new());
                }
                return ("기타".into(), format!("{lookup}={target}"));
            }
            if fixed_codes.contains(lookup) {
                return ("고정".into(), String::new());
            }
        }
        let code = parent;
        if !is_three_digits(code) {
            return ("미분류".into(), String::new());
        }
        if code.starts_with('2') {
            return ("고정".into(), String::new());
        }
        if self.first_codes.contains(&code) {
            return (self.first_label.into(), String::new());
        }
        if let Some(c) = self.contractor_label
            && code.starts_with(self.contractor_prefix)
        {
            return (c.into(), String::new());
        }
        ("기타".into(), String::new())
    }

    pub fn exempt_column(&self, code: &str, overrides: &BTreeMap<String, String>) -> String {
        let code = code.trim();
        let parent = account_parent(code);
        if let Some(target) = overrides.get(code).or_else(|| overrides.get(parent))
            && self.exempt_columns().contains(&target.as_str())
        {
            return target.clone();
        }
        let code = parent;
        if self.exempt_codes.contains(&code) {
            return self.exempt_label.into();
        }
        if !is_three_digits(code) {
            return "미분류".into();
        }
        if self.exempt_contractor
            && let Some(c) = self.contractor_label
            && code.starts_with(self.contractor_prefix)
        {
            return c.into();
        }
        "기타".into()
    }

    pub fn card_column(&self, original_type: &str, code: &str) -> String {
        let taxable_card = original_type == "카과";
        let taxable_cash = original_type == "현과";
        let exempt_card = original_type == "카면" || original_type == "카영";
        let label = if self.name == "건설" {
            if taxable_card {
                "카드"
            } else if taxable_cash {
                "현영"
            } else if exempt_card {
                "카면"
            } else {
                "현면"
            }
        } else if self.name == "도소매" {
            let goods = self.first_codes.contains(&account_parent(code));
            if taxable_card {
                if goods { "카드상품" } else { "카드기타" }
            } else if taxable_cash {
                if goods { "현영상품" } else { "현영기타" }
            } else if exempt_card {
                "카드면세"
            } else {
                "현영면세"
            }
        } else if taxable_card {
            "카과"
        } else if taxable_cash {
            "현과"
        } else if exempt_card {
            "카면"
        } else {
            "현면"
        };
        label.into()
    }
}

fn base() -> Profile {
    Profile {
        name: "기본",
        purchase_columns: vec!["원재료", "고정", "기타"],
        first_label: "원재료",
        first_codes: vec!["146", "153", "156"],
        exempt_label: "원재료",
        exempt_codes: vec!["153", "156"],
        contractor_label: None,
        card_columns: vec!["카과", "카면", "현과", "현면"],
        payment_columns: vec!["카드", "현영", "제로페이", "현금", "카드면세", "현영면세", "면세현금"],
        channels: vec![],
        sales_exempt_fixed: true,
        inputs: vec![INPUT_DEEMED, INPUT_COMMON, INPUT_CARD_EXEMPT],
        taxi_relief: false,
        contractor_prefix: "",
        exempt_contractor: false,
        invoice_account: "",
        exempt_account: "",
        fills_deemed: true,
    }
}

/// 업종 이름의 프로필. 모르는 이름이면 기본.
pub fn profile_for(industry: &str) -> Profile {
    match industry {
        "건설" => Profile {
            name: "건설",
            purchase_columns: vec!["원재료(도급)", "도급", "고정", "기타"],
            first_label: "원재료(도급)",
            first_codes: vec!["156"],
            exempt_label: "원재료",
            exempt_codes: vec!["153"],
            contractor_label: Some("도급"),
            contractor_prefix: "6",
            invoice_account: "156",
            exempt_account: "153",
            card_columns: vec!["카드", "현영"],
            payment_columns: vec![],
            sales_exempt_fixed: false,
            inputs: vec![INPUT_DEEMED, INPUT_COMMON],
            ..base()
        },
        "도소매" => Profile {
            name: "도소매",
            purchase_columns: vec!["상품", "고정", "기타"],
            first_label: "상품",
            first_codes: vec!["146"],
            exempt_label: "상품",
            exempt_codes: vec!["146"],
            invoice_account: "146",
            exempt_account: "146",
            fills_deemed: false,
            card_columns: vec!["카드상품", "카드기타", "현영상품", "현영기타"],
            payment_columns: vec!["카드", "현영", "오픈마켓", "제로페이", "현금", "카드면세", "현영면세", "면세현금"],
            channels: vec![(
                "오픈마켓",
                vec![
                    "쿠팡",
                    "네이버",
                    "스마트스토어",
                    "11번가",
                    "G마켓",
                    "지마켓",
                    "옥션",
                    "위메프",
                    "티몬",
                    "인터파크",
                ],
            )],
            ..base()
        },
        "음식점" => Profile {
            name: "음식점",
            purchase_columns: vec!["음식재료", "고정", "기타"],
            first_label: "음식재료",
            first_codes: vec!["146"],
            exempt_label: "원재료",
            exempt_codes: vec!["153"],
            invoice_account: "146",
            exempt_account: "153",
            payment_columns: vec!["카드", "현영", "배민", "요기요", "쿠팡이츠", "제로페이", "현금"],
            channels: vec![
                ("배민", vec!["배달의민족", "배민", "우아한형제들"]),
                ("요기요", vec!["요기요", "위대한상상"]),
                ("쿠팡이츠", vec!["쿠팡이츠"]),
            ],
            sales_exempt_fixed: false,
            inputs: vec![INPUT_DEEMED],
            ..base()
        },
        "제조" => Profile {
            name: "제조",
            purchase_columns: vec!["원재료", "제조경비", "고정", "기타"],
            first_label: "원재료",
            first_codes: vec!["153"],
            exempt_label: "원재료",
            exempt_codes: vec!["153"],
            contractor_label: Some("제조경비"),
            contractor_prefix: "5",
            exempt_contractor: true,
            invoice_account: "153",
            exempt_account: "153",
            ..base()
        },
        // 택시는 기본 틀을 그대로 쓰고 요약에 택시 경감세액과 그 배분만 더한다.
        "택시" => Profile { name: "택시", taxi_relief: true, ..base() },
        _ => base(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn construction_purchase_columns() {
        let p = profile_for("건설");
        let none = BTreeSet::new();
        let no = BTreeMap::new();
        let c = |code: &str| p.purchase_column(code, &none, &no).0;
        assert_eq!(c("156"), "원재료(도급)");
        assert_eq!(c("612"), "도급");
        assert_eq!(c("208"), "고정");
        assert_eq!(c("146"), "기타");
        assert_eq!(c(""), "미분류");
        assert_eq!(p.exempt_column("153", &no), "원재료");
        assert_eq!(p.exempt_column("156", &no), "기타");
        for industry in ["기본", "택시"] {
            let c = |p: &Profile, code: &str| p.exempt_column(code, &no);
            let p = profile_for(industry);
            assert_eq!((c(&p, "146"), c(&p, "14601"), c(&p, "153")), ("기타".into(), "기타".into(), "원재료".into()));
            assert_eq!(c(&p.original(), "146"), "원재료");
        }
    }

    #[test]
    fn review_accounts() {
        assert!(profile_for("제조").needs_review("과세", "146"));
        assert!(!profile_for("제조").needs_review("과세", "153"));
        assert!(profile_for("음식점").needs_review("면세", "146"));
        assert!(!profile_for("기본").needs_review("과세", "146"));
        assert!(!profile_for("택시").reviews_accounts());
    }
}
