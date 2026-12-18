//! Tiny interpreter for expressions emitted by Taxass. Caller verifies exact canonical
//! formula at each position before evaluation. Never evaluates an arbitrary Excel formula.
use rust_decimal::{Decimal, RoundingStrategy};
type R = Result<Decimal, String>;
pub(super) fn eval(s: &str, resolve: &mut dyn FnMut((u32, u32)) -> R) -> R {
    let mut p = Expr { s: s.trim_start_matches('=').as_bytes(), at: 0, resolve };
    let v = p.sum()?;
    if p.at != p.s.len() {
        return Err("지원하지 않는 수식입니다.".into());
    }
    Ok(v)
}
struct Expr<'a> {
    s: &'a [u8],
    at: usize,
    resolve: &'a mut dyn FnMut((u32, u32)) -> R,
}
impl Expr<'_> {
    fn peek(&self) -> u8 {
        self.s.get(self.at).copied().unwrap_or(0)
    }
    fn take(&mut self, c: u8) -> bool {
        if self.peek() == c {
            self.at += 1;
            true
        } else {
            false
        }
    }
    fn expect(&mut self, c: u8) -> Result<(), String> {
        if self.take(c) { Ok(()) } else { Err("수식 형식 불일치".into()) }
    }
    fn sum(&mut self) -> R {
        let mut v = self.product()?;
        loop {
            if self.take(b'+') {
                v = v.checked_add(self.product()?).ok_or("금액 범위 초과")?
            } else if self.take(b'-') {
                v = v.checked_sub(self.product()?).ok_or("금액 범위 초과")?
            } else {
                return Ok(v);
            }
        }
    }
    fn product(&mut self) -> R {
        let mut v = self.atom()?;
        loop {
            if self.take(b'*') {
                v = v.checked_mul(self.atom()?).ok_or("금액 범위 초과")?
            } else if self.take(b'/') {
                v = v.checked_div(self.atom()?).ok_or("나눗셈 오류")?
            } else {
                return Ok(v);
            }
        }
    }
    fn letters(&mut self) -> &[u8] {
        let start = self.at;
        while self.peek().is_ascii_uppercase() {
            self.at += 1
        }
        &self.s[start..self.at]
    }
    fn cell(&mut self) -> Result<(u32, u32), String> {
        let col = self
            .letters()
            .iter()
            .try_fold(0u32, |n, &c| n.checked_mul(26)?.checked_add(u32::from(c - b'A' + 1)))
            .ok_or("셀 주소 오류")?;
        let a = self.at;
        while self.peek().is_ascii_digit() {
            self.at += 1
        }
        let b = self.at;
        let row = std::str::from_utf8(&self.s[a..b]).unwrap_or("").parse::<u32>().map_err(|_| "셀 주소 오류")?;
        Ok((row.checked_sub(1).ok_or("행 오류")?, col.checked_sub(1).ok_or("열 오류")?))
    }
    fn atom(&mut self) -> R {
        if self.take(b'(') {
            let n = self.sum()?;
            self.expect(b')')?;
            return Ok(n);
        }
        let a = self.at;
        if self.peek().is_ascii_digit() {
            while self.peek().is_ascii_digit() || self.peek() == b'.' {
                self.at += 1
            }
            return std::str::from_utf8(&self.s[a..self.at]).unwrap_or("").parse().map_err(|_| "수식 숫자 오류".into());
        }
        let name = self.letters().to_vec();
        if name.is_empty() {
            return Err("수식 항 누락".into());
        }
        if !self.take(b'(') {
            self.at = a;
            let p = self.cell()?;
            return (self.resolve)(p);
        }
        if name == b"SUM" {
            let (r, c) = self.cell()?;
            self.expect(b':')?;
            let (end, d) = self.cell()?;
            self.expect(b')')?;
            if c != d || end < r || end - r > 12 {
                return Err("기간합계 범위 오류".into());
            }
            return (r..=end).try_fold(Decimal::ZERO, |sum, row| {
                sum.checked_add((self.resolve)((row, c))?).ok_or_else(|| "금액 범위 초과".into())
            });
        }
        let l = self.sum()?;
        self.expect(b',')?;
        let r = self.sum()?;
        self.expect(b')')?;
        match name.as_slice() {
            b"MAX" => Ok(l.max(r)),
            b"MIN" => Ok(l.min(r)),
            b"ROUNDUP" if r.is_zero() => Ok(l.round_dp_with_strategy(0, RoundingStrategy::AwayFromZero)),
            b"ROUNDDOWN" if r.is_zero() => Ok(l.trunc()),
            _ => Err("지원하지 않는 함수".into()),
        }
    }
}
