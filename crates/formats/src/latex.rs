//! Portable LaTeX source for the live page. No TeX engine or filesystem access.
//! Only known math commands pass through. Unknown commands remain visible as
//! escaped text so pasted notes and attachments cannot introduce file commands.

use crate::{Block, Span, equations};
use std::collections::BTreeMap;
use std::fmt::Write as _;

const PREAMBLE: &str = r"\documentclass{article}
\usepackage{amsmath,amssymb}
\begin{document}

";

fn escape(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '\\' => out.push_str(r"\textbackslash{}"),
            '^' => out.push_str(r"\textasciicircum{}"),
            '~' => out.push_str(r"\textasciitilde{}"),
            '#' | '$' | '%' | '&' | '_' | '{' | '}' => {
                out.push('\\');
                out.push(c);
            }
            c if c.is_control() => out.push(' '),
            _ => out.push(c),
        }
    }
    out
}

fn math_source(tex: &str) -> bool {
    const COMMANDS: &str = "
        alpha beta gamma delta epsilon varepsilon zeta eta theta vartheta iota kappa varkappa lambda mu nu xi pi varpi rho varrho sigma
        varsigma tau upsilon phi varphi chi psi omega Gamma Delta Theta Lambda Xi Pi Sigma Upsilon Phi Psi Omega
        frac dfrac tfrac binom dbinom tbinom sqrt overline underline hat widehat tilde widetilde bar dot ddot vec overrightarrow
        overset underset overbrace underbrace boxed text operatorname mathrm mathit mathbf mathsf mathtt mathbb mathcal mathfrak boldsymbol
        sin cos tan cot sec csc arcsin arccos arctan sinh cosh tanh exp log ln lg arg dim det gcd ker lim liminf limsup inf sup min max Pr
        sum prod coprod int iint iiint oint limits nolimits partial nabla infty ell hbar imath jmath Re Im forall exists nexists
        le leq ge geq ne neq approx sim simeq equiv propto pm mp times div cdot ast star circ bullet cap cup setminus subset subseteq
        supset supseteq in notin ni emptyset varnothing land lor neg wedge vee implies iff to mapsto rightarrow leftarrow leftrightarrow
        Rightarrow Leftarrow Leftrightarrow uparrow downarrow longrightarrow Longrightarrow perp parallel mid angle triangle square
        oplus otimes bigcup bigcap bigoplus bigotimes bigwedge bigvee ldots cdots dots vdots ddots
        left right big Big bigg Bigg bigl bigr Bigl Bigr langle rangle lbrace rbrace lvert rvert lVert rVert vert Vert
        quad qquad displaystyle textstyle scriptstyle scriptscriptstyle ref eqref";
    const ENVIRONMENTS: &[&str] = &["aligned", "gathered", "cases", "matrix", "pmatrix", "bmatrix", "Bmatrix", "vmatrix", "Vmatrix"];
    if tex.contains("^^") || tex.contains("\n\n") {
        return false;
    }
    let mut source = tex;
    let mut groups = 0usize;
    let mut environments = Vec::new();
    while let Some(c) = source.chars().next() {
        source = &source[c.len_utf8()..];
        match c {
            '\\' => {
                let name = source.trim_start_matches(|c: char| c.is_ascii_alphabetic());
                let command = &source[..source.len() - name.len()];
                source = name;
                match command {
                    "begin" | "end" => {
                        let Some((env, rest)) = source.strip_prefix('{').and_then(|s| s.split_once('}')) else { return false };
                        if !ENVIRONMENTS.contains(&env) {
                            return false;
                        }
                        if command == "begin" {
                            environments.push(env);
                        } else if environments.pop() != Some(env) {
                            return false;
                        }
                        source = rest;
                    }
                    "" => {
                        let Some(next) = source.chars().next() else { return false };
                        if !r"\{}|,%$&#_!:; ".contains(next) {
                            return false;
                        }
                        source = &source[next.len_utf8()..];
                    }
                    _ if !COMMANDS.split_ascii_whitespace().any(|name| name == command) => return false,
                    _ => {}
                }
            }
            '{' => groups += 1,
            '}' if groups > 0 => groups -= 1,
            '}' | '$' | '%' | '#' => return false,
            '&' if environments.is_empty() => return false,
            c if c.is_control() && !c.is_ascii_whitespace() => return false,
            _ => {}
        }
    }
    groups == 0 && environments.is_empty()
}

fn math(tex: &str) -> String {
    if math_source(tex) { tex.to_owned() } else { format!(r"\text{{\ttfamily {}}}", escape(tex)) }
}

fn image(alt: &str, src: &str) -> String {
    format!(r"\textit{{[{}]}}", escape(if alt.trim().is_empty() { src } else { alt }))
}

/// Export a complete text document. The caller identifies links to this page
/// because resolving paths and moved page IDs belongs to the notebook store.
pub fn document(blocks: &[Block], same_page: impl Fn(&str) -> bool) -> String {
    let mut doc = PREAMBLE.to_owned();
    let equations = equations::list(blocks);
    let mut formulas = equations.iter();
    let mut labels = BTreeMap::new();
    for eq in &equations {
        labels.insert(eq.fallback.as_str(), eq.key());
    }
    for eq in &equations {
        if let Some(label) = eq.unique_label() {
            labels.insert(label, label);
        }
    }
    let render = |spans: &[Span]| {
        let mut line = String::new();
        for span in spans {
            if let Some(src) = &span.image {
                line.push_str(&image(&span.text, src));
            } else if span.math {
                let _ = write!(line, r"\({}\)", math(&span.text));
            } else if let Some(href) = span.link.as_deref()
                && let Some(label) = equations::fragment(href).and_then(|key| labels.get(key))
                && equations::has_default_caption(href, &span.text)
                && same_page(href)
            {
                let _ = write!(line, r"\eqref{{{label}}}");
            } else {
                let mut text = escape(&span.text);
                for (active, name) in [(span.code, "texttt"), (span.bold, "textbf"), (span.italic, "emph"), (span.underline, "underline")] {
                    if active {
                        text = format!(r"\{name}{{{text}}}");
                    }
                }
                line.push_str(&text);
            }
        }
        line
    };
    for block in blocks {
        match block {
            Block::Heading { level, spans } => {
                let name = match level {
                    1 => "section",
                    2 => "subsection",
                    _ => "subsubsection",
                };
                let _ = write!(doc, r"\{name}*{{{}}}", render(spans));
            }
            Block::Paragraph(spans) => doc.push_str(&render(spans)),
            Block::Item { ordered, number, task, spans, .. } => {
                let prefix = match task {
                    Some(true) => r"\(\boxtimes\)".into(),
                    Some(false) => r"\(\square\)".into(),
                    None if *ordered => format!("{number}."),
                    None => r"\textbullet{}".into(),
                };
                let _ = write!(doc, r"\noindent {prefix} {}", render(spans));
            }
            Block::Quote(spans) => {
                let _ = write!(doc, r"\begin{{quote}}{}\end{{quote}}", render(spans));
            }
            Block::Code { text, .. } => {
                for line in text.lines() {
                    let _ = writeln!(doc, r"\noindent\texttt{{{}}}\par", escape(line));
                }
            }
            Block::MathBlock(_) => {
                if let Some(eq) = formulas.next() {
                    let _ = write!(doc, "\\begin{{equation}}\\label{{{}}}\n{}\n\\end{{equation}}", eq.key(), math(eq.tex));
                }
            }
            Block::Table { head, rows } => {
                let columns = rows.iter().map(Vec::len).fold(head.len(), usize::max);
                if columns == 0 {
                    continue;
                }
                let _ = writeln!(doc, r"\begin{{tabular}}{{{}}}", "l".repeat(columns));
                for row in std::iter::once(head).chain(rows) {
                    let cells = row.iter().map(|cell| render(cell)).collect::<Vec<_>>().join(" & ");
                    let _ = writeln!(doc, r"{cells} \\");
                }
                doc.push_str(r"\end{tabular}");
            }
            Block::Rule => doc.push_str(r"\noindent\rule{\linewidth}{0.4pt}"),
            Block::Image { alt, src, .. } => doc.push_str(&image(alt, src)),
        }
        doc.push_str("\n\n");
    }
    doc.push_str("\\end{document}\n");
    doc
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boxes;
    use nocturne_model::PageFormat;

    #[test]
    fn latex_document_exports_live_labels_and_only_local_auto_references() {
        let reference = |page, text: &str| Span {
            text: text.into(),
            link: Some(equations::with_default_caption(&format!("nocturne:/{page}#eq-main"), "Eq 1")),
            ..Default::default()
        };
        let blocks = [
            Block::Heading { level: 1, spans: vec![Span { text: "Energy & mass".into(), ..Default::default() }] },
            Block::Paragraph(vec![
                reference("same", "Eq 1"),
                reference("other", "Eq 1"),
                reference("same", "custom"),
                Span { text: r"\alpha_2".into(), math: true, ..Default::default() },
            ]),
            Block::MathBlock(equations::with_label(r"\begin{pmatrix} 1 & 0 \\ 0 & 1 \end{pmatrix}", "main")),
            Block::MathBlock("x=2".into()),
        ];
        for format in PageFormat::ALL {
            let read = boxes::read(format, &boxes::write(format, &blocks, None)).0;
            let source = document(&read, |href| href.starts_with("nocturne:/same"));
            assert!(source.contains(r"\section*{Energy \& mass}"));
            assert!(source.contains(r"\eqref{main}Eq 1custom\(\alpha_2\)"), "{source}");
            assert!(source.contains(r"\begin{equation}\label{main}"));
            assert!(source.contains(r"\begin{pmatrix} 1 & 0 \\ 0 & 1 \end{pmatrix}"));
            assert!(source.contains(r"\label{content-"));
            assert!(source.ends_with("\\end{document}\n"));
        }
    }

    #[test]
    fn latex_document_keeps_unfamiliar_macros_and_file_instructions_literal() {
        for input in [r"\input{file}", r"\end{document}", r"\write18{x}", r"\csname foo\endcsname", r"^^5cinput", r"\begin{matrix} x"] {
            let source = document(&[Block::MathBlock(input.into())], |_| false);
            assert!(source.contains(&format!(r"\text{{\ttfamily {}}}", escape(input))));
        }
        let blocks = [
            Block::Code { lang: String::new(), text: r"\end{verbatim}".into() },
            Block::Image { alt: r"100%_#\foo".into(), src: "private/path".into(), width: None, height: None },
        ];
        let source = document(&blocks, |_| false);
        assert!(source.contains(r"\textbackslash{}end\{verbatim\}"));
        assert!(source.contains(r"100\%\_\#\textbackslash{}foo"));
        assert!(!source.contains("private/path"));
    }
}
