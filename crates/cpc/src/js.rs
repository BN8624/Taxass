//! 원본 건별산출(HTML/JS)과 같은 결과를 내기 위한 JavaScript 숫자·문자열 동작 재현.
//!
//! 배분 결과가 원본과 1원 단위까지 같아야 하므로, 부동소수점 계산 순서와
//! 반올림 규칙을 JavaScript와 똑같이 맞춘다.

/// `Math.round`: 0.5는 양의 무한대 쪽으로 올린다.
pub fn round(x: f64) -> f64 {
    let f = x.floor();
    if x - f >= 0.5 { f + 1.0 } else { f }
}

/// 원본의 `randGen(seed)`. 32비트 정수 LCG이며 시드는 UTF-16 코드 단위로 해시한다.
#[derive(Debug, Clone)]
pub struct Rand {
    h: i32,
}

impl Rand {
    pub fn new(seed: &str) -> Self {
        let mut h: i32 = 0;
        for unit in seed.encode_utf16() {
            h = 31i32.wrapping_mul(h).wrapping_add(i32::from(unit));
        }
        Self { h }
    }

    pub fn next_f64(&mut self) -> f64 {
        self.h = self.h.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        f64::from(self.h as u32) / 4_294_967_296.0
    }
}

/// `Number.prototype.toLocaleString()`(en-US/ko-KR 공통)의 정수 표기: 세 자리마다 쉼표.
pub fn group(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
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

/// `x.toFixed(1)`. 이진 값이 정확히 중간(…25, …75)일 때 JavaScript는 올리고 Rust 서식은 짝수로 맞추므로 따로 처리한다.
pub fn to_fixed_1(x: f64) -> String {
    let scaled = x * 10.0;
    if x >= 0.0 && scaled - scaled.floor() == 0.5 {
        let n = scaled.floor() as i64 + 1;
        return format!("{}.{}", n / 10, n % 10);
    }
    format!("{x:.1}")
}

/// `String.prototype.trim()`: 유니코드 공백에 더해 BOM(U+FEFF)도 지운다.
pub fn trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

/// `parseInt(s) || ""`에 해당하는 값: 앞쪽 숫자를 읽고, 없거나 0이면 `None`.
pub fn parse_int_nonzero(s: &str) -> Option<i64> {
    let t = trim(s);
    let digits: String = t.chars().take_while(char::is_ascii_digit).collect();
    match digits.parse::<i64>() {
        Ok(0) | Err(_) => None,
        Ok(n) => Some(n),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn math_round_matches_js() {
        assert_eq!(round(2.5), 3.0);
        assert_eq!(round(-2.5), -2.0);
        assert_eq!(round(2.4999), 2.0);
        assert_eq!(round(0.0), 0.0);
    }

    #[test]
    fn grouping() {
        assert_eq!(group(0), "0");
        assert_eq!(group(999), "999");
        assert_eq!(group(1000), "1,000");
        assert_eq!(group(1_234_567), "1,234,567");
        assert_eq!(group(-1_000), "-1,000");
    }

    #[test]
    fn to_fixed_rounds_ties_up() {
        assert_eq!(to_fixed_1(12.25), "12.3");
        assert_eq!(to_fixed_1(12.75), "12.8");
        assert_eq!(to_fixed_1(25.0), "25.0");
        assert_eq!(to_fixed_1(100.0 / 3.0), "33.3");
    }

    #[test]
    fn parse_int_like_js() {
        assert_eq!(parse_int_nonzero("14"), Some(14));
        assert_eq!(parse_int_nonzero("014"), Some(14));
        assert_eq!(parse_int_nonzero(""), None);
        assert_eq!(parse_int_nonzero("0"), None);
        assert_eq!(parse_int_nonzero("12ab"), Some(12));
    }

    #[test]
    fn rand_first_values_are_stable() {
        // 같은 시드에서 같은 순열이 나오는지(원본 JS 값과의 일치는 골든 테스트에서 확인)
        let mut a = Rand::new("golden-normal-mid");
        let mut b = Rand::new("golden-normal-mid");
        for _ in 0..10 {
            assert_eq!(a.next_f64().to_bits(), b.next_f64().to_bits());
        }
        let v = Rand::new("건별").next_f64();
        assert!((0.0..1.0).contains(&v));
    }
}
