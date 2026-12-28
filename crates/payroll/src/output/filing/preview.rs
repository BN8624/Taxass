//! 직접 생성한 xlsx의 결과 시트들을 읽는다. 화면에서 별도 집계를 하지 않아 저장 내용과 같다.

use super::*;

pub type Preview = Vec<Vec<(String, bool)>>;
/// 결과 시트 이름과 그 표(작성 안내 제외, 엑셀 시트 순서)
pub type Sheets = Vec<(String, Preview)>;

pub(super) fn part(bytes: &[u8], path: &str) -> Result<Element, String> {
    let mut file = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| e.to_string())?;
    let mut data = Vec::new();
    file.by_name(path).map_err(|e| e.to_string())?.read_to_end(&mut data).map_err(|e| e.to_string())?;
    xml::parse(&data)
}

/// 결과 시트마다 표를 읽는다. 시트 파일은 sheet1.xml부터 시트 순서대로다.
pub fn preview(bytes: &[u8]) -> Result<Sheets, String> {
    let wb = part(bytes, "xl/workbook.xml")?;
    let names: Vec<String> = wb
        .child("sheets")
        .ok_or("시트 목록이 없습니다.")?
        .children_named("sheet")
        .filter_map(|s| s.attr("name").map(String::from))
        .filter(|n| n != "작성 안내")
        .collect();
    names
        .into_iter()
        .enumerate()
        .map(|(i, name)| Ok((name, sheet_preview(bytes, &format!("xl/worksheets/sheet{}.xml", i + 1))?)))
        .collect()
}

/// 각 칸은 (표시 문자열, 당초값 여부)다. 빈칸과 0원(-)을 구분하고 숨긴 열·행은 건너뛴다.
fn sheet_preview(bytes: &[u8], path: &str) -> Result<Preview, String> {
    let sheet = part(bytes, path)?;
    let styles = part(bytes, "xl/styles.xml")?;
    let strings: Vec<String> = part(bytes, "xl/sharedStrings.xml")?.children_named("si").map(Element::text).collect();
    let fonts: Vec<_> = styles
        .child("fonts")
        .ok_or("글꼴 정보가 없습니다.")?
        .elements()
        .map(|font| font.child("color").and_then(|c| c.attr("rgb")) == Some(RED))
        .collect();
    let formats: Vec<_> = styles
        .child("cellXfs")
        .ok_or("셀 서식이 없습니다.")?
        .elements()
        .map(|xf| {
            let font = xf.attr("fontId").and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
            let format = xf.attr("numFmtId").and_then(|v| v.parse().ok());
            (fonts.get(font) == Some(&true), format)
        })
        .collect();
    let mut index = HashMap::new();
    for col in sheet.child("cols").ok_or("열 정보가 없습니다.")?.children_named("col") {
        if col.attr("hidden") == Some("1") {
            continue;
        }
        let number = col.attr("min").and_then(|s| s.parse::<u32>().ok()).ok_or("열 번호 오류")?;
        index.insert(number, index.len());
    }
    let mut result = Vec::new();
    let mut hidden = vec![];
    for row in sheet.child("sheetData").ok_or("급여 표가 없습니다.")?.children_named("row") {
        let r = row_no(row) as usize;
        if row.attr("hidden") == Some("1") {
            hidden.push(r);
        }
        if !(1..=1_048_576).contains(&r) || r <= result.len() {
            return Err("행 번호 오류".into());
        }
        result.resize_with(r, || vec![Default::default(); index.len()]);
        let out = &mut result[r - 1];
        for c in row.children_named("c") {
            let Some(&i) = index.get(&col_index(c.attr("r").ok_or("셀 주소 오류")?)) else { continue };
            let style = c.attr("s").and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
            let &(red, format) = formats.get(style).ok_or("셀 서식 번호 오류")?;
            let value = c.child("v").map(Element::text).unwrap_or_default();
            let text = match c.attr("t") {
                Some("inlineStr") => c.child("is").map(Element::text).unwrap_or_default(),
                Some("s") => {
                    value.parse::<usize>().ok().and_then(|n| strings.get(n)).ok_or("문자열 번호 오류")?.clone()
                }
                _ if format == Some(shifts::STAR_FORMAT) && !value.is_empty() => value + shifts::STAR,
                _ if format == Some(ACCOUNTING_FORMAT) && !value.is_empty() => {
                    match value.parse::<i64>().map_err(|_| "숫자 형식 오류")? {
                        0 => "-".into(),
                        n if n < 0 => format!("({})", num(-n)),
                        n => num(n),
                    }
                }
                _ => value,
            };
            out[i] = (text, red);
        }
    }
    // 표 아래 작은 표는 화면이 `Ledger::shift_rows`로 따로 그린다. 긴 글이 월별 표의 열을 넓히지 않게 뺀다.
    if let Some(r) = result.iter().position(|row| row.first().is_some_and(|v| v.0.starts_with(crate::shift::TITLE))) {
        result.truncate(r.saturating_sub(1));
        hidden.retain(|h| *h <= result.len());
    }
    for r in hidden.into_iter().rev() {
        result.remove(r - 1);
    }
    Ok(result)
}
