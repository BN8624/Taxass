//! 원천 엑셀(월별 급여대장·일용직·사업소득·기타소득)을 읽는다. 원본 `Sheet` 클래스와 같다.
//!
//! 셀 값은 엑셀에 저장된 글자 그대로(공유 문자열·서식 문자열 포함) 읽고 앞뒤 공백을 뗀다.
//! 계산식 결과가 없거나 오류인 셀은 `#계산오류`로 둔다.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;

use crate::xml::{self, Element};

pub const MONTHLY: &str = "월별 급여대장";
pub const DAILY: &str = "일용직";
pub const BUSINESS: &str = "사업소득";
pub const OTHER: &str = "기타소득";
/// 중도퇴사자 목록(연말정산 프로그램의 Code·사원명 목록). 원본 Payroll에는 없는 유형이다.
pub const EXITS: &str = "중도퇴사자";
/// 퇴직소득 지급 내역(Code·사원명·퇴직금·소득세·지방소득세). 원본 Payroll에는 없는 유형이다.
pub const RETIREMENT: &str = "퇴직소득";
/// 전년도 연말정산현황(계속근무자). 머리글이 중도퇴사자 현황과 같아 파일 이름(`업체-연말정산-연도`)으로만 가린다.
/// 달마다 받는 자료가 아니라 `TYPES`에 넣지 않는다. [PAY-D21]
pub const SETTLEMENT: &str = "연말정산";
/// 이자배당소득(거주·비거주). 원본 Payroll에는 없는 유형이다. [PAY-D18]
pub const INTEREST: &str = "이자배당소득";
/// 화면에서 비거주만 조회해 받은 기타소득·이자배당소득 파일은 이름의 유형 뒤에 이 말이 붙는다.
const NONRESIDENT: &str = "(비거주)";
/// 신고 마감 장부의 상태 배열이 이 순서로 저장된다. 뒤에만 더한다.
pub const TYPES: [&str; 7] = [MONTHLY, DAILY, BUSINESS, OTHER, EXITS, RETIREMENT, INTEREST];

/// 한 행의 셀: (열 번호, 값). 엑셀에 나온 순서를 지킨다(머리글을 앞에서부터 찾기 때문).
pub type Row = Vec<(u32, String)>;

#[derive(Debug, Clone)]
pub struct Sheet {
    pub path: PathBuf,
    pub kind: &'static str,
    pub month: u32,
    pub payroll_year: i32,
    pub employer: String,
    pub date1904: bool,
    pub rows: BTreeMap<u32, Row>,
}

/// `A` → 1, `AB` → 28
pub fn col_index(address: &str) -> u32 {
    address
        .chars()
        .take_while(|c| c.is_alphabetic())
        .fold(0, |acc, c| acc * 26 + (c.to_ascii_uppercase() as u32).wrapping_sub('A' as u32) + 1)
}

/// 1 → `A`, 28 → `AB`
pub fn col_name(i: u32) -> String {
    if i <= 26 {
        char::from(b'A' + (i - 1) as u8).to_string()
    } else {
        col_name((i - 1) / 26) + &col_name((i - 1) % 26 + 1)
    }
}

/// `AppForm.Num`: 세 자리마다 쉼표
pub fn num(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    if n < 0 {
        out.push('-');
    }
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

pub fn num_opt(n: Option<i64>) -> String {
    n.map(num).unwrap_or_default()
}

static RE_SPACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());
static RE_NUMBERING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d+[.]").unwrap());
static RE_MONTHLY_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(.*?)\s*[-_ ]\s*((?:19|20)\d{2})(0[1-9]|1[0-2])$").unwrap());
/// Taxass가 위하고에서 받아 붙인 이름 `업체-유형-연도`(급여대장 외 자료)
static RE_NAMED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(.+)-([^-]+)-((?:19|20)\d{2})$").unwrap());

/// 머리글 비교용: 공백을 모두 빼고 앞의 `17.` 같은 번호를 뗀다.
fn clean(s: &str) -> String {
    let s = RE_SPACE.replace_all(s, "");
    RE_NUMBERING.replace(&s, "").into_owned()
}

/// 공유 문자열·인라인 문자열: `t`는 그대로, `r`(서식 구간)은 그 안의 `t`를 이어 붙인다.
fn rich(el: &Element) -> String {
    el.elements()
        .map(|e| match e.local() {
            "t" => e.text(),
            "r" => e.children_named("t").map(Element::text).collect(),
            _ => String::new(),
        })
        .collect()
}

struct Zip {
    archive: zip::ZipArchive<std::io::Cursor<Vec<u8>>>,
}

impl Zip {
    fn part(&mut self, name: &str) -> Result<Option<Element>, String> {
        let mut file = match self.archive.by_name(name) {
            Ok(f) => f,
            Err(zip::result::ZipError::FileNotFound) => return Ok(None),
            Err(e) => return Err(format!("엑셀 파일을 읽을 수 없습니다: {e}")),
        };
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).map_err(|e| format!("엑셀 파일을 읽을 수 없습니다: {e}"))?;
        xml::parse(&bytes).map(Some)
    }

    fn need(&mut self, name: &str) -> Result<Element, String> {
        self.part(name)?.ok_or_else(|| format!("엑셀 구성 요소를 찾을 수 없습니다. {name}"))
    }
}

/// 통합 문서 관계의 대상 경로를 압축 파일 안의 경로로 바꾼다(`xl/workbook.xml` 기준).
fn resolve_target(target: &str) -> String {
    let mut parts: Vec<&str> = if let Some(abs) = target.strip_prefix('/') {
        abs.split('/').collect()
    } else {
        let mut base = vec!["xl"];
        base.extend(target.split('/'));
        base
    };
    let mut out: Vec<&str> = Vec::new();
    for p in parts.drain(..) {
        match p {
            "." | "" => {}
            ".." => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out.join("/")
}

impl Sheet {
    /// `.xlsx`를 읽어 지원하는 원천 시트 하나를 찾는다.
    pub fn read(path: &Path) -> Result<Sheet, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("{} 파일을 열 수 없습니다: {e}", display_name(path)))?;
        Self::from_bytes(path, bytes)
    }

    /// Parse the same bytes that the caller captured for source-change detection.
    pub fn from_bytes(path: &Path, bytes: Vec<u8>) -> Result<Sheet, String> {
        let ext_ok = path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("xlsx"));
        if !ext_ok {
            return Err("xlsx 파일을 선택하세요.".into());
        }
        let archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))
            .map_err(|_| format!("{}은(는) 엑셀(xlsx) 파일이 아닙니다.", display_name(path)))?;
        let mut z = Zip { archive };
        let wb = z.need("xl/workbook.xml")?;
        let rels: HashMap<String, String> = z
            .need("xl/_rels/workbook.xml.rels")?
            .elements()
            .filter_map(|e| Some((e.attr("Id")?.to_string(), e.attr("Target")?.to_string())))
            .collect();
        let texts: Vec<String> = match z.part("xl/sharedStrings.xml")? {
            Some(sst) => sst.children_named("si").map(rich).collect(),
            None => Vec::new(),
        };
        let date1904 = wb.child("workbookPr").and_then(|p| p.attr("date1904")).is_some_and(|v| v == "1" || v == "true");
        let full = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());

        let mut found = Vec::new();
        for tab in wb.descendants("sheet") {
            let rid = tab
                .attrs
                .iter()
                .find(|(k, _)| k.contains(':') && xml::local(k) == "id")
                .map(|(_, v)| v.as_str())
                .ok_or("엑셀 시트 정보가 올바르지 않습니다.")?;
            let target = rels.get(rid).ok_or("엑셀 시트 정보가 올바르지 않습니다.")?;
            let part = resolve_target(target);
            let doc = z.need(&part)?;
            let mut s = Sheet {
                path: full.clone(),
                kind: "",
                month: 0,
                payroll_year: 0,
                employer: String::new(),
                date1904,
                rows: BTreeMap::new(),
            };
            for row in doc.descendants("row") {
                let no: u32 = row.attr("r").and_then(|r| r.parse().ok()).ok_or("엑셀 행 번호가 없습니다.")?;
                let mut values: Row = Vec::new();
                for c in row.children_named("c") {
                    let ty = c.attr("t").unwrap_or("");
                    let mut v = c.child("v").map(Element::text).unwrap_or_default();
                    if ty == "s" && !v.is_empty() {
                        let i: usize = v.trim().parse().map_err(|_| "엑셀 공유 문자열 번호가 올바르지 않습니다.")?;
                        v = texts.get(i).cloned().ok_or("엑셀 공유 문자열 번호가 올바르지 않습니다.")?;
                    }
                    if ty == "inlineStr"
                        && let Some(is) = c.child("is")
                    {
                        v = rich(is);
                    }
                    if ty == "e" || (c.child("f").is_some() && v.is_empty()) {
                        v = "#계산오류".into();
                    }
                    if !v.trim().is_empty() {
                        let col = col_index(c.attr("r").ok_or("엑셀 셀 주소가 없습니다.")?);
                        let v = v.trim().to_string();
                        match values.iter_mut().find(|(k, _)| *k == col) {
                            Some((_, old)) => *old = v,
                            None => values.push((col, v)),
                        }
                    }
                }
                if !values.is_empty() {
                    s.rows.insert(no, values);
                }
            }

            if s.header(1, "사원코드") > 0 && s.header(2, "지급액계") > 0 {
                s.kind = MONTHLY;
                let stem = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let m = RE_MONTHLY_NAME
                    .captures(&stem)
                    .ok_or("월별 급여대장 파일명은 '사업장명-YYYYMM.xlsx' 형식이어야 합니다.")?;
                s.employer = m[1].trim().to_string();
                s.payroll_year = m[2].parse().expect("네 자리 연도");
                s.month = m[3].parse().expect("두 자리 월");
            } else if s.header(1, "소득자명") > 0 && s.header(1, "필요경비") > 0 && s.header(1, "지급금액") > 0
            {
                s.kind = OTHER;
            } else if s.header(1, "지급월") > 0 && s.header(1, "총지급액(과세소득)") > 0 {
                s.kind = DAILY;
            } else if s.header(1, "소득자명") > 0 && s.header(1, "소득구분") > 0 && s.header(1, "지급총액") > 0
            {
                s.kind = INTEREST;
            } else if s.header(1, "소득자명") > 0 && s.header(1, "지급년월일") > 0 {
                s.kind = BUSINESS;
            } else if s.header(1, "Code") > 0 && s.header(1, "퇴직금") > 0 && s.header(1, "지방소득세") > 0 {
                s.kind = RETIREMENT;
            } else if (s.header(1, "Code") > 0 && s.header(1, "사원명") > 0 && s.header(1, "완료") > 0)
                || (s.header(1, "사원코드") > 0 && s.header(2, "사원명") > 0 && s.header(3, "정산년월") > 0)
            {
                s.kind = EXITS;
            }
            // 급여대장 외 자료는 파일 이름이 `업체-유형-연도`일 때만 업체·연도를 안다(급여대장이 없는 업체의 집계에 쓴다).
            if !s.kind.is_empty() && s.kind != MONTHLY {
                let stem = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                if s.kind == EXITS && RE_NAMED.captures(&stem).is_some_and(|m| &m[2] == SETTLEMENT) {
                    s.kind = SETTLEMENT;
                }
                if let Some(m) = RE_NAMED.captures(&stem)
                    && (&m[2] == s.kind || (s.by_residence() && m[2] == format!("{}{NONRESIDENT}", s.kind)))
                {
                    s.employer = m[1].trim().to_string();
                    s.payroll_year = m[3].parse().expect("네 자리 연도");
                }
            }
            if !s.kind.is_empty() {
                found.push(s);
            }
        }
        if found.len() != 1 {
            return Err(format!(
                "{}에서 지원하는 원천 시트 한 개를 식별할 수 없습니다. 내보낸 원래 양식을 확인하세요.",
                display_name(path)
            ));
        }
        Ok(found.pop().expect("한 개"))
    }

    /// 화면·중복 확인용 자리 이름: 월별 급여대장은 월마다, 나머지는 유형마다 하나
    pub fn slot(&self) -> String {
        // 익월지급이면 전년도 12월 급여대장도 함께 넣으므로 연도까지 구분한다.
        if self.kind == MONTHLY {
            format!("{}{:04}{:02}", self.kind, self.payroll_year, self.month)
        } else if self.is_nonresident() {
            format!("{}{NONRESIDENT}", self.kind)
        } else {
            self.kind.to_string()
        }
    }

    /// 위하고가 거주·비거주를 따로 조회하게 하는 유형인지
    fn by_residence(&self) -> bool {
        matches!(self.kind, OTHER | INTEREST)
    }

    /// 화면에서 비거주만 조회해 받은 파일인지(파일 이름으로만 안다)
    pub(crate) fn is_nonresident(&self) -> bool {
        self.by_residence()
            && self
                .path
                .file_stem()
                .is_some_and(|n| n.to_string_lossy().contains(&format!("{}{NONRESIDENT}", self.kind)))
    }

    /// 한 유형의 파일은 하나, 또는 화면에서 따로 받은 거주·비거주 짝이어야 한다.
    /// 거주구분이 적힌 파일은 혼자 둘 다 담고 있어 다른 파일과 함께 넣으면 두 번 더해진다.
    pub(crate) fn check_pair(sheets: &[&Sheet]) -> Result<(), String> {
        if let [a, b, rest @ ..] = sheets
            && (!rest.is_empty() || a.has_residence() || b.has_residence() || a.is_nonresident() == b.is_nonresident())
        {
            return Err(format!("{}은 거주·비거주 파일을 하나씩만 넣으세요.", a.kind));
        }
        Ok(())
    }

    /// 줄마다 거주·비거주가 적힌 도우미 파일인지. 이 파일 하나에 둘 다 들어 있다.
    pub(crate) fn has_residence(&self) -> bool {
        self.header(1, "거주구분") > 0
    }

    pub fn at(&self, row: u32, col: u32) -> &str {
        self.rows.get(&row).and_then(|r| r.iter().find(|(c, _)| *c == col)).map(|(_, v)| v.as_str()).unwrap_or("")
    }

    pub fn header(&self, row: u32, name: &str) -> u32 {
        let want = clean(name);
        self.rows.get(&row).and_then(|r| r.iter().find(|(_, v)| clean(v) == want)).map(|(c, _)| *c).unwrap_or(0)
    }

    pub fn need(&self, row: u32, name: &str) -> Result<u32, String> {
        match self.header(row, name) {
            0 => Err(format!("{} 파일에 '{name}' 열이 없습니다.", self.kind)),
            c => Ok(c),
        }
    }

    pub fn err(&self, row: u32, msg: &str) -> String {
        format!("{} {row}행 · {msg}", self.kind)
    }

    /// 원 단위 정수 금액. 비었으면 0(필수 칸이면 오류).
    pub fn money(&self, row: u32, col: u32, required: bool) -> Result<i64, String> {
        let t = self.at(row, col);
        if t.is_empty() && !required {
            return Ok(0);
        }
        parse_won(t).ok_or_else(|| self.err(row, &format!("원 단위 금액을 확인하세요 ({}열).", col_name(col))))
    }

    /// 사원만 있고 수당·공제·차인지급액이 모두 0인 급여대장. 집계에 꼭 필요한 제목이 없거나 못 읽은 값이 있으면 아니다.
    /// 사원코드·성명이 비거나 코드가 겹치거나 합계 줄이 하나가 아니어도 아니다. 보통 대장처럼 읽어 오류로 막는다.
    /// 지급액계·소득세·지방소득세는 사람마다 0이라고 적혀 있어야 하고, 나머지 칸과 합계 줄의 세금은 빈칸이어도 된다. [EXT-D03]
    pub fn zero_pay(&self) -> bool {
        let [code, name] = ["사원코드", "사원명"].map(|h| self.header(1, h));
        let [total, income, local] = ["지급액계", "소득세", "지방소득세"].map(|h| self.header(2, h));
        if self.kind != MONTHLY || [code, name, total, income, local].contains(&0) {
            return false;
        }
        let rows = self.rows_after(2);
        let is_sum = |r: u32| self.at(r, code).replace(' ', "") == "합계";
        let mut ids = HashSet::new();
        let people = |r: &u32| !self.at(*r, code).is_empty() && !self.at(*r, name).is_empty();
        if rows.iter().filter(|r| is_sum(**r)).count() != 1
            || !rows.iter().filter(|r| !is_sum(**r)).all(|r| people(r) && ids.insert(self.at(*r, code)))
        {
            return false;
        }
        let written = |r: u32, c: u32| c == total || ([income, local].contains(&c) && !is_sum(r));
        let named = self.rows.get(&2).into_iter().flatten().filter(|(_, v)| !v.trim().is_empty()).map(|(c, _)| *c);
        let columns: Vec<u32> = named.chain([self.header(1, "차인지급액")]).filter(|c| *c > 0).collect();
        rows.iter().all(|&r| columns.iter().all(|&c| self.money(r, c, written(r, c)).is_ok_and(|v| v == 0)))
    }

    /// 데이터 행 번호(머리글 `after`행 다음부터)
    pub fn rows_after(&self, after: u32) -> Vec<u32> {
        self.rows.range(after + 1..).map(|(k, _)| *k).collect()
    }
}

fn display_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// .NET `decimal.TryParse(NumberStyles.Number | AllowParentheses, InvariantCulture)`로 읽은 뒤
/// 정수이고 15자리 이하인지 확인한다.
pub fn parse_won(text: &str) -> Option<i64> {
    let mut s = text.trim();
    let mut neg = false;
    let mut signed = false;
    if let Some(inner) = s.strip_prefix('(').and_then(|r| r.strip_suffix(')')) {
        neg = true;
        signed = true;
        s = inner.trim();
    }
    if let Some(rest) = s.strip_prefix(['+', '-']) {
        if signed {
            return None;
        }
        neg = s.starts_with('-');
        signed = true;
        s = rest.trim_start();
    }
    if let Some(rest) = s.strip_suffix(['+', '-']) {
        if signed {
            return None;
        }
        neg = s.ends_with('-');
        s = rest.trim_end();
    }
    let clean = taxass_money::ungroup(s)?;
    let (int_part, frac) = match clean.split_once('.') {
        Some((i, f)) => (i, f),
        None => (clean.as_ref(), ""),
    };
    if !frac.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    if !(int_part.starts_with(|c: char| c.is_ascii_digit()) || int_part.is_empty() && !frac.is_empty()) {
        return None;
    }
    if !int_part.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    if frac.chars().any(|c| c != '0') {
        return None; // 정수가 아니다
    }
    let digits = int_part.trim_start_matches('0');
    if digits.len() > 15 {
        return None;
    }
    let value: i64 = if digits.is_empty() { 0 } else { digits.parse().ok()? };
    if value > 999_999_999_999_999 {
        return None;
    }
    Some(if neg { -value } else { value })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns() {
        assert_eq!(col_index("A1"), 1);
        assert_eq!(col_index("X27"), 24);
        assert_eq!(col_index("AB3"), 28);
        assert_eq!(col_name(1), "A");
        assert_eq!(col_name(24), "X");
        assert_eq!(col_name(28), "AB");
    }

    #[test]
    fn won_parsing_like_dotnet() {
        assert_eq!(parse_won("1,0,00"), None);
        assert_eq!(parse_won("1,234,567"), Some(1_234_567));
        assert_eq!(parse_won("-500"), Some(-500));
        assert_eq!(parse_won("500-"), Some(-500));
        assert_eq!(parse_won("(1,000)"), Some(-1000));
        assert_eq!(parse_won("100.00"), Some(100));
        assert_eq!(parse_won("0"), Some(0));
        assert_eq!(parse_won("12.5"), None);
        assert_eq!(parse_won("abc"), None);
        assert_eq!(parse_won(""), None);
        assert_eq!(parse_won("1e5"), None);
        assert_eq!(parse_won("1000000000000000"), None);
        assert_eq!(parse_won("999999999999999"), Some(999_999_999_999_999));
    }

    #[test]
    fn header_cleaning() {
        assert_eq!(clean("17.성명"), "성명");
        assert_eq!(clean("기 타 비 과 세"), "기타비과세");
        assert_eq!(clean(" 식 대 "), "식대");
    }

    #[test]
    fn targets() {
        assert_eq!(resolve_target("worksheets/sheet1.xml"), "xl/worksheets/sheet1.xml");
        assert_eq!(resolve_target("/xl/worksheets/sheet2.xml"), "xl/worksheets/sheet2.xml");
        assert_eq!(resolve_target("../xl/worksheets/s.xml"), "xl/worksheets/s.xml");
    }

    #[test]
    fn grouping() {
        assert_eq!(num(8_251_690), "8,251,690");
        assert_eq!(num(-1_000), "-1,000");
        assert_eq!(num(0), "0");
    }
}
