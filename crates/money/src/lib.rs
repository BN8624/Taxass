use std::borrow::Cow;

pub fn ungroup(text: &str) -> Option<Cow<'_, str>> {
    if !text.contains(',') {
        return Some(Cow::Borrowed(text));
    }
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
    let mut groups = whole.split(',');
    let first = groups.next()?;
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    ((1..=3).contains(&first.len()) && digits(first) && groups.all(|g| g.len() == 3 && digits(g)) && digits(fraction))
        .then(|| Cow::Owned(text.replace(',', "")))
}

#[cfg(test)]
mod tests {
    #[test]
    fn separators_must_be_thousands() {
        for bad in ["1,0,00", "1,,000", "1,", "1234,567", ",123", "1.2,345", "12,34.0", "1,000,0"] {
            assert!(super::ungroup(bad).is_none(), "{bad}");
        }
        for (raw, value) in [("0", "0"), ("-1,000.50", "-1000.50"), ("+12,000,005", "+12000005"), ("12345", "12345")] {
            assert_eq!(super::ungroup(raw).as_deref(), Some(value));
        }
    }
}
