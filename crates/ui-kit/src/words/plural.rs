//! Which form of a text goes with a number. Every language file says it itself, in the C of
//! gettext, such as `n%10==1 && n%100!=11 ? 0 : 1`.

/// From loose to tight. A sign comes before those that it begins with.
const SIGNS: [&[&str]; 6] = [
    &["||"],
    &["&&"],
    &["==", "!="],
    &["<=", ">=", "<", ">"],
    &["+", "-"],
    &["*", "/", "%"],
];

/// The number of the form for `n` things. The error says what is wrong with the rule.
pub fn form(rule: &str, n: u64) -> Result<u64, String> {
    let mut reader = Reader { rest: rule, n };
    let form = reader.choice()?;
    match reader.rest.trim() {
        "" => Ok(form),
        rest => Err(format!("{rest:?} is not understood")),
    }
}

/// Works out the value while it reads.
struct Reader<'a> {
    rest: &'a str,
    n: u64,
}

impl Reader<'_> {
    fn eats(&mut self, token: &str) -> bool {
        match self.rest.trim_start().strip_prefix(token) {
            Some(rest) => self.rest = rest,
            None => return false,
        }
        true
    }

    fn expect(&mut self, token: &str) -> Result<(), String> {
        match self.eats(token) {
            true => Ok(()),
            false => Err(format!("{token:?} is missing before {:?}", self.rest)),
        }
    }

    fn choice(&mut self) -> Result<u64, String> {
        let value = self.signs(0)?;
        if !self.eats("?") {
            return Ok(value);
        }
        let yes = self.choice()?;
        self.expect(":")?;
        let no = self.choice()?;
        Ok(if value != 0 { yes } else { no })
    }

    fn signs(&mut self, level: usize) -> Result<u64, String> {
        let Some(signs) = SIGNS.get(level) else {
            return self.single();
        };
        let mut left = self.signs(level + 1)?;
        while let Some(sign) = signs.iter().find(|sign| self.eats(sign)) {
            let right = self.signs(level + 1)?;
            left = match *sign {
                "||" => u64::from(left != 0 || right != 0),
                "&&" => u64::from(left != 0 && right != 0),
                "==" => u64::from(left == right),
                "!=" => u64::from(left != right),
                "<=" => u64::from(left <= right),
                ">=" => u64::from(left >= right),
                "<" => u64::from(left < right),
                ">" => u64::from(left > right),
                "+" => left.wrapping_add(right),
                "-" => left.wrapping_sub(right),
                "*" => left.wrapping_mul(right),
                "/" => left.checked_div(right).ok_or("it divides by zero")?,
                _ => left.checked_rem(right).ok_or("it divides by zero")?,
            };
        }
        Ok(left)
    }

    fn single(&mut self) -> Result<u64, String> {
        if self.eats("!") {
            return Ok(u64::from(self.single()? == 0));
        }
        if self.eats("(") {
            let value = self.choice()?;
            self.expect(")")?;
            return Ok(value);
        }
        if self.eats("n") {
            return Ok(self.n);
        }
        let text = self.rest.trim_start();
        let end = text.find(|c: char| !c.is_ascii_digit());
        let (digits, rest) = text.split_at(end.unwrap_or(text.len()));
        self.rest = rest;
        (digits.parse()).map_err(|_| format!("a number or n is missing before {rest:?}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn forms<const N: usize>(rule: &str, numbers: [u64; N]) -> [u64; N] {
        numbers.map(|n| form(rule, n).unwrap())
    }

    /// The rules are those of gettext's manual, "Additional functions for plural forms".
    #[test]
    fn the_rules_of_other_languages_choose_as_they_do() {
        assert_eq!(forms("0", [0, 1, 2, 100]), [0; 4]);
        assert_eq!(forms("n != 1", [0, 1, 2, 100]), [1, 0, 1, 1]);
        let french = "n>1";
        assert_eq!(forms(french, [0, 1, 2, 100]), [0, 0, 1, 1]);
        let polish = "n==1 ? 0 : \
            n%10>=2 && n%10<=4 && (n%100<10 || n%100>=20) ? 1 : 2";
        assert_eq!(
            forms(polish, [0, 1, 2, 4, 5, 12, 14, 21, 22, 25, 102, 112]),
            [2, 0, 1, 1, 2, 2, 2, 2, 1, 2, 1, 2]
        );
        let arabic = "n==0 ? 0 : n==1 ? 1 : n==2 ? 2 : n%100>=3 && n%100<=10 ? 3 \
            : n%100>=11 ? 4 : 5";
        assert_eq!(
            forms(arabic, [0, 1, 2, 3, 10, 11, 99, 100, 102, 103, 111]),
            [0, 1, 2, 3, 3, 4, 4, 5, 5, 3, 4]
        );
    }

    #[test]
    fn signs_bind_as_in_c() {
        assert_eq!(form("2+3*4-10/5%3", 0), Ok(12));
        assert_eq!(form("!n && !(n == 3)", 0), Ok(1));
        assert_eq!(form("1 || 1 && 0", 0), Ok(1));
        assert_eq!(form("0 ? 1 : 0 ? 2 : 3", 0), Ok(3));
    }

    #[test]
    fn a_rule_that_is_not_c_says_what_is_wrong() {
        for (rule, problem) in [
            ("", "a number or n is missing before \"\""),
            ("n = 1", "\"= 1\" is not understood"),
            ("n is 1", "\"is 1\" is not understood"),
            ("n ? 1", "\":\" is missing before \"\""),
            ("(n > 1", "\")\" is missing before \"\""),
            ("5 % (n - n)", "it divides by zero"),
        ] {
            assert_eq!(form(rule, 1), Err(problem.into()), "{rule}");
        }
    }
}
