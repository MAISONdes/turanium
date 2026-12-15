//! Küçük bir hesap makinesi: + - * / % ^ ve parantez.
//! Ondalık ayırıcı olarak hem "." hem "," kabul edilir.

pub fn eval(input: &str) -> Option<f64> {
    let s: Vec<char> = input.chars().filter(|c| !c.is_whitespace()).collect();
    // Sadece sayıdan ibaret girişi ("2024") hesap sayma; bir işlem olmalı.
    let has_op = s.iter().skip(1).any(|c| "+-*/%^x×÷".contains(*c));
    if s.is_empty() || !has_op || !s.iter().any(|c| c.is_ascii_digit()) {
        return None;
    }
    let mut p = Parser { s, i: 0 };
    let v = p.expr()?;
    (p.i == p.s.len() && v.is_finite()).then_some(v)
}

pub fn format(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{}", v as i64)
    } else {
        let s = format!("{:.10}", v);
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

struct Parser {
    s: Vec<char>,
    i: usize,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }

    fn expr(&mut self) -> Option<f64> {
        let mut v = self.term()?;
        while let Some(c) = self.peek() {
            match c {
                '+' => { self.i += 1; v += self.term()?; }
                '-' => { self.i += 1; v -= self.term()?; }
                _ => break,
            }
        }
        Some(v)
    }

    fn term(&mut self) -> Option<f64> {
        let mut v = self.power()?;
        while let Some(c) = self.peek() {
            match c {
                '*' | 'x' | '×' => { self.i += 1; v *= self.power()?; }
                '/' | '÷' => {
                    self.i += 1;
                    let d = self.power()?;
                    if d == 0.0 { return None; }
                    v /= d;
                }
                '%' => { self.i += 1; v %= self.power()?; }
                _ => break,
            }
        }
        Some(v)
    }

    fn power(&mut self) -> Option<f64> {
        let base = self.unary()?;
        if self.peek() == Some('^') {
            self.i += 1;
            let exp = self.power()?; // sağdan birleşir: 2^3^2 = 2^9
            return Some(base.powf(exp));
        }
        Some(base)
    }

    fn unary(&mut self) -> Option<f64> {
        match self.peek()? {
            '-' => { self.i += 1; Some(-self.unary()?) }
            '+' => { self.i += 1; self.unary() }
            '(' => {
                self.i += 1;
                let v = self.expr()?;
                if self.peek()? != ')' { return None; }
                self.i += 1;
                Some(v)
            }
            _ => self.number(),
        }
    }

    fn number(&mut self) -> Option<f64> {
        let start = self.i;
        while matches!(self.peek(), Some(c) if c.is_ascii_digit() || c == '.' || c == ',') {
            self.i += 1;
        }
        let text: String = self.s[start..self.i].iter().map(|&c| if c == ',' { '.' } else { c }).collect();
        text.parse().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basics() {
        assert_eq!(eval("2+3*4"), Some(14.0));
        assert_eq!(eval("(2+3)*4"), Some(20.0));
        assert_eq!(eval("2^3^2"), Some(512.0));
        assert_eq!(eval("1,5*2"), Some(3.0));
        assert_eq!(eval("10/4"), Some(2.5));
        assert_eq!(eval("-3+5"), Some(2.0));
        assert_eq!(eval("2024"), None);
        assert_eq!(eval("chrome"), None);
        assert_eq!(eval("1/0"), None);
        assert_eq!(format(2.5), "2.5");
        assert_eq!(format(0.1 + 0.2), "0.3");
    }
}
