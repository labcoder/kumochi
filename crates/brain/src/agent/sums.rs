//! Translate a bounded subset of everyday arithmetic. Never evaluate the question as fend source.

use fend_core::{Context, Interrupt, SpanKind, evaluate_with_interrupt};
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Default)]
struct Work(AtomicUsize);

impl Interrupt for Work {
    fn should_interrupt(&self) -> bool {
        self.0.fetch_add(1, Ordering::Relaxed) >= 4096
    }
}

fn evaluate(code: &str) -> Option<(String, bool)> {
    let result = evaluate_with_interrupt(code, &mut Context::new(), &Work::default()).ok()?;
    let value = result
        .get_main_result_spans()
        .find(|s| s.kind() == SpanKind::Number)?
        .string();
    let approx = result.get_main_result().starts_with("approx. ");
    let number = value.trim_start_matches('-');
    number
        .bytes()
        .all(|b| b.is_ascii_digit() || b == b'/')
        .then(|| (value.to_owned(), approx))
}

pub(crate) struct Amount {
    fraction: String,
    unit: &'static str,
    approximate: bool,
}

impl Amount {
    pub(crate) fn render(&self, about: &str) -> Option<String> {
        let money = matches!(self.unit, "$" | "£" | "€");
        let abs = self.fraction.trim_start_matches('-');
        let tiny = abs
            .split_once('/')
            .map_or(0, |(n, d)| d.len().saturating_sub(n.len()) + 1);
        let places = if money { 2 } else { 4.max(tiny) };
        let scale = "0".repeat(places);
        let (digits, rounded) = evaluate(&format!("({abs}) * 1{scale} as 0 dp"))?;
        let mut value = format!("{digits:0>width$}", width = places + 1);
        let point = value.len() - places;
        value.insert(point, '.');
        for i in (1..point).rev().skip(2).step_by(3) {
            value.insert(i, ',');
        }
        let mut out = String::new();
        if rounded || self.approximate {
            out.push_str(about);
            out.push(' ');
        }
        if abs != self.fraction && digits != "0" {
            out.push('-');
        }
        if money {
            out.push_str(self.unit);
            out.push_str(&value);
        } else {
            out.push_str(value.trim_end_matches('0').trim_end_matches('.'));
            if !matches!(self.unit, "" | "%") {
                out.push(' ');
            }
            out.push_str(self.unit);
        }
        Some(out)
    }
}

type Expression = (String, &'static str);

const DIGITS: &str = "zero one two three four five six seven eight nine";
const LEADS: [&str; 5] = [
    "what's ",
    "what’s ",
    "what is ",
    "how much is ",
    "calculate ",
];

pub(super) fn calculate(text: &str) -> Option<Amount> {
    if text.len() > 512 || text.chars().any(char::is_control) {
        return None;
    }
    let text = text.trim();
    let text = text.strip_suffix(['?', '.']).unwrap_or(text).trim_end();
    let lower = text.to_ascii_lowercase();
    let lead = LEADS
        .into_iter()
        .find(|s| lower.starts_with(s))
        .unwrap_or("");
    let input = text[lead.len()..].trim_start();
    if lead != "calculate " && date_like(input) {
        return None;
    }
    let (code, unit) = if let Some((from, to)) = input
        .split_once(" in ")
        .or_else(|| input.split_once(" to "))
    {
        convert(from, to)?
    } else {
        let input = separate(&lower[lead.len()..]);
        let tokens: Vec<_> = input.split_whitespace().collect();
        let mut p = Parser {
            tokens: &tokens,
            ops: 0,
        };
        let (code, unit) = p.expression(0, 1)?;
        if !p.tokens.is_empty() || p.ops > 48 {
            return None;
        }
        match (p.ops, unit) {
            (0, "%") if lead.is_empty() => (code, ""),
            (0, _) => return None,
            (_, "%") => (format!("({code})*100"), "%"),
            _ => (code, unit),
        }
    };
    let (fraction, approximate) = evaluate(&format!("({code}) as fraction"))?;
    Some(Amount {
        fraction,
        unit,
        approximate,
    })
}

fn date_like(s: &str) -> bool {
    s.split([' ', '+', '*', '(', ')']).any(|word| {
        let parts: Vec<_> = word.split(['-', '/']).map(str::parse::<u16>).collect();
        match parts.as_slice() {
            [Ok(1..=12), Ok(1..=31 | 1900..=2100)]
            | [Ok(1..=31 | 1900..=2100), Ok(1..=12)]
            | [Ok(1900..=2100), Ok(1900..=2100)] => word == s,
            [Ok(1..=31), Ok(1..=31), Ok(0..=99 | 1900..=2100)]
            | [Ok(1900..=2100), Ok(1..=12), Ok(1..=31)] => true,
            _ => false,
        }
    })
}

fn convert(from: &str, to: &str) -> Option<Expression> {
    const UNITS: &str = "mm cm m km meters meter feet foot ft inch inches miles mile mph km/h \
        kg g grams gram lb lbs ounces ounce liters liter cups cup ml celsius fahrenheit \
        seconds minutes hours days weeks week GB MB";
    let unit = |s: &str| {
        UNITS
            .split_ascii_whitespace()
            .find(|&u| u == s || u.len() > 2 && u.eq_ignore_ascii_case(s))
    };
    let quantity = |n: &str, u: &str| -> Option<String> {
        let abs = n.strip_prefix('-').unwrap_or(n);
        let signed = if abs == n { "" } else { "-" };
        Some(format!("{signed}{} {}", decimal(abs)?, unit(u)?))
    };
    let value = match from.split_whitespace().collect::<Vec<_>>().as_slice() {
        [n, u] => quantity(n, u)?,
        [n, "feet", m, "inches"] => format!("{} {}", quantity(n, "feet")?, quantity(m, "inches")?),
        [n, u, op @ ("+" | "-"), m, v] => format!("{} {op} {}", quantity(n, u)?, quantity(m, v)?),
        _ => return None,
    };
    let target = unit(to)?;
    Some((format!("{value} to {target}"), target))
}

fn decimal(s: &str) -> Option<String> {
    let (whole, fraction) = s.split_once('.').unwrap_or((s, ""));
    if s.is_empty()
        || s.ends_with('.')
        || !fraction.bytes().all(|c| c.is_ascii_digit())
        || !whole.bytes().all(|c| c.is_ascii_digit() || c == b',')
    {
        return None;
    }
    if whole.contains(',') {
        let mut groups = whole.split(',');
        if !(1..=3).contains(&groups.next()?.len()) || groups.any(|g| g.len() != 3) {
            return None;
        }
    }
    Some(s.replace(',', ""))
}

fn separate(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for (i, c) in input.char_indices() {
        if c == '-'
            && input[..i].ends_with(char::is_alphabetic)
            && input[i + 1..].starts_with(char::is_alphabetic)
        {
            out.push(' ');
        } else if "+-−*×/÷^!%()$£€".contains(c) {
            out.extend([' ', c, ' ']);
        } else {
            out.push(c);
        }
    }
    out
}

struct Parser<'a> {
    tokens: &'a [&'a str],
    ops: usize,
}

impl Parser<'_> {
    fn take(&mut self, choices: &'static str) -> Option<&'static str> {
        let (&head, tail) = self.tokens.split_first()?;
        let word = choices.split_ascii_whitespace().find(|&w| w == head)?;
        self.tokens = tail;
        Some(word)
    }

    fn expression(&mut self, depth: u8, minimum: u8) -> Option<Expression> {
        let (mut code, mut unit) = self.factor(depth)?;
        while let [word, rest @ ..] = self.tokens {
            let (op, precedence) = match *word {
                "+" | "plus" => ("+", 1),
                "-" | "−" | "minus" => ("-", 1),
                "*" | "×" | "times" | "x" | "multiplied" => ("*", 2),
                "/" | "÷" | "over" | "divided" => ("/", 2),
                "mod" => ("mod", 2),
                _ => break,
            };
            if precedence < minimum {
                break;
            }
            self.tokens = rest;
            if matches!(*word, "multiplied" | "divided") {
                self.take("by")?;
            }
            self.ops += 1;
            let (rhs, right_unit) = self.expression(depth, precedence + 1)?;
            if matches!(op, "+" | "-") && right_unit == "%" && unit != "%" {
                code = format!("({code})*(1{op}{rhs})");
                continue;
            }
            unit = match (op, unit, right_unit) {
                ("+" | "-", _, _) if right_unit == unit => unit,
                ("mod", "", "") | ("*" | "/", "" | "%", "" | "%") => "",
                ("*", "" | "%", _) => right_unit,
                ("*" | "/", _, "" | "%") => unit,
                ("/", _, _) if unit == right_unit => "",
                _ => return None,
            };
            code = format!("{code} {op} {rhs}");
        }
        Some((code, unit))
    }

    fn factor(&mut self, depth: u8) -> Option<Expression> {
        if depth > 16 {
            return None;
        }
        let negative = self.take("- − negative minus").is_some();
        let call = self.take("sqrt").unwrap_or("");
        let (mut code, unit) = if !call.is_empty() || self.tokens.first() == Some(&"(") {
            self.take("(")?;
            let (inner, unit) = self.expression(depth + 1, 1)?;
            self.take(")")?;
            if !call.is_empty() && !unit.is_empty() {
                return None;
            }
            self.ops += usize::from(!call.is_empty());
            (format!("{call}({inner})"), unit)
        } else {
            self.amount()?
        };
        if negative {
            code.insert(0, '-');
        }
        if !unit.is_empty() {
            return Some((code, unit));
        }
        match self.tokens {
            ["!", rest @ ..] if code.parse::<u32>().ok()? <= 100 => {
                self.tokens = rest;
                code.push('!');
            }
            ["^", n, rest @ ..] if n.parse::<u32>().ok()? <= 128 && !code.contains('^') => {
                self.tokens = rest;
                code = format!("{code}^{n}");
            }
            ["%" | "percent", tail @ ..] => {
                code = format!("({code}/100)");
                self.tokens = match tail {
                    ["off", rest @ ..] => {
                        code = format!("(1-{code})");
                        rest
                    }
                    ["tip", "on", rest @ ..]
                    | ["discount", "off", rest @ ..]
                    | ["of", rest @ ..] => rest,
                    _ => {
                        self.tokens = tail;
                        return Some((code, "%"));
                    }
                };
                let (base, unit) = self.factor(depth + 1)?;
                self.ops += 1;
                return Some((format!("({code}*{base})"), unit));
            }
            _ => return Some((code, unit)),
        }
        self.ops += 1;
        Some((code, unit))
    }

    fn amount(&mut self) -> Option<Expression> {
        let prefix = self.take("$ £ €");
        let mut n = self.number()?;
        match self.tokens {
            ["and", "a", "half", rest @ ..] => {
                n = format!("({n}+0.5)");
                self.tokens = rest;
            }
            [a, "/", b, rest @ ..] if a.parse::<u32>().is_ok() && !n.contains('.') => {
                if a.parse::<u32>().ok()? >= b.parse().ok()? {
                    return None;
                }
                n = format!("({n} {a}/{b})");
                self.tokens = rest;
            }
            _ => (),
        }
        if let Some(symbol) = prefix {
            return Some((n, symbol));
        }
        if self.take("cent cents").is_some() {
            return Some((format!("({n}/100)"), "$"));
        }
        if self.take("dollar dollars").is_none() {
            return Some((n, ""));
        }
        if self.take("and").is_some() {
            let cents = self.number()?.parse::<u32>().ok()?;
            self.take("cent cents")?;
            if cents >= 100 || !n.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            n = format!("{n}.{cents:02}");
        }
        Some((n, "$"))
    }

    fn number(&mut self) -> Option<String> {
        if let Some(n) = decimal(self.tokens.first()?) {
            self.tokens = &self.tokens[1..];
            return Some(n);
        }
        let mut n = self
            .words(&[("million", 1_000_000), ("thousand", 1000), ("hundred", 100)])?
            .to_string();
        if self.take("point").is_some() {
            n.push('.');
            while let Some(digit) = self.index(DIGITS) {
                n.push(char::from_digit(digit, 10)?);
            }
            if n.ends_with('.') {
                return None;
            }
        }
        Some(n)
    }

    fn index(&mut self, words: &'static str) -> Option<u32> {
        let token = self.take(words)?;
        let n = words.split_ascii_whitespace().position(|s| s == token)?;
        u32::try_from(n).ok()
    }

    fn words(&mut self, scales: &[(&'static str, u32)]) -> Option<u32> {
        if let Some((&(name, scale), rest)) = scales.split_first() {
            let n = self.words(rest)?;
            if n == 0 || n >= 1000 || scale == 100 && n >= 10 || self.take(name).is_none() {
                return Some(n);
            }
            let before = self.tokens;
            self.take("and");
            return match self.words(rest) {
                None if self.tokens == before => Some(n * scale),
                Some(0) | None => None,
                Some(tail) => Some(n * scale + tail),
            };
        }
        if let Some(i) = self.index(DIGITS) {
            return Some(i);
        }
        if let Some(i) = self.index(
            "ten eleven twelve thirteen fourteen fifteen sixteen seventeen eighteen nineteen",
        ) {
            return Some(i + 10);
        }
        let tens = (self.index("twenty thirty forty fifty sixty seventy eighty ninety")? + 2) * 10;
        let ones = self.index("one two three four five six seven eight nine");
        Some(tens + ones.map_or(0, |i| i + 1))
    }
}
