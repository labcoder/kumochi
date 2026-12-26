//! Exact arithmetic on a bounded English expression. No exponentiation, names or evaluation of code.

use num_rational::BigRational as Ratio;

const SMALL: [&str; 20] = [
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
];
const TENS: [&str; 8] = [
    "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
];

pub(super) fn calculate(text: &str) -> Option<Amount> {
    if text.len() > 512 || text.chars().any(char::is_control) {
        return None;
    }
    let text = text.trim().to_ascii_lowercase();
    let text = text.strip_suffix(['?', '.']).unwrap_or(&text).trim_end();
    let explicit = text.starts_with("calculate ");
    let text = [
        "what's ",
        "what’s ",
        "what is ",
        "how much is ",
        "calculate ",
    ]
    .iter()
    .find_map(|prefix| text.strip_prefix(prefix))
    .unwrap_or(text)
    .trim_start();
    if !explicit
        && let Some((a, b)) = text.split_once(['/', '-'])
        && [a, b]
            .iter()
            .all(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()))
    {
        return None;
    }
    let mut parser = Parser {
        rest: text,
        operation: false,
    };
    let answer = parser.expression(0)?;
    (parser.operation && parser.rest.trim().is_empty()).then_some(answer)
}

pub(crate) struct Amount {
    value: Ratio,
    currency: Option<&'static str>,
    bare_percent: bool,
}

impl Amount {
    pub(crate) fn render(&self, about: &str) -> String {
        let money = self.currency.is_some();
        let mut places = if money { 2 } else { 4 };
        let mut scaled = &self.value * Ratio::from_integer(if money { 100 } else { 10_000 }.into());
        while !money && !scaled.is_integer() && scaled.to_integer() == 0.into() {
            scaled *= Ratio::from_integer(10.into());
            places += 1;
        }
        let rounded = scaled.round().to_integer().to_string();
        let mut out = String::new();
        if !scaled.is_integer() {
            out.push_str(about);
            out.push(' ');
        }
        let digits = if let Some(digits) = rounded.strip_prefix('-') {
            out.push('-');
            digits
        } else {
            &rounded
        };
        if let Some(symbol) = self.currency {
            out.push_str(symbol);
        }
        let digits = format!("{digits:0>width$}", width = places + 1);
        let (whole, fraction) = digits.split_at(digits.len() - places);
        for (i, digit) in whole.char_indices() {
            if i > 0 && (whole.len() - i).is_multiple_of(3) {
                out.push(',');
            }
            out.push(digit);
        }
        let fraction = if money {
            fraction
        } else {
            fraction.trim_end_matches('0')
        };
        if !fraction.is_empty() {
            out.push('.');
            out.push_str(fraction);
        }
        out
    }
}

struct Parser<'a> {
    rest: &'a str,
    operation: bool,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> &'a str {
        let s = self.rest.trim_start();
        let Some(first) = s.chars().next() else {
            return "";
        };
        let end = if first.is_ascii_alphabetic() {
            s.find(|c: char| !c.is_ascii_alphabetic())
                .unwrap_or(s.len())
        } else if first.is_ascii_digit() || first == '.' {
            s.find(|c: char| !c.is_ascii_digit() && c != '.' && c != ',')
                .unwrap_or(s.len())
        } else {
            first.len_utf8()
        };
        &s[..end]
    }

    fn eat(&mut self, token: &str) -> bool {
        if self.peek() != token {
            return false;
        }
        self.rest = &self.rest.trim_start()[token.len()..];
        true
    }

    fn expression(&mut self, depth: u8) -> Option<Amount> {
        let mut left = self.product(depth)?;
        loop {
            let add = self.eat("+") || self.eat("plus");
            if !add && !self.eat("-") && !self.eat("−") && !self.eat("minus") {
                return Some(left);
            }
            self.operation = true;
            let mut right = self.product(depth)?;
            if right.bare_percent {
                right.value *= &left.value;
                right.currency = left.currency;
            }
            if left.currency != right.currency {
                return None;
            }
            left.value += if add { right.value } else { -right.value };
            left.bare_percent = false;
        }
    }

    fn product(&mut self, depth: u8) -> Option<Amount> {
        let mut left = self.factor(depth)?;
        loop {
            let op = self.peek();
            let divide = match op {
                "*" | "×" | "x" | "times" | "multiplied" => false,
                "/" | "÷" | "over" | "divided" => true,
                _ => return Some(left),
            };
            self.eat(op);
            self.operation = true;
            left.bare_percent = false;
            if matches!(op, "multiplied" | "divided") && !self.eat("by") {
                return None;
            }
            let right = self.factor(depth)?;
            if divide {
                if right.value == Ratio::default() {
                    return None;
                }
                if right.currency.is_some() {
                    if left.currency != right.currency {
                        return None;
                    }
                    left.currency = None;
                }
                left.value /= right.value;
            } else {
                if left.currency.is_some() && right.currency.is_some() {
                    return None;
                }
                left.currency = left.currency.or(right.currency);
                left.value *= right.value;
            }
        }
    }

    fn factor(&mut self, depth: u8) -> Option<Amount> {
        if depth > 16 {
            return None;
        }
        let negative = self.eat("-") || self.eat("−") || self.eat("negative") || self.eat("minus");
        let mut amount = if self.eat("(") {
            let inner = self.expression(depth + 1)?;
            self.eat(")").then_some(inner)?
        } else {
            self.amount()?
        };
        if negative {
            amount.value = -amount.value;
        }
        if self.eat("%") || self.eat("percent") {
            self.operation = true;
            if amount.currency.is_some() {
                return None;
            }
            amount.value /= Ratio::from_integer(100.into());
            let discount = self.eat("off");
            amount.bare_percent = !discount && !self.eat("of");
            if !amount.bare_percent {
                let base = self.factor(depth + 1)?;
                if discount {
                    amount.value = Ratio::from_integer(1.into()) - amount.value;
                }
                amount.value *= base.value;
                amount.currency = base.currency;
            }
        }
        Some(amount)
    }

    fn amount(&mut self) -> Option<Amount> {
        let mut currency = ["$", "£", "€"].into_iter().find(|s| self.eat(s));
        let mut value = self.number()?;
        if self.eat("and") {
            if !self.eat("a") || !self.eat("half") {
                return None;
            }
            value += Ratio::new(1.into(), 2.into());
        }
        if currency.is_none() {
            if self.eat("dollar") || self.eat("dollars") {
                currency = Some("$");
                if self.eat("and") {
                    let cents = self.number()?;
                    let hundred = Ratio::from_integer(100.into());
                    if !value.is_integer()
                        || !cents.is_integer()
                        || cents >= hundred
                        || !(self.eat("cent") || self.eat("cents"))
                    {
                        return None;
                    }
                    value += cents / hundred;
                }
            } else if self.eat("cent") || self.eat("cents") {
                currency = Some("$");
                value /= Ratio::from_integer(100.into());
            }
        }
        Some(Amount {
            value,
            currency,
            bare_percent: false,
        })
    }

    fn number(&mut self) -> Option<Ratio> {
        let token = self.peek();
        let (whole, fraction) = if token.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
            self.eat(token);
            let (whole, fraction) = token.split_once('.').unwrap_or((token, ""));
            if token.ends_with('.') || !fraction.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            if whole.contains(',') {
                let mut groups = whole.split(',');
                if !(1..=3).contains(&groups.next()?.len()) || groups.any(|g| g.len() != 3) {
                    return None;
                }
            }
            (whole.replace(',', ""), fraction.to_owned())
        } else {
            let mut n = self.thousands()?;
            if (1..1000).contains(&n) && self.eat("million") {
                n = n * 1_000_000 + self.tail(Self::thousands)?;
            }
            if !self.eat("point") {
                return Some(Ratio::from_integer(n.into()));
            }
            let mut fraction = String::new();
            while let Some(digit) = self.index(&SMALL[..10]) {
                fraction.push(char::from_digit(digit, 10)?);
            }
            if fraction.is_empty() {
                return None;
            }
            (n.to_string(), fraction)
        };
        if fraction.is_empty() {
            return Some(Ratio::from_integer(whole.parse().ok()?));
        }
        Some(Ratio::new(
            format!("{whole}{fraction}").parse().ok()?,
            format!("1{}", "0".repeat(fraction.len())).parse().ok()?,
        ))
    }

    fn index(&mut self, words: &[&str]) -> Option<u32> {
        let word = self.peek();
        let i = words.iter().position(|&s| word == s)?;
        self.eat(word);
        u32::try_from(i).ok()
    }

    fn group(&mut self) -> Option<u32> {
        let n = self.below_hundred()?;
        if n == 0 || n > 9 || !self.eat("hundred") {
            return Some(n);
        }
        Some(n * 100 + self.tail(Self::below_hundred)?)
    }

    fn thousands(&mut self) -> Option<u32> {
        let n = self.group()?;
        if n > 0 && self.eat("thousand") {
            return Some(n * 1000 + self.tail(Self::group)?);
        }
        Some(n)
    }

    fn tail(&mut self, parse: fn(&mut Self) -> Option<u32>) -> Option<u32> {
        let before = self.rest;
        self.eat("and");
        match parse(self) {
            None if self.rest == before => Some(0),
            Some(0) | None => None,
            n => n,
        }
    }

    fn below_hundred(&mut self) -> Option<u32> {
        if let Some(n) = self.index(&SMALL) {
            return Some(n);
        }
        let tens = (self.index(&TENS)? + 2) * 10;
        if self.rest.starts_with('-') && self.rest[1..].starts_with(char::is_alphabetic) {
            self.rest = &self.rest[1..];
            return Some(tens + self.index(&SMALL[1..10])? + 1);
        }
        Some(tens + self.index(&SMALL[1..10]).map_or(0, |n| n + 1))
    }
}
