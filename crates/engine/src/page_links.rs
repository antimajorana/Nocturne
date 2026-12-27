//! Commands for incoming pages and references to display equations.

use super::{Output, Params, req};
use crate::{EngineError, Session};
use nocturne_formats::{Block, Span, boxes, equations};
use nocturne_model::{NodeKind, id::new_id};
use nocturne_store::{links, page, tree};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

fn roots(s: &Session) -> Vec<PathBuf> {
    std::iter::once(s.root().to_path_buf()).chain(s.opened_elsewhere().iter().cloned()).collect()
}

fn pages(nodes: &[tree::Node], trail: &mut Vec<String>, visit: &mut impl FnMut(&Path, &[String])) {
    for node in nodes {
        trail.push(node.info.title.clone());
        if node.info.kind == NodeKind::Page {
            visit(&node.path, trail);
        }
        pages(&node.children, trail, visit);
        trail.pop();
    }
}

fn destinations(block: &Block) -> impl Iterator<Item = &str> {
    let (spans, table): (&[Span], _) = match block {
        Block::Paragraph(spans) | Block::Heading { spans, .. } | Block::Item { spans, .. } | Block::Quote(spans) => (spans, None),
        Block::Table { head, rows } => (&[], Some(head.iter().chain(rows.iter().flatten()).flatten())),
        _ => (&[], None),
    };
    spans.iter().chain(table.into_iter().flatten()).filter_map(|span| span.link.as_deref())
}

pub(super) fn backlinks(s: &mut Session, params: &Params) -> Result<Output, EngineError> {
    let target = s.resolve(req(params, "path")?)?;
    let (_, file) = tree::page_file(&target).ok_or_else(|| EngineError::BadParam("path must name a page".into()))?;
    let roots = roots(s);
    let mut incoming = Vec::new();
    pages(s.tree(), &mut Vec::new(), &mut |source, trail| {
        if source == target {
            return;
        }
        let Ok(page) = page::load_page(source) else { return };
        let (blocks, _) = boxes::read(page.format, &page.body);
        let matches = |resolved: &Path, expected: &Path| resolved == expected || resolved.canonicalize().is_ok_and(|path| path == expected);
        if blocks.iter().flat_map(destinations).any(|href| match links::resolve_in(&roots, source, href) {
            links::Link::Node(dir) => matches(&dir, &target),
            links::Link::File(path) => path.file_name() == file.file_name() && matches(&path, &file),
            _ => false,
        }) {
            incoming.push(json!({ "path": source.to_string_lossy(), "title": trail.join(" / ") }));
        }
    });
    Ok(Output::Json(Value::Array(incoming)))
}

pub(super) fn list_equations(s: &mut Session, _params: &Params) -> Result<Output, EngineError> {
    let mut found = Vec::new();
    pages(s.tree(), &mut Vec::new(), &mut |dir, trail| {
        let Ok(page) = page::load_page(dir) else { return };
        let (blocks, _) = boxes::read(page.format, &page.body);
        let title = trail.join(" / ");
        for equation in equations::list(&blocks) {
            found.push(json!({
                "path": dir.to_string_lossy(),
                "title": title,
                "number": equation.number,
                "tex": equation.tex,
                "key": equation.key(),
            }));
        }
    });
    Ok(Output::Json(Value::Array(found)))
}

pub(super) fn reference(s: &mut Session, params: &Params) -> Result<Output, EngineError> {
    let dir = s.resolve(req(params, "path")?)?;
    let key = req(params, "key")?;
    let target = page::load_page(&dir)?;
    let (mut blocks, containers) = boxes::read(target.format, &target.body);
    let selected = equations::locate(&blocks, key).ok_or_else(|| EngineError::BadParam("the linked equation could not be found".into()))?;
    let equations = equations::list(&blocks);
    let equation = equations.iter().find(|eq| eq.block == selected).ok_or_else(|| EngineError::BadParam("the equation was removed".into()))?;
    let number = equation.number;
    let existing = equation.unique_label();
    let mut label = existing.unwrap_or(&equation.fallback).to_owned();
    // An editable target can store a stable label. A hand-written page that would change
    // under the writer keeps its authored source and uses the content-derived anchor.
    let normalized = boxes::write(target.format, &blocks, containers.as_deref());
    let mut added = false;
    if existing.is_none() && target.body.trim() == normalized.trim() {
        let id = new_id();
        blocks[selected] = Block::MathBlock(equations::with_label(equation.tex, &id));
        let body = boxes::write(target.format, &blocks, containers.as_deref());
        page::save_body(&dir, &body)?;
        label = id;
        added = true;
    }
    let base = links::page_uri(&roots(s), &dir).ok_or_else(|| EngineError::BadParam("the page is outside the open notebooks".into()))?;
    Ok(Output::Json(json!({
        "uri": format!("{base}#{}{label}", equations::FRAGMENT_PREFIX),
        "number": number,
        "block": selected,
        "label": label,
        "added": added,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use nocturne_formats::Span;
    use nocturne_model::PageFormat;
    use nocturne_store::{Settings, ops, testing::TempDir};

    fn json_result(session: &mut Session, command: &str, values: &[(&str, &str)]) -> Value {
        let params = values.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())).collect();
        let Output::Json(result) = session.run(command, &params).expect("run page link command") else {
            panic!("expected JSON from {command}");
        };
        result
    }

    fn write(dir: &Path, format: PageFormat, blocks: &[Block]) {
        page::save_body(dir, &boxes::write(format, blocks, None)).expect("write fixture");
    }

    #[test]
    fn equation_reference_and_backlinks_follow_a_page_and_equation_after_moves() {
        for target_format in PageFormat::ALL {
            let source_format = if target_format == PageFormat::Html { PageFormat::Cmgfm } else { PageFormat::Html };
            let tmp = TempDir::new("notebook-page-links");
            let settings = Settings::at(tmp.path().join("settings.toml"));
            let root = tmp.path().join("notebooks");
            let mut session = Session::new(&root, settings.clone()).expect("session");
            let root = session.root().to_path_buf();
            let book = ops::create_notebook(&root, "Book", Some(source_format), &settings).expect("book");
            let section = ops::create_node(&book, "Source", NodeKind::Section, None, &settings).expect("section");
            let other = ops::create_node(&book, "Destination", NodeKind::Section, None, &settings).expect("second section");
            let source = ops::create_node(&section, "Citations", NodeKind::Page, Some(source_format), &settings).expect("source");
            let target = ops::create_node(&section, "Equations", NodeKind::Page, Some(target_format), &settings).expect("target");
            let ignored = ops::create_node(&section, "Literal", NodeKind::Page, Some(source_format), &settings).expect("literal example");
            write(&target, target_format, &[Block::MathBlock("x=0".into()), Block::MathBlock("y=1".into())]);
            session.refresh();

            let list = json_result(&mut session, "page.equations", &[]);
            assert_eq!(list.as_array().expect("list").len(), 2);
            let key = list[1]["key"].as_str().expect("equation key");
            let reference = json_result(&mut session, "page.equation_reference", &[("path", &target.to_string_lossy()), ("key", key)]);
            assert_eq!(reference["number"], 2);
            assert_eq!(reference["added"], true);
            let uri = reference["uri"].as_str().expect("reference URI");
            let anchor = equations::fragment(uri).expect("equation fragment");
            let mut target_blocks = boxes::read(target_format, &page::load_page(&target).expect("labelled page").body).0;
            assert_eq!(equations::locate(&target_blocks, anchor), Some(1));

            let span = Span { text: "Equation 2".into(), link: Some(uri.into()), ..Default::default() };
            // Multiple links from one page yield a single backlink. A URL in fenced code is literal.
            write(&source, source_format, &[Block::Paragraph(vec![span.clone()]), Block::Table { head: vec![vec![span]], rows: Vec::new() }]);
            write(&ignored, source_format, &[Block::Code { lang: "".into(), text: format!("[Example]({uri})") }]);

            let moved = ops::move_node(&target, &other).expect("move target page");
            target_blocks.swap(0, 1);
            target_blocks[0] = Block::MathBlock(equations::with_label("y=2", anchor));
            write(&moved, target_format, &target_blocks);
            session.refresh();

            assert_eq!(links::resolve(&root, &source, uri), links::Link::Node(moved.clone()));
            assert_eq!(equations::locate(&target_blocks, anchor), Some(0));
            let backlinks = json_result(&mut session, "page.backlinks", &[("path", &moved.to_string_lossy())]);
            let found = backlinks.as_array().expect("backlinks");
            assert_eq!(found.len(), 1);
            assert_eq!(Path::new(found[0]["path"].as_str().expect("source path")), source);
        }
    }

    #[test]
    fn backlinks_understand_relative_page_and_page_file_links() {
        let tmp = TempDir::new("relative-backlinks");
        let settings = Settings::at(tmp.path().join("settings.toml"));
        let root = tmp.path().join("notebooks");
        let mut session = Session::new(&root, settings.clone()).expect("session");
        let root = session.root().to_path_buf();
        let book = ops::create_notebook(&root, "Book", Some(PageFormat::Cmgfm), &settings).expect("book");
        let section = ops::create_node(&book, "Section", NodeKind::Section, None, &settings).expect("section");
        let target = ops::create_node(&section, "Destination", NodeKind::Page, None, &settings).expect("target");
        for (name, href) in [("Folder link", "../destination/"), ("File link", "../destination/index.md")] {
            let dir = ops::create_node(&section, name, NodeKind::Page, None, &settings).expect("source");
            page::save_body(&dir, &format!("[Go]({href})")).expect("write relative link");
        }
        session.refresh();
        let backlinks = json_result(&mut session, "page.backlinks", &[("path", &target.to_string_lossy())]);
        assert_eq!(backlinks.as_array().expect("backlinks").len(), 2);
    }
}
