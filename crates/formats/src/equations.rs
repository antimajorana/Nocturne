//! Display equation labels and numbering shared by both page formats.

use crate::Block;
use std::collections::BTreeMap;

pub const FRAGMENT_PREFIX: &str = "eq-";

/// The trailing TeX label is page content, and travels with the equation during edits and moves.
pub fn split_label(tex: &str) -> (&str, Option<&str>) {
    let Some((formula, label)) = tex.trim_end().strip_suffix('}').and_then(|tex| tex.rsplit_once(r"\label{")) else {
        return (tex, None);
    };
    if valid_label(label) && !formula.ends_with('\\') { (formula.trim_end(), Some(label)) } else { (tex, None) }
}

pub fn with_label(tex: &str, label: &str) -> String {
    format!(r"{} \label{{{label}}}", split_label(tex).0)
}

pub fn fragment(href: &str) -> Option<&str> {
    let fragment = href.trim().split_once('#')?.1.strip_prefix(FRAGMENT_PREFIX)?;
    let label = fragment.split('~').next()?;
    valid_label(label).then_some(label)
}

/// Records the initial caption in the link itself so the preview can distinguish a
/// generated caption from user-authored text, even after a language change.
pub fn with_default_caption(uri: &str, text: &str) -> String {
    format!("{uri}~{}", encode_caption(text))
}

pub fn has_default_caption(href: &str, text: &str) -> bool {
    fragment(href).is_some()
        && href.split_once('#').and_then(|(_, fragment)| fragment.split_once('~')).is_some_and(|(_, caption)| caption == encode_caption(text))
}

fn encode_caption(text: &str) -> String {
    use std::fmt::Write as _;
    let mut encoded = String::new();
    for byte in text.bytes() {
        let _ = write!(encoded, "{byte:02x}");
    }
    encoded
}

fn valid_label(label: &str) -> bool {
    !label.is_empty() && label.len() <= 128 && label.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b':' | b'.'))
}

/// An unlabelled equation on a read-only page can still be linked using its content and the
/// occurrence among identical formulas. The fingerprint is fixed across application versions.
fn content_key(formula: &str) -> u64 {
    formula.bytes().fold(0xcbf29ce484222325, |state, byte| (state ^ u64::from(byte)).wrapping_mul(0x100000001b3))
}

pub struct Equation<'a> {
    pub block: usize,
    pub number: usize,
    pub tex: &'a str,
    pub label: Option<&'a str>,
    pub fallback: String,
    unique: bool,
}

impl<'a> Equation<'a> {
    pub fn unique_label(&self) -> Option<&'a str> {
        self.label.filter(|_| self.unique)
    }

    pub fn key(&self) -> &str {
        self.unique_label().unwrap_or(&self.fallback)
    }
}

pub fn list(blocks: &[Block]) -> Vec<Equation<'_>> {
    let mut same_content = BTreeMap::<u64, usize>::new();
    let mut labels = BTreeMap::new();
    let mut equations = Vec::new();
    for (block, item) in blocks.iter().enumerate() {
        let Block::MathBlock(tex) = item else { continue };
        let (tex, label) = split_label(tex);
        if let Some(label) = label {
            *labels.entry(label).or_insert(0usize) += 1;
        }
        let fingerprint = content_key(tex);
        let occurrence = same_content.entry(fingerprint).or_default();
        *occurrence += 1;
        equations.push(Equation {
            block,
            number: equations.len() + 1,
            tex,
            label,
            fallback: format!("content-{fingerprint:016x}-{occurrence}"),
            unique: false,
        });
    }
    for equation in &mut equations {
        equation.unique = equation.label.is_some_and(|label| labels.get(label) == Some(&1));
    }
    equations
}

pub fn locate(blocks: &[Block], label: &str) -> Option<usize> {
    let equations = list(blocks);
    equations.iter().find(|eq| eq.unique_label() == Some(label)).or_else(|| equations.iter().find(|eq| eq.fallback == label)).map(|eq| eq.block)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boxes;
    use nocturne_model::PageFormat;

    #[test]
    fn labelled_equations_round_trip_and_keep_their_anchor_after_editing_and_reordering() {
        let body = r"$$
x^2 + y^2 = z^2\label{pythagoras}
$$

[Equation 1](nocturne:/book/section/page?id=1#eq-pythagoras)";
        let (blocks, _) = boxes::read(PageFormat::Cmgfm, body);
        for format in PageFormat::ALL {
            let serialized = boxes::write(format, &blocks, None);
            assert!(serialized.contains(r"\label{pythagoras}"));
            assert!(serialized.contains("#eq-pythagoras"));
            assert_eq!(boxes::read(format, &serialized).0, blocks);
        }
        let mut edited = blocks;
        edited[0] = Block::MathBlock(with_label("a^2 + b^2 = c^2", "pythagoras"));
        edited.insert(0, Block::MathBlock("x=0".into()));
        let target = locate(&edited, "pythagoras").expect("label survives");
        let equations = list(&edited);
        assert_eq!(target, equations[1].block);
        assert_eq!(2, equations[1].number);
        assert_eq!("a^2 + b^2 = c^2", equations[1].tex);
    }

    #[test]
    fn auto_caption_identity_survives_localization_and_both_formats() {
        let caption = "معادلة ٢";
        let target = with_default_caption("nocturne:/book/page?id=1#eq-target", caption);
        let blocks = [Block::Paragraph(vec![crate::Span { text: caption.into(), link: Some(target), ..Default::default() }])];
        for format in PageFormat::ALL {
            let body = boxes::write(format, &blocks, None);
            let (loaded, _) = boxes::read(format, &body);
            let Block::Paragraph(spans) = &loaded[0] else { panic!("expected reference") };
            let href = spans[0].link.as_deref().expect("equation link");
            assert_eq!(fragment(href), Some("target"));
            assert!(has_default_caption(href, caption));
            assert!(!has_default_caption(href, "A named result"));
        }
    }

    #[test]
    fn identical_unlabelled_equations_have_distinct_anchors() {
        let equation = Block::MathBlock("x".into());
        let blocks = vec![equation.clone(), equation];
        let equations = list(&blocks);
        assert_ne!(equations[0].fallback, equations[1].fallback);
        assert_eq!(locate(&blocks, &equations[1].fallback), Some(1));
    }
}
