//! Search aliases for ordinary TeX and their Unicode equivalents. These
//! compare notation only. They never evaluate, simplify or rewrite a page.

use super::parse::{greek, symbol};

fn alias(name: &str) -> Option<&'static str> {
    greek(name).or_else(|| symbol(name).map(|(value, _)| value)).or(match name {
        "sum" => Some("∑"),
        "prod" => Some("∏"),
        "int" => Some("∫"),
        "iint" => Some("∬"),
        "iiint" => Some("∭"),
        "oint" => Some("∮"),
        "sqrt" => Some("√"),
        "subseteq" => Some("⊆"),
        "supseteq" => Some("⊇"),
        "supset" => Some("⊃"),
        "emptyset" | "varnothing" => Some("∅"),
        "land" | "wedge" => Some("∧"),
        "lor" | "vee" => Some("∨"),
        "neg" => Some("¬"),
        "mapsto" => Some("↦"),
        "Leftrightarrow" | "iff" => Some("⇔"),
        "Leftarrow" => Some("⇐"),
        "otimes" => Some("⊗"),
        "oplus" => Some("⊕"),
        "hbar" => Some("ℏ"),
        "quad" | "qquad" | "left" | "right" | "displaystyle" => Some(""),
        _ => None,
    })
}

/// A compact, case-folded key for substring search. Scan whole control words
/// so e.g. a search for ∈ does not accidentally match \int or \infty.
pub fn search_key(tex: &str) -> String {
    let mut key = String::new();
    let mut source = tex;
    while let Some(c) = source.chars().next() {
        source = &source[c.len_utf8()..];
        match c {
            '\\' => {
                let tail = source.trim_start_matches(|c: char| c.is_ascii_alphabetic());
                let name = &source[..source.len() - tail.len()];
                source = tail;
                if name == "mathbb"
                    && let Some(symbol) = match source.get(..3) {
                        Some("{R}") => Some('ℝ'),
                        Some("{N}") => Some('ℕ'),
                        Some("{C}") => Some('ℂ'),
                        Some("{Z}") => Some('ℤ'),
                        Some("{Q}") => Some('ℚ'),
                        _ => None,
                    }
                {
                    key.push(symbol);
                    source = &source[3..];
                } else if let Some(value) = alias(name) {
                    key.push_str(value);
                } else if name.is_empty() && source.starts_with([',', ';', '!', ':', ' ']) {
                    source = &source[1..];
                } else {
                    key.push('\\');
                    key.push_str(name);
                }
            }
            '{' | '}' | '$' | '&' => {}
            '−' => key.push('-'),
            '⋅' => key.push('·'),
            '²' => key.push_str("^2"),
            '³' => key.push_str("^3"),
            '₀'..='₉' => {
                key.push('_');
                key.push(char::from(b'0' + (c as u32 - '₀' as u32) as u8));
            }
            _ if c.is_whitespace() => {}
            _ => key.push(c),
        }
    }
    key.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_key_matches_glyphs_tex_groups_and_typographic_spacing() {
        for (tex, symbols) in [
            (r"\alpha_{1} - \beta^2 \leq \sqrt{x}", "α₁−β² ≤ √x"),
            (r"\int_{0}^{\infty} x\, dx", "∫_0^∞ x dx"),
            (r"\forall x\in\mathbb{R}", "∀x∈ℝ"),
            (r"\left(\sum_i\phi_i\right)", "(∑_i φ_i)"),
        ] {
            assert_eq!(search_key(tex), search_key(symbols));
        }
        assert!(!search_key(r"\int\infty").contains('∈'));
        assert_eq!(search_key(r"\unknownα"), r"\unknownα");
    }
}
