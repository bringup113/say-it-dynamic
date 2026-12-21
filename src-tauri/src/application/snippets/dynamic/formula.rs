//! 选区中的完整算式。只解析数值与运算符，输出时沿用用户原文。
use super::{decimal, BigInt, BigRational, Zero};

pub(super) fn evaluate(input: &str) -> Option<BigRational> {
    // 开麦前也会检查选区，限制同步计算量和括号嵌套深度。
    if input.len() > 512 || input.contains(['\r', '\n']) {
        return None;
    }
    let mut parser = Parser {
        rest: input.strip_suffix('=').unwrap_or(input),
        binary: false,
    };
    let result = parser.expression(0, 0)?;
    (parser.binary && parser.rest.trim().is_empty()).then_some(result)
}

struct Parser<'a> {
    rest: &'a str,
    binary: bool,
}

impl Parser<'_> {
    // 右侧只吸收更高优先级的运算，同级从左到右。
    fn expression(&mut self, min: u8, depth: u8) -> Option<BigRational> {
        if depth > 24 {
            return None;
        }
        let mut left = self.factor(depth)?;
        loop {
            self.rest = self.rest.trim_start();
            let (op, priority) = match self.rest.chars().next() {
                Some(c @ ('+' | '-' | '−')) => (c, 1),
                Some(c @ ('*' | '×' | '/' | '÷')) => (c, 2),
                _ => break,
            };
            if priority < min {
                break;
            }
            self.binary = true;
            self.rest = &self.rest[op.len_utf8()..];
            let right = self.expression(priority + 1, depth + 1)?;
            match op {
                '+' => left += right,
                '-' | '−' => left -= right,
                '*' | '×' => left *= right,
                _ if right.is_zero() => return None,
                _ => left /= right,
            }
        }
        Some(left)
    }

    fn factor(&mut self, depth: u8) -> Option<BigRational> {
        self.rest = self.rest.trim_start();
        let unsigned = self.rest.strip_prefix(['-', '−']);
        self.rest = unsigned.unwrap_or(self.rest).trim_start();
        let mut value = if let Some(rest) = self.rest.strip_prefix('(') {
            self.rest = rest;
            let value = self.expression(0, depth + 1)?;
            self.rest = self.rest.strip_prefix(')')?;
            value
        } else {
            let end = self
                .rest
                .find(|c: char| !c.is_ascii_digit() && !matches!(c, '.' | ','))
                .unwrap_or(self.rest.len());
            let (token, rest) = self.rest.split_at(end);
            self.rest = rest;
            decimal(token)?
        };
        if let Some(rest) = self.rest.trim_start().strip_prefix('%') {
            value /= BigInt::from(100);
            self.rest = rest;
        }
        Some(if unsigned.is_some() { -value } else { value })
    }
}
