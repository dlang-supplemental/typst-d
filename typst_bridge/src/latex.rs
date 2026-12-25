//! Lightweight deterministic LaTeX math -> Typst math converter.
//! Runs offline with zero JS/WebView dependencies.

/// Convert a LaTeX math snippet (optionally wrapped in `$..$`, `$$..$$`, `\(..\)`, or `\[..\]`)
/// into Typst math syntax.
pub fn latex_to_typst(input: &str) -> String {
    let trimmed = input.trim();
    let inner = strip_delimiters(trimmed);
    let mut parser = Parser::new(inner);
    parser.parse_seq(None)
}

fn strip_delimiters(s: &str) -> &str {
    if let Some(rest) = s.strip_prefix("$$").and_then(|r| r.strip_suffix("$$")) {
        return rest.trim();
    }
    if let Some(rest) = s.strip_prefix("\\[").and_then(|r| r.strip_suffix("\\]")) {
        return rest.trim();
    }
    if let Some(rest) = s.strip_prefix("\\(").and_then(|r| r.strip_suffix("\\)")) {
        return rest.trim();
    }
    if let Some(rest) = s.strip_prefix('$').and_then(|r| r.strip_suffix('$')) {
        if !rest.contains('$') {
            return rest.trim();
        }
    }
    s
}

struct Parser<'a> {
    s: &'a str,
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(s: &'a str) -> Self {
        Self { s, pos: 0 }
    }

    fn peek(&self) -> Option<char> {
        self.s[self.pos..].chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(c) if c.is_whitespace()) {
            self.bump();
        }
    }

    fn parse_seq(&mut self, stop_at: Option<char>) -> String {
        let mut out = String::new();
        while let Some(ch) = self.peek() {
            if Some(ch) == stop_at {
                self.bump();
                break;
            }
            if ch == '\\' {
                self.bump();
                let frag = self.parse_command();
                push_with_spacing(&mut out, &frag);
            } else if ch == '{' {
                self.bump();
                let inner = self.parse_seq(Some('}'));
                out.push('(');
                out.push_str(inner.trim());
                out.push(')');
            } else if ch == '^' || ch == '_' {
                self.bump();
                out.push(ch);
                self.skip_ws();
                if self.peek() == Some('{') {
                    self.bump();
                    let inner = self.parse_seq(Some('}'));
                    out.push('(');
                    out.push_str(inner.trim());
                    out.push(')');
                } else if self.peek() == Some('\\') {
                    self.bump();
                    let frag = self.parse_command();
                    out.push_str(&frag);
                } else if let Some(arg) = self.bump() {
                    out.push(arg);
                }
            } else if ch == '&' {
                self.bump();
                out.push_str(", ");
            } else {
                self.bump();
                out.push(ch);
            }
        }
        cleanup_spaces(&out)
    }

    fn parse_braced(&mut self) -> String {
        self.skip_ws();
        if self.peek() == Some('{') {
            self.bump();
            self.parse_seq(Some('}')).trim().to_string()
        } else if self.peek() == Some('\\') {
            self.bump();
            self.parse_command()
        } else if let Some(c) = self.bump() {
            c.to_string()
        } else {
            String::new()
        }
    }

    fn parse_raw_braced(&mut self) -> String {
        self.skip_ws();
        if self.peek() != Some('{') {
            return String::new();
        }
        self.bump();
        let start = self.pos;
        let mut depth = 1usize;
        while let Some(c) = self.bump() {
            if c == '{' {
                depth += 1;
            } else if c == '}' {
                depth -= 1;
                if depth == 0 {
                    return self.s[start..self.pos - 1].to_string();
                }
            }
        }
        self.s[start..].to_string()
    }

    fn parse_command(&mut self) -> String {
        let Some(first) = self.peek() else {
            return String::new();
        };
        if !first.is_ascii_alphabetic() {
            self.bump();
            return match first {
                '\\' => "\\ ".to_string(),
                ',' => "thin ".to_string(),
                ';' => "med ".to_string(),
                ':' => "med ".to_string(),
                '!' => String::new(),
                '{' => "{".to_string(),
                '}' => "}".to_string(),
                ' ' => " ".to_string(),
                _ => first.to_string(),
            };
        }
        let start = self.pos;
        while matches!(self.peek(), Some(c) if c.is_ascii_alphabetic()) {
            self.bump();
        }
        let name = &self.s[start..self.pos];
        match name {
            "frac" | "dfrac" | "tfrac" => {
                let num = self.parse_braced();
                let den = self.parse_braced();
                format!("({num})/({den})")
            }
            "sqrt" => {
                self.skip_ws();
                if self.peek() == Some('[') {
                    self.bump();
                    let deg = self.parse_seq(Some(']'));
                    let body = self.parse_braced();
                    format!("root({deg}, {body})")
                } else {
                    let body = self.parse_braced();
                    format!("sqrt({body})")
                }
            }
            "text" | "textrm" | "mathrm" | "operatorname" => {
                let txt = self.parse_raw_braced();
                let escaped = txt.replace('\\', "\\\\").replace('"', "\\\"");
                format!("\"{escaped}\"")
            }
            "mathbb" => {
                let body = self.parse_raw_braced();
                format!("bb({body})")
            }
            "mathbf" | "boldsymbol" | "bm" => {
                let body = self.parse_braced();
                format!("bold({body})")
            }
            "mathcal" => {
                let body = self.parse_raw_braced();
                format!("cal({body})")
            }
            "hat" => format!("hat({})", self.parse_braced()),
            "bar" | "overline" => format!("overline({})", self.parse_braced()),
            "tilde" => format!("tilde({})", self.parse_braced()),
            "vec" => format!("arrow({})", self.parse_braced()),
            "dot" => format!("dot({})", self.parse_braced()),
            "ddot" => format!("dot.double({})", self.parse_braced()),
            "left" | "right" | "big" | "Big" | "bigg" | "Bigg" => {
                self.skip_ws();
                if self.peek() == Some('.') {
                    self.bump();
                    String::new()
                } else {
                    String::new()
                }
            }
            "begin" => {
                let env = self.parse_raw_braced();
                self.parse_environment(&env)
            }
            "end" => {
                let _ = self.parse_raw_braced();
                String::new()
            }
            // Common symbols & functions mapped straight to Typst identifiers
            "cdot" => "dot.op".into(),
            "times" => "times".into(),
            "div" => "div".into(),
            "pm" => "plus.minus".into(),
            "mp" => "minus.plus".into(),
            "leq" | "le" => "<=".into(),
            "geq" | "ge" => ">=".into(),
            "neq" | "ne" => "!=".into(),
            "approx" => "approx".into(),
            "equiv" => "equiv".into(),
            "sim" => "tilde.op".into(),
            "propto" => "prop".into(),
            "infty" => "oo".into(),
            "partial" => "diff".into(),
            "nabla" => "nabla".into(),
            "forall" => "forall".into(),
            "exists" => "exists".into(),
            "in" => "in".into(),
            "notin" => "in.not".into(),
            "subset" => "subset".into(),
            "subseteq" => "subset.eq".into(),
            "supset" => "supset".into(),
            "supseteq" => "supset.eq".into(),
            "cup" => "union".into(),
            "cap" => "sect".into(),
            "emptyset" | "varnothing" => "emptyset".into(),
            "to" | "rightarrow" => "->".into(),
            "leftarrow" => "<-".into(),
            "leftrightarrow" => "<->".into(),
            "Rightarrow" => "=>".into(),
            "Leftarrow" => "<=".into(),
            "Leftrightarrow" | "iff" => "<=>".into(),
            "mapsto" => "|->".into(),
            "sum" => "sum".into(),
            "prod" => "product".into(),
            "int" => "integral".into(),
            "iint" => "integral.double".into(),
            "iiint" => "integral.triple".into(),
            "oint" => "integral.cont".into(),
            "lim" => "lim".into(),
            "ldots" | "cdots" | "dots" => "...".into(),
            "quad" => "quad".into(),
            "qquad" => "wide".into(),
            "varepsilon" => "epsilon".into(),
            "varphi" => "phi.alt".into(),
            "vartheta" => "theta.alt".into(),
            "varrho" => "rho.alt".into(),
            "ell" => "ell".into(),
            // Greek & standard math functions keep their exact Typst names
            "alpha" | "beta" | "gamma" | "delta" | "epsilon" | "zeta" | "eta" | "theta"
            | "iota" | "kappa" | "lambda" | "mu" | "nu" | "xi" | "pi" | "rho" | "sigma"
            | "tau" | "upsilon" | "phi" | "chi" | "psi" | "omega" | "Gamma" | "Delta"
            | "Theta" | "Lambda" | "Xi" | "Pi" | "Sigma" | "Upsilon" | "Phi" | "Psi"
            | "Omega" | "sin" | "cos" | "tan" | "cot" | "sec" | "csc" | "arcsin" | "arccos"
            | "arctan" | "sinh" | "cosh" | "tanh" | "log" | "ln" | "exp" | "max" | "min"
            | "sup" | "inf" | "det" | "dim" | "ker" | "deg" | "gcd" | "arg" => name.to_string(),
            other => other.to_string(),
        }
    }

    fn parse_environment(&mut self, env: &str) -> String {
        let end_marker = format!("\\end{{{env}}}");
        let start = self.pos;
        let body = if let Some(rel) = self.s[start..].find(&end_marker) {
            let b = &self.s[start..start + rel];
            self.pos = start + rel + end_marker.len();
            b
        } else {
            let b = &self.s[start..];
            self.pos = self.s.len();
            b
        };
        let rows: Vec<String> = body
            .split("\\\\")
            .map(str::trim)
            .filter(|r| !r.is_empty())
            .map(|r| {
                r.split('&')
                    .map(|cell| latex_to_typst(cell.trim()))
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .collect();
        let joined = rows.join("; ");
        match env {
            "pmatrix" => format!("mat(delim: \"(\", {joined})"),
            "bmatrix" => format!("mat(delim: \"[\", {joined})"),
            "vmatrix" => format!("mat(delim: \"|\", {joined})"),
            "matrix" => format!("mat({joined})"),
            "cases" => format!("cases({joined})"),
            "align" | "align*" | "aligned" => rows.join(" \\\n"),
            _ => rows.join(" \\\n"),
        }
    }
}

fn push_with_spacing(out: &mut String, frag: &str) {
    if frag.is_empty() {
        return;
    }
    let need_space = out
        .chars()
        .last()
        .is_some_and(|c| c.is_ascii_alphanumeric())
        && frag
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric());
    if need_space {
        out.push(' ');
    }
    out.push_str(frag);
}

fn cleanup_spaces(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = false;
    for ch in s.chars() {
        if ch == ' ' {
            if !prev_space && !out.is_empty() {
                out.push(' ');
            }
            prev_space = true;
        } else {
            prev_space = false;
            out.push(ch);
        }
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_common_formulas() {
        assert_eq!(latex_to_typst(r"$\frac{a}{b}$"), "(a)/(b)");
        assert_eq!(latex_to_typst(r"\sqrt{x+1}"), "sqrt(x+1)");
        assert_eq!(latex_to_typst(r"$$\alpha + \beta \leq \infty$$"), "alpha + beta <= oo");
        assert_eq!(
            latex_to_typst(r"\begin{pmatrix}1 & 2 \\ 3 & 4\end{pmatrix}"),
            "mat(delim: \"(\", 1, 2; 3, 4)"
        );
    }
}
