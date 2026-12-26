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

pub(super) fn calculate(text: &str) -> Option<String> {
    if text.len() > 512 || text.chars().any(char::is_control) {
        return None;
    }
    let text = text.trim().to_ascii_lowercase();
    let text = text.strip_suffix(['?', '.']).unwrap_or(&text).trim_end();
    let text = [
        "what's ",
        "what’s ",
        "what is ",
        "how much is ",
        "calculate ",
    ]
    .iter()
    .find_map(|prefix| text.strip_prefix(prefix))
    .unwrap_or(text);
    let mut parser = Parser(text);
    let answer = parser.expression(0)?;
    parser.0.trim().is_empty().then(|| answer.render())
}

struct Amount {
    value: Ratio,
    currency: Option<&'static str>,
}

impl Amount {
    fn render(self) -> String {
        let mut out = String::new();
        let mut value = self.value;
        if value < Ratio::default() {
            out.push('-');
            value = -value;
        }
        if let Some(symbol) = self.currency {
            out.push_str(symbol);
        }
        let (n, d) = value.into_raw();
        let mut rest = &n % &d;
        let mut digits = String::new();
        while rest != 0.into() && digits.len() < 18 {
            rest *= 10;
            digits.push_str(&(&rest / &d).to_string());
            rest %= &d;
        }
        if rest != 0.into() {
            return format!("{out}{n}/{d}");
        }
        out.push_str(&(n / d).to_string());
        if self.currency.is_some() && digits.len() < 2 {
            digits.push_str(&"00"[digits.len()..]);
        }
        if !digits.is_empty() {
            out.push('.');
            out.push_str(&digits);
        }
        out
    }
}

struct Parser<'a>(&'a str);

impl<'a> Parser<'a> {
    fn peek(&self) -> &'a str {
        let s = self.0.trim_start();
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
        self.0 = &self.0.trim_start()[token.len()..];
        true
    }

    fn expression(&mut self, depth: u8) -> Option<Amount> {
        let mut left = self.product(depth)?;
        loop {
            let add = self.eat("+") || self.eat("plus");
            if !add && !self.eat("-") && !self.eat("−") && !self.eat("minus") {
                return Some(left);
            }
            let right = self.product(depth)?;
            if left.currency != right.currency {
                return None;
            }
            left.value += if add { right.value } else { -right.value };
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
            if amount.currency.is_some() {
                return None;
            }
            amount.value /= Ratio::from_integer(100.into());
            let discount = self.eat("off");
            if discount || self.eat("of") {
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
        Some(Amount { value, currency })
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
            let mut n = self.group()?;
            if n > 0 && self.eat("thousand") {
                n = n * 1000 + self.tail(Self::group)?;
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

    fn tail(&mut self, parse: fn(&mut Self) -> Option<u32>) -> Option<u32> {
        let before = self.0;
        self.eat("and");
        match parse(self) {
            None if self.0 == before => Some(0),
            Some(0) | None => None,
            n => n,
        }
    }

    fn below_hundred(&mut self) -> Option<u32> {
        if let Some(n) = self.index(&SMALL) {
            return Some(n);
        }
        let tens = (self.index(&TENS)? + 2) * 10;
        if self.0.starts_with('-') && self.0[1..].starts_with(char::is_alphabetic) {
            self.0 = &self.0[1..];
            return Some(tens + self.index(&SMALL[1..10])? + 1);
        }
        Some(tens + self.index(&SMALL[1..10]).map_or(0, |n| n + 1))
    }
}
