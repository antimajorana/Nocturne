//! An on-device reference library with portable BibTeX and ordinary linked page content.

use std::collections::{BTreeMap, BTreeSet};

use egui::{Context, Id, vec2};
use nocturne_formats::{Block, Span, boxes};
use nocturne_store::Settings;

use super::{Dialog, NocturneApp, Panel};
use crate::modal::{ButtonKind, Modal, touch_button};

const SETTINGS_KEY: &str = "reference_library_v1";
const MAX_BYTES: usize = 2 * 1024 * 1024;
const MAX_REFERENCES: usize = 1000;
const MAX_FIELD_BYTES: usize = 64 * 1024;
const MODAL_HEIGHT_FRACTION: f32 = 0.94;

#[derive(Default)]
pub(super) struct Citations {
    loaded: bool,
    references: Vec<Reference>,
    query: String,
    import: String,
    draft: Reference,
    editing: Option<String>,
    open_editor: Option<bool>,
    reveal_editor: bool,
    pending_remove: Option<String>,
    notice: Option<Notice>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Reference {
    kind: String,
    key: String,
    fields: BTreeMap<String, String>,
}

impl Default for Reference {
    fn default() -> Self {
        Self { kind: "article".into(), key: String::new(), fields: BTreeMap::new() }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Error {
    Syntax(usize),
    Limit,
    Invalid,
    Storage,
}

#[derive(Clone, Copy)]
enum Notice {
    Saved,
    Imported,
    Copied,
    Error(Error),
}

enum Action {
    Save,
    New,
    Import,
    #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
    ImportFile,
    Edit(String),
    Remove(String),
    ConfirmRemove,
    CancelRemove,
    Copy(Option<Reference>),
    Cite(Reference),
    Bibliography,
}

impl Reference {
    fn field(&self, name: &str) -> &str {
        self.fields.get(name).map_or("", String::as_str)
    }

    fn valid(&self) -> bool {
        valid_key(&self.key)
            && !self.kind.is_empty()
            && self.kind.len() <= 40
            && self.kind.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && self.fields.len() <= 100
            && !self.field("title").trim().is_empty()
            && self.fields.iter().all(|(name, value)| {
                !name.is_empty()
                    && name.len() <= 80
                    && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
                    && value.len() <= MAX_FIELD_BYTES
                    && balanced(value)
            })
    }

    fn link(&self) -> Option<String> {
        let doi = self.field("doi").trim();
        let doi = doi
            .strip_prefix("https://doi.org/")
            .or_else(|| doi.strip_prefix("http://doi.org/"))
            .or_else(|| doi.strip_prefix("doi:"))
            .unwrap_or(doi)
            .trim();
        if doi.starts_with("10.")
            && doi.len() <= 8192
            && doi.contains('/')
            && !doi.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '\\' | '"' | '<' | '>'))
        {
            return Some(format!("https://doi.org/{doi}"));
        }
        safe_url(self.field("url")).map(str::to_owned)
    }

    fn searchable(&self, query: &str) -> bool {
        if query.trim().is_empty() {
            return true;
        }
        let haystack = format!("{} {}", self.key, self.fields.values().cloned().collect::<Vec<_>>().join(" ")).to_lowercase();
        query.split_whitespace().all(|word| haystack.contains(&word.to_lowercase()))
    }
}

fn valid_key(key: &str) -> bool {
    !key.is_empty() && key.len() <= 128 && key.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | ':' | '.' | '+' | '/'))
}

fn balanced(value: &str) -> bool {
    let (mut depth, mut escaped) = (0usize, false);
    for c in value.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' => escaped = true,
            '{' => depth += 1,
            '}' if depth > 0 => depth -= 1,
            '}' => return false,
            _ => {}
        }
    }
    depth == 0 && !escaped
}

fn safe_url(value: &str) -> Option<&str> {
    let value = value.trim();
    if value.len() > 8192 || value.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '\\' | '"' | '<' | '>')) {
        return None;
    }
    let (_, rest) = value.split_once("://")?;
    let scheme = value.get(..value.len().saturating_sub(rest.len() + 3))?;
    if !scheme.eq_ignore_ascii_case("https") && !scheme.eq_ignore_ascii_case("http") {
        return None;
    }
    let host = rest.split(['/', '?', '#']).next()?;
    (!host.is_empty() && !host.contains('@') && !host.starts_with(':')).then_some(value)
}

/// Zotero exports CSL JSON as an array. Map bibliographic fields to the existing
/// reference representation, using Zotero's stable item key where possible.
fn parse_csl_json(raw: &str) -> Result<Vec<Reference>, Error> {
    use serde_json::Value;
    if raw.len() > MAX_BYTES {
        return Err(Error::Limit);
    }
    let input: Vec<Value> = serde_json::from_str(raw).map_err(|error| Error::Syntax(error.column()))?;
    if input.len() > MAX_REFERENCES {
        return Err(Error::Limit);
    }
    let mut references = BTreeMap::new();
    for item in input {
        let title = item["title"].as_str().ok_or(Error::Invalid)?.trim();
        let raw_id = &item["id"];
        let key = match raw_id.as_str() {
            Some(id) => id.rsplit_once("/items/").map_or(id, |(_, key)| key).to_owned(),
            None => raw_id.as_i64().map(|value| value.to_string()).ok_or(Error::Invalid)?,
        };
        let kind = match item["type"].as_str() {
            Some("article-journal" | "article-magazine" | "article-newspaper") => "article",
            Some("book") => "book",
            Some("chapter") => "incollection",
            Some("paper-conference") => "inproceedings",
            Some("thesis") => "phdthesis",
            Some("report") => "techreport",
            _ => "misc",
        };
        let mut reference = Reference { kind: kind.into(), key, fields: BTreeMap::new() };
        reference.fields.insert("title".into(), title.into());
        for (csl, bibtex) in [
            ("DOI", "doi"),
            ("URL", "url"),
            ("volume", "volume"),
            ("issue", "number"),
            ("page", "pages"),
            ("publisher", "publisher"),
            ("publisher-place", "address"),
            ("abstract", "abstract"),
            ("ISBN", "isbn"),
            ("ISSN", "issn"),
            ("edition", "edition"),
            ("keyword", "keywords"),
            ("container-title", if kind == "article" { "journal" } else { "booktitle" }),
        ] {
            if let Some(value) = item[csl].as_str().filter(|value| !value.trim().is_empty()) {
                reference.fields.insert(bibtex.into(), value.trim().into());
            } else if let Some(value) = item[csl].as_i64() {
                reference.fields.insert(bibtex.into(), value.to_string());
            }
        }
        if let Some(year) = item["issued"]["date-parts"][0][0]
            .as_i64()
            .map(|value| value.to_string())
            .or_else(|| item["issued"]["date-parts"][0][0].as_str().map(str::to_owned))
        {
            reference.fields.insert("year".into(), year);
        }
        for role in ["author", "editor", "translator"] {
            if let Some(names) = item[role].as_array() {
                let people = names
                    .iter()
                    .map(|name| {
                        if let Some(literal) = name["literal"].as_str() {
                            return format!("{{{literal}}}");
                        }
                        ["given", "non-dropping-particle", "family", "suffix"]
                            .into_iter()
                            .filter_map(|part| name[part].as_str())
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .filter(|name| !name.is_empty())
                    .collect::<Vec<_>>()
                    .join(" and ");
                if !people.is_empty() {
                    reference.fields.insert(role.into(), people);
                }
            }
        }
        if !reference.valid() {
            return Err(Error::Invalid);
        }
        references.insert(reference.key.clone(), reference);
    }
    if references.is_empty() {
        return Err(Error::Invalid);
    }
    Ok(references.into_values().collect())
}

fn parse_import(raw: &str) -> Result<Vec<Reference>, Error> {
    let raw = raw.trim_start_matches('\u{feff}').trim_start();
    if raw.starts_with('[') { parse_csl_json(raw) } else { Bibtex::parse(raw) }
}

pub(super) struct Paper {
    pub key: String,
    pub title: String,
    pub details: String,
}

fn reference_settings(settings: &Settings) -> Settings {
    Settings::at(settings.path().with_file_name("references.toml"))
}

pub(super) fn papers(settings: &Settings) -> Vec<Paper> {
    reference_settings(settings)
        .get(SETTINGS_KEY)
        .and_then(|raw| decode(&raw).ok())
        .unwrap_or_default()
        .into_iter()
        .map(|reference| Paper {
            key: reference.key.clone(),
            title: reference.field("title").into(),
            details: ["author", "year", "journal", "abstract", "keywords"].map(|field| reference.field(field)).join(" "),
        })
        .collect()
}

fn export_bibtex(references: &[Reference]) -> String {
    let mut text = String::new();
    for reference in references {
        text.push_str(&format!("@{}{{{},\n", reference.kind, reference.key));
        for (name, value) in &reference.fields {
            if !value.is_empty() {
                text.push_str(&format!("  {name} = {{{value}}},\n"));
            }
        }
        text.push_str("}\n\n");
    }
    text
}

fn encode(references: &[Reference]) -> Result<String, Error> {
    let rows = references.iter().map(|r| (&r.kind, &r.key, &r.fields)).collect::<Vec<_>>();
    let raw = serde_json::to_string(&rows).map_err(|_| Error::Storage)?;
    if raw.len() > MAX_BYTES || references.len() > MAX_REFERENCES {
        return Err(Error::Limit);
    }
    Ok(raw)
}

fn decode(raw: &str) -> Result<Vec<Reference>, Error> {
    if raw.len() > MAX_BYTES {
        return Err(Error::Limit);
    }
    let rows = serde_json::from_str::<Vec<(String, String, BTreeMap<String, String>)>>(raw).map_err(|_| Error::Storage)?;
    if rows.len() > MAX_REFERENCES {
        return Err(Error::Limit);
    }
    let mut keys = BTreeSet::new();
    let references: Vec<_> = rows.into_iter().map(|(kind, key, fields)| Reference { kind, key, fields }).collect();
    if references.iter().any(|r| !r.valid() || !keys.insert(&r.key)) {
        return Err(Error::Invalid);
    }
    Ok(references)
}

/// A bounded BibTeX reader. Field grouping and TeX escapes remain in the stored value,
/// so exporting does not erase author capitalization, nested groups, or Unicode text.
struct Bibtex {
    chars: Vec<char>,
    at: usize,
    strings: BTreeMap<String, String>,
    expanded_bytes: usize,
}

impl Bibtex {
    fn parse(text: &str) -> Result<Vec<Reference>, Error> {
        if text.len() > MAX_BYTES {
            return Err(Error::Limit);
        }
        let mut parser = Self { chars: text.chars().collect(), at: 0, strings: BTreeMap::new(), expanded_bytes: 0 };
        let mut references = Vec::new();
        while parser.at < parser.chars.len() {
            parser.space();
            if parser.peek() != Some('@') {
                parser.at += 1;
                continue;
            }
            parser.at += 1;
            let kind = parser.identifier()?.to_ascii_lowercase();
            parser.space();
            let close = match parser.take() {
                Some('{') => '}',
                Some('(') => ')',
                _ => return parser.syntax(),
            };
            if kind == "comment" || kind == "preamble" {
                parser.skip_entry(close)?;
                continue;
            }
            if kind == "string" {
                parser.space();
                let name = parser.identifier()?.to_ascii_lowercase();
                parser.expect('=')?;
                let value = parser.value(close)?;
                parser.space();
                if parser.peek() == Some(',') {
                    parser.at += 1;
                }
                parser.expect(close)?;
                parser.strings.insert(name, value);
                if parser.strings.len() > MAX_REFERENCES {
                    return Err(Error::Limit);
                }
                continue;
            }
            parser.space();
            let start = parser.at;
            while parser.peek().is_some_and(|c| c != ',' && c != close) {
                parser.at += 1;
            }
            let key: String = parser.chars[start..parser.at].iter().collect::<String>().trim().to_owned();
            parser.expect(',')?;
            let mut fields = BTreeMap::new();
            loop {
                parser.space();
                if parser.peek() == Some(close) {
                    parser.at += 1;
                    break;
                }
                let name = parser.identifier()?.to_ascii_lowercase();
                parser.expect('=')?;
                let value = parser.value(close)?;
                fields.insert(name, value);
                if fields.len() > 100 {
                    return Err(Error::Limit);
                }
                parser.space();
                match parser.peek() {
                    Some(',') => parser.at += 1,
                    Some(c) if c == close => {}
                    _ => return parser.syntax(),
                }
            }
            let reference = Reference { kind, key, fields };
            if !reference.valid() {
                return Err(Error::Invalid);
            }
            references.push(reference);
            if references.len() > MAX_REFERENCES {
                return Err(Error::Limit);
            }
        }
        if references.is_empty() {
            return Err(Error::Invalid);
        }
        Ok(references)
    }

    fn value(&mut self, close: char) -> Result<String, Error> {
        let mut value = String::new();
        loop {
            self.space();
            let part = match self.peek() {
                Some('{') => {
                    self.at += 1;
                    self.group('}')?
                }
                Some('"') => {
                    self.at += 1;
                    self.group('"')?
                }
                Some(_) => {
                    let start = self.at;
                    while self.peek().is_some_and(|c| !c.is_whitespace() && c != ',' && c != close && c != '#') {
                        self.at += 1;
                    }
                    if start == self.at {
                        return self.syntax();
                    }
                    let atom: String = self.chars[start..self.at].iter().collect();
                    self.strings.get(&atom.to_ascii_lowercase()).cloned().unwrap_or(atom)
                }
                None => return self.syntax(),
            };
            value.push_str(&part);
            if value.len() > MAX_FIELD_BYTES {
                return Err(Error::Limit);
            }
            self.space();
            if self.peek() != Some('#') {
                self.expanded_bytes += value.len();
                if self.expanded_bytes > MAX_BYTES {
                    return Err(Error::Limit);
                }
                return Ok(value);
            }
            self.at += 1;
        }
    }

    fn group(&mut self, end: char) -> Result<String, Error> {
        let (mut depth, mut escaped) = (0usize, false);
        let mut value = String::new();
        while let Some(c) = self.take() {
            if escaped {
                value.push(c);
                escaped = false;
                continue;
            }
            if c == '\\' {
                value.push(c);
                escaped = true;
                continue;
            }
            if c == end && depth == 0 {
                return Ok(value);
            }
            if c == '{' {
                depth += 1;
            }
            if c == '}' {
                if depth == 0 {
                    return self.syntax();
                }
                depth -= 1;
            }
            value.push(c);
            if value.len() > MAX_FIELD_BYTES {
                return Err(Error::Limit);
            }
        }
        self.syntax()
    }

    fn skip_entry(&mut self, close: char) -> Result<(), Error> {
        let (mut depth, mut escaped) = (0usize, false);
        while let Some(c) = self.take() {
            if escaped {
                escaped = false;
                continue;
            }
            if c == '\\' {
                escaped = true;
                continue;
            }
            if c == close && depth == 0 {
                return Ok(());
            }
            if c == '{' || close == ')' && c == '(' {
                depth += 1;
            }
            if (c == '}' || close == ')' && c == ')') && depth > 0 {
                depth -= 1;
            }
        }
        self.syntax()
    }

    fn identifier(&mut self) -> Result<String, Error> {
        self.space();
        let start = self.at;
        while self.peek().is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')) {
            self.at += 1;
        }
        if start == self.at {
            return self.syntax();
        }
        Ok(self.chars[start..self.at].iter().collect())
    }

    fn space(&mut self) {
        loop {
            while self.peek().is_some_and(char::is_whitespace) {
                self.at += 1;
            }
            if self.peek() != Some('%') {
                break;
            }
            while self.peek().is_some_and(|c| c != '\n') {
                self.at += 1;
            }
        }
    }

    fn expect(&mut self, expected: char) -> Result<(), Error> {
        self.space();
        if self.take() == Some(expected) { Ok(()) } else { self.syntax() }
    }
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }
    fn take(&mut self) -> Option<char> {
        let value = self.peek();
        if value.is_some() {
            self.at += 1;
        }
        value
    }
    fn syntax<T>(&self) -> Result<T, Error> {
        Err(Error::Syntax(self.at))
    }
}

fn cited_keys(blocks: &[Block], references: &[Reference]) -> BTreeSet<String> {
    let mut text = String::new();
    for block in blocks {
        let spans: Vec<&Span> = match block {
            Block::Table { head, rows } => head.iter().chain(rows.iter().flatten()).flatten().collect(),
            _ => crate::pageedit::spans_of(block).map_or_else(Vec::new, |spans| spans.iter().collect()),
        };
        for span in spans {
            text.push_str(&span.text);
        }
        text.push('\n');
    }
    references.iter().filter(|r| text.contains(&format!("[{}]", r.key))).map(|r| r.key.clone()).collect()
}

fn plain(value: &str) -> String {
    let mut result = String::new();
    let mut escaped = false;
    for c in value.chars() {
        if escaped {
            if !matches!(c, '&' | '%' | '_' | '#' | '$' | '{' | '}' | '\\' | '"') {
                result.push('\\');
            }
            result.push(c);
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if !matches!(c, '{' | '}') {
            result.push(c);
        }
    }
    if escaped {
        result.push('\\');
    }
    result.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn bibliography(references: &[Reference], keys: &BTreeSet<String>) -> Vec<Block> {
    let mut blocks = vec![Block::Heading {
        level: 2,
        spans: vec![Span { text: crate::tl_id!("ui.citation.bibliography_title").to_owned(), ..Default::default() }],
    }];
    for reference in references.iter().filter(|r| keys.contains(&r.key)) {
        let author = plain(reference.field("author"));
        let year = plain(reference.field("year"));
        let mut spans = vec![Span {
            text: format!("[{}] {}", reference.key, if author.is_empty() { String::new() } else { format!("{author}. ") }),
            ..Default::default()
        }];
        spans.push(Span { text: plain(reference.field("title")), link: reference.link(), ..Default::default() });
        if !year.is_empty() {
            spans.push(Span { text: format!(". {year}."), ..Default::default() });
        }
        blocks.push(Block::Paragraph(spans));
    }
    blocks
}

fn notice_text(notice: Notice) -> String {
    match notice {
        Notice::Saved => crate::tl_id!("ui.citation.saved").to_owned(),
        Notice::Imported => crate::tl_id!("ui.citation.imported").to_owned(),
        Notice::Copied => crate::tl_id!("ui.citation.copied").to_owned(),
        Notice::Error(Error::Syntax(position)) => crate::i18n::format_message_id("ui.citation.syntax_error", &[("position", &position.to_string())]),
        Notice::Error(Error::Limit) => crate::tl_id!("ui.citation.limit_error").to_owned(),
        Notice::Error(Error::Invalid) => crate::tl_id!("ui.citation.invalid_error").to_owned(),
        Notice::Error(Error::Storage) => crate::tl_id!("ui.citation.storage_error").to_owned(),
    }
}

impl Citations {
    pub(super) fn focus_key(&mut self, key: String) {
        self.query = key;
    }

    pub(super) fn focused_text(&self, id: Id) -> Option<&str> {
        for (field, text) in [("citation-query", &self.query), ("citation-key", &self.draft.key), ("citation-bibtex", &self.import)] {
            if id == Id::new(field) {
                return Some(text.as_str());
            }
        }
        self.draft.fields.iter().find(|(name, _)| Id::new(("citation-field", name.as_str())) == id).map(|(_, value)| value.as_str())
    }
}

impl NocturneApp {
    fn reference_settings(&self) -> Settings {
        reference_settings(&self.session.settings)
    }

    pub(super) fn open_citations(&mut self) {
        if !self.workspace.citations.loaded {
            let raw = self.reference_settings().get(SETTINGS_KEY);
            let library = &mut self.workspace.citations;
            if let Some(raw) = raw {
                match decode(&raw) {
                    Ok(references) => library.references = references,
                    Err(error) => library.notice = Some(Notice::Error(error)),
                }
            }
            library.loaded = true;
        }
        self.workspace.citations.pending_remove = None;
        self.dialog = Some(Dialog::NotebookTools(Panel::Citations));
    }

    fn save_citations(&mut self, references: Vec<Reference>, notice: Notice) -> bool {
        match encode(&references).and_then(|raw| self.reference_settings().set(SETTINGS_KEY, &raw).map_err(|_| Error::Storage)) {
            Ok(()) => {
                self.workspace.citations.references = references;
                self.workspace.citations.notice = Some(notice);
                true
            }
            Err(error) => {
                self.workspace.citations.notice = Some(Notice::Error(error));
                false
            }
        }
    }

    fn save_citation_draft(&mut self) {
        let state = &self.workspace.citations;
        let key = state.draft.key.clone();
        let unique = state.editing.as_ref() == Some(&key) || !state.references.iter().any(|r| r.key == key);
        if !state.draft.valid() || !unique || state.editing.as_ref().is_some_and(|old| old != &key) {
            self.workspace.citations.notice = Some(Notice::Error(Error::Invalid));
            return;
        }
        let mut references = state.references.clone();
        references.retain(|r| r.key != key);
        references.push(state.draft.clone());
        references.sort_by(|a, b| a.key.cmp(&b.key));
        if self.save_citations(references, Notice::Saved) {
            self.workspace.citations.editing = Some(key);
        }
    }

    fn remove_citation_confirmed(&mut self) {
        let Some(key) = self.workspace.citations.pending_remove.clone() else { return };
        let references = self.workspace.citations.references.iter().filter(|r| r.key != key).cloned().collect();
        if self.save_citations(references, Notice::Saved) {
            let state = &mut self.workspace.citations;
            state.pending_remove = None;
            if state.editing.as_ref() == Some(&key) {
                state.editing = None;
                state.draft = Reference::default();
            }
        }
    }

    pub(super) fn citations_panel(&mut self, ctx: &Context) -> bool {
        if !self.workspace.citations.loaded {
            self.open_citations();
            self.dialog = None;
        }
        let writable = self.page_is_writable() && !self.show_source;
        let cited = self.editor.as_ref().map_or_else(BTreeSet::new, |ed| cited_keys(&ed.blocks, &self.workspace.citations.references));
        let tokens = self.tokens;
        let state = &mut self.workspace.citations;
        let mut action = None;
        let response = Modal::new("citation-library", crate::tl_id!("ui.citation.title"))
            .width(680.0)
            .max_height_fraction(MODAL_HEIGHT_FRACTION)
            .show(ctx, &tokens, |ui| {
                // Keep the centered library in place when inline confirmation,
                // notices or editor fields appear. Moving the dialog underneath
                // a pointer press can turn a visible confirmation into a missed
                // click; its accessibility bounds must stay in the same place.
                ui.set_min_height(crate::modal::responsive_body_max_height(ctx.content_rect().height(), MODAL_HEIGHT_FRACTION, false));
                ui.spacing_mut().interact_size.y = 44.0;
                ui.spacing_mut().item_spacing = vec2(8.0, 7.0);
                ui.label(crate::tl_id!("ui.citation.local_hint"));
                ui.add(
                    egui::TextEdit::singleline(&mut state.query)
                        .id(Id::new("citation-query"))
                        .hint_text(crate::tl_id!("ui.citation.search"))
                        .desired_width(f32::INFINITY),
                );
                ui.horizontal_wrapped(|ui| {
                    if touch_button(ui, crate::tl_id!("ui.citation.export"), ButtonKind::Secondary, !state.references.is_empty(), &tokens).clicked() {
                        action = Some(Action::Copy(None));
                    }
                    if touch_button(
                        ui,
                        crate::tl_id!("ui.citation.insert_bibliography"),
                        ButtonKind::Secondary,
                        writable && !cited.is_empty(),
                        &tokens,
                    )
                    .on_disabled_hover_text(crate::tl_id!("ui.citation.bibliography_hint"))
                    .clicked()
                    {
                        action = Some(Action::Bibliography);
                    }
                });
                if let Some(notice) = state.notice {
                    ui.label(notice_text(notice));
                }
                ui.collapsing(crate::tl_id!("ui.citation.import_zotero_title"), |ui| {
                    ui.label(crate::tl_id!("ui.citation.import_zotero_hint"));
                    ui.add(
                        egui::TextEdit::multiline(&mut state.import)
                            .id(Id::new("citation-bibtex"))
                            .font(egui::TextStyle::Monospace)
                            .desired_rows(5)
                            .desired_width(f32::INFINITY)
                            .char_limit(MAX_BYTES),
                    );
                    if touch_button(ui, crate::tl_id!("ui.citation.import_paste"), ButtonKind::Secondary, !state.import.trim().is_empty(), &tokens)
                        .clicked()
                    {
                        action = Some(Action::Import);
                    }
                    #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
                    if touch_button(ui, crate::tl_id!("ui.citation.import_file"), ButtonKind::Secondary, true, &tokens).clicked() {
                        action = Some(Action::ImportFile);
                    }
                });
                let reveal_editor = state.reveal_editor;
                let editor = egui::CollapsingHeader::new(crate::tl_id!("ui.citation.edit_title"))
                    .id_salt("citation-editor")
                    .open(state.open_editor.take())
                    .show(ui, |ui| {
                        if touch_button(ui, crate::tl_id!("ui.citation.new"), ButtonKind::Secondary, true, &tokens).clicked() {
                            action = Some(Action::New);
                        }
                        ui.label(crate::tl_id!("ui.citation.key"));
                        ui.add_enabled(
                            state.editing.is_none(),
                            egui::TextEdit::singleline(&mut state.draft.key).id(Id::new("citation-key")).desired_width(f32::INFINITY).char_limit(128),
                        )
                        .on_disabled_hover_text(crate::tl_id!("ui.citation.key_hint"));
                        ui.label(crate::tl_id!("ui.citation.entry_type"));
                        egui::ComboBox::from_id_salt("citation-entry-type").selected_text(&state.draft.kind).show_ui(ui, |ui| {
                            for kind in [
                                "article",
                                "book",
                                "inproceedings",
                                "incollection",
                                "phdthesis",
                                "mastersthesis",
                                "techreport",
                                "misc",
                                "unpublished",
                            ] {
                                ui.selectable_value(&mut state.draft.kind, kind.to_owned(), kind);
                            }
                        });
                        for (field, label) in [
                            ("title", crate::tl_id!("ui.citation.field_title")),
                            ("author", crate::tl_id!("ui.citation.author")),
                            ("year", crate::tl_id!("ui.citation.year")),
                            ("doi", crate::tl_id!("ui.citation.doi")),
                            ("url", crate::tl_id!("ui.citation.url")),
                        ] {
                            ui.label(label);
                            let field_response = ui.add(
                                egui::TextEdit::singleline(state.draft.fields.entry(field.to_owned()).or_default())
                                    .id(Id::new(("citation-field", field)))
                                    .desired_width(f32::INFINITY)
                                    .char_limit(MAX_FIELD_BYTES),
                            );
                            if reveal_editor && field == "title" {
                                field_response.request_focus();
                            }
                        }
                        let unique = state.editing.as_ref() == Some(&state.draft.key) || !state.references.iter().any(|r| r.key == state.draft.key);
                        if touch_button(ui, crate::tl_id!("ui.citation.save"), ButtonKind::Secondary, state.draft.valid() && unique, &tokens)
                            .on_disabled_hover_text(crate::tl_id!("ui.citation.invalid_error"))
                            .clicked()
                        {
                            action = Some(Action::Save);
                        }
                    });
                if reveal_editor && editor.body_response.is_some() {
                    editor.header_response.scroll_to_me(Some(egui::Align::TOP));
                    state.reveal_editor = false;
                    ui.ctx().request_repaint();
                }
                ui.separator();
                let mut shown = 0;
                for reference in &state.references {
                    if !reference.searchable(&state.query) {
                        continue;
                    }
                    shown += 1;
                    ui.push_id(&reference.key, |ui| {
                        egui::Frame::NONE.fill(tokens.faint).corner_radius(10).inner_margin(10).show(ui, |ui| {
                            ui.label(egui::RichText::new(format!("[{}] {}", reference.key, plain(reference.field("title")))).strong());
                            ui.label(format!("{} · {}", plain(reference.field("author")), plain(reference.field("year"))));
                            if let Some(link) = reference.link() {
                                ui.add(egui::Label::new(egui::RichText::new(link).color(tokens.muted)).wrap());
                            }
                            if cited.contains(&reference.key) {
                                ui.colored_label(tokens.muted, crate::tl_id!("ui.citation.cited"));
                            }
                            ui.horizontal_wrapped(|ui| {
                                if touch_button(ui, crate::tl_id!("ui.citation.cite"), ButtonKind::Secondary, writable, &tokens)
                                    .on_disabled_hover_text(crate::tl_id!("ui.citation.writable_required"))
                                    .clicked()
                                {
                                    action = Some(Action::Cite(reference.clone()));
                                }
                                if touch_button(ui, crate::tl_id!("ui.citation.copy_entry"), ButtonKind::Secondary, true, &tokens).clicked() {
                                    action = Some(Action::Copy(Some(reference.clone())));
                                }
                                if touch_button(ui, crate::tl_id!("ui.citation.edit"), ButtonKind::Secondary, true, &tokens).clicked() {
                                    action = Some(Action::Edit(reference.key.clone()));
                                }
                                if touch_button(ui, crate::tl_id!("ui.citation.remove"), ButtonKind::Secondary, true, &tokens).clicked() {
                                    action = Some(Action::Remove(reference.key.clone()));
                                }
                            });
                            if state.pending_remove.as_ref() == Some(&reference.key) {
                                ui.label(crate::i18n::format_message_id("ui.citation.remove_confirm", &[("key", &reference.key)]));
                                ui.horizontal_wrapped(|ui| {
                                    if touch_button(ui, crate::tl_id!("ui.citation.remove_cancel"), ButtonKind::Secondary, true, &tokens).clicked() {
                                        action = Some(Action::CancelRemove);
                                    }
                                    if touch_button(ui, crate::tl_id!("ui.citation.remove_confirm_action"), ButtonKind::Danger, true, &tokens)
                                        .clicked()
                                    {
                                        action = Some(Action::ConfirmRemove);
                                    }
                                });
                            }
                        });
                    });
                }
                if shown == 0 {
                    ui.label(crate::tl_id!("ui.citation.empty"));
                }
            });
        if let Some(action) = action {
            match action {
                Action::Save => self.save_citation_draft(),
                Action::New => {
                    self.workspace.citations.draft = Reference::default();
                    self.workspace.citations.editing = None;
                    self.workspace.citations.open_editor = Some(true);
                    self.workspace.citations.reveal_editor = true;
                    self.workspace.citations.pending_remove = None;
                }
                Action::Import => self.import_citation_batch(parse_import(&self.workspace.citations.import)),
                #[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
                Action::ImportFile => {
                    if let Some(path) = rfd::FileDialog::new()
                        .set_title(crate::tl_id!("ui.citation.import_file"))
                        .add_filter(crate::tl_id!("ui.citation.import_zotero_title"), &["json", "bib", "bibtex"])
                        .pick_file()
                    {
                        self.import_citation_path(&path);
                    }
                }
                #[cfg(target_os = "ios")]
                Action::ImportFile => crate::filepicker::request(crate::filepicker::PickerKind::File, crate::filepicker::Destination::Citations),
                Action::Edit(key) => {
                    if let Some(reference) = self.workspace.citations.references.iter().find(|r| r.key == key).cloned() {
                        self.workspace.citations.draft = reference;
                        self.workspace.citations.editing = Some(key);
                        self.workspace.citations.open_editor = Some(true);
                        self.workspace.citations.reveal_editor = true;
                        self.workspace.citations.pending_remove = None;
                    }
                }
                Action::Remove(key) => {
                    self.workspace.citations.pending_remove = Some(key);
                }
                Action::ConfirmRemove => self.remove_citation_confirmed(),
                Action::CancelRemove => self.workspace.citations.pending_remove = None,
                Action::Copy(reference) => {
                    let text = reference.map_or_else(|| export_bibtex(&self.workspace.citations.references), |r| export_bibtex(&[r]));
                    ctx.copy_text(text);
                    self.workspace.citations.notice = Some(Notice::Copied);
                }
                Action::Cite(reference) => {
                    let blocks =
                        vec![Block::Paragraph(vec![Span { text: format!("[{}]", reference.key), link: reference.link(), ..Default::default() }])];
                    self.insert_citation_blocks(&blocks);
                    return false;
                }
                Action::Bibliography => {
                    let blocks = bibliography(&self.workspace.citations.references, &cited);
                    self.insert_citation_blocks(&blocks);
                    return false;
                }
            }
        }
        let keep_open = !response.closed && !response.backdrop_clicked;
        if !keep_open {
            self.workspace.citations.pending_remove = None;
        }
        keep_open
    }

    #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
    pub(in crate::app) fn import_citation_path(&mut self, path: &std::path::Path) {
        use std::io::Read;
        let result = std::fs::File::open(path).map_err(|_| Error::Storage).and_then(|file| {
            let mut raw = Vec::new();
            file.take(MAX_BYTES as u64 + 1).read_to_end(&mut raw).map_err(|_| Error::Storage)?;
            if raw.len() > MAX_BYTES {
                return Err(Error::Limit);
            }
            parse_import(std::str::from_utf8(&raw).map_err(|_| Error::Invalid)?)
        });
        self.import_citation_batch(result);
    }

    fn import_citation_batch(&mut self, imported: Result<Vec<Reference>, Error>) {
        match imported {
            Ok(imported) => {
                let mut references = self.workspace.citations.references.iter().cloned().map(|r| (r.key.clone(), r)).collect::<BTreeMap<_, _>>();
                references.extend(imported.into_iter().map(|r| (r.key.clone(), r)));
                self.save_citations(references.into_values().collect(), Notice::Imported);
            }
            Err(error) => self.workspace.citations.notice = Some(Notice::Error(error)),
        }
    }

    fn insert_citation_blocks(&mut self, blocks: &[Block]) {
        if let Some(ed) = self.editor.as_ref().filter(|ed| ed.writable && !self.show_source) {
            let text = boxes::write(ed.format, blocks, None);
            self.insert_snippet_blocks(&text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable as _};
    use nocturne_model::PageFormat;
    use nocturne_store::testing::TempDir;

    const BIBTEX: &str = r#"% A real, portable reference fixture.
@string{publisher = "Example" # " Press"}
@comment{ignored {nested} material}
@article{noether1918,
  author = {Emmy Noether},
  title = {Invariante {Variationsprobleme}},
  year = 1918,
  journal = "Nachrichten der Gesellschaft der Wissenschaften zu Göttingen",
  pages = {235--257},
  doi = {10.1007/BF01456932}
}
@book(test2024,
  author = "Zoë Example and René Author",
  title = "A {Nested {Group}} and an escaped \"quote\" with \& Unicode α",
  year = {2024},
  publisher = publisher,
  url = {https://example.org/research}
)
"#;

    #[test]
    fn bibtex_import_export_preserves_nested_groups_unicode_and_extra_fields() {
        let entries = Bibtex::parse(BIBTEX).expect("BibTeX fixture");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].field("year"), "1918");
        assert_eq!(entries[1].field("publisher"), "Example Press");
        assert!(entries[1].field("title").contains("{Nested {Group}}"));
        assert!(entries[1].field("title").contains("α"));
        assert_eq!(Bibtex::parse(&export_bibtex(&entries)).expect("exported BibTeX"), entries);
        assert_eq!(decode(&encode(&entries).expect("encode")).expect("decode"), entries);
    }

    #[test]
    fn zotero_csl_import_preserves_bibliography_and_research_graph_reads_saved_papers() {
        let raw = r#"[{"id":"http://zotero.org/users/local/sample/items/ALPHA123","type":"article-journal",
            "title":"Local models of curved space", "abstract":"Differential geometry methods",
            "author":[{"given":"Ada", "family":"Example"},{"literal":"Study Group"}],
            "issued":{"date-parts":[[2025,2,18]]},"container-title":"Sample Journal",
            "page":"1–14","DOI":"10.0000/example"}]"#;
        let entries = parse_import(raw).expect("Zotero CSL JSON");
        let entry = &entries[0];
        assert_eq!(entry.key, "ALPHA123");
        assert_eq!(entry.field("author"), "Ada Example and {Study Group}");
        assert_eq!(entry.field("year"), "2025");
        assert_eq!(entry.field("journal"), "Sample Journal");
        assert_eq!(entry.field("pages"), "1–14");
        assert_eq!(entry.link().as_deref(), Some("https://doi.org/10.0000/example"));
        assert_eq!(Bibtex::parse(&export_bibtex(&entries)).expect("BibTeX export"), entries);
        assert!(parse_import(r#"[{"type":"book","id":"missing-title"}]"#).is_err());

        let temp = TempDir::new("research-zotero-csl");
        let settings = Settings::at(temp.path().join("settings.toml"));
        reference_settings(&settings).set(SETTINGS_KEY, &encode(&entries).expect("encoded entries")).expect("save references");
        let papers = papers(&settings);
        assert_eq!(papers[0].key, entry.key);
        assert!(papers[0].details.contains("Differential geometry"));
    }

    #[test]
    fn malformed_and_oversized_imports_fail_without_partial_results() {
        assert!(Bibtex::parse("@book{x,title={broken}").is_err());
        assert!(Bibtex::parse("@book{bad[key],title={title}}").is_err());
        assert_eq!(Bibtex::parse(&"x".repeat(MAX_BYTES + 1)), Err(Error::Limit));
        assert!(Bibtex::parse("@book{x,title={unclosed {group}}").is_err());
    }

    #[test]
    fn unsafe_links_are_never_written_into_citations() {
        for url in [
            "javascript:alert(1)",
            "data:text/html,test",
            "file:///tmp/test",
            "https://example.org/\nattack",
            "https://user:pass@example.org/",
            "https://",
        ] {
            assert!(safe_url(url).is_none());
        }
        assert_eq!(safe_url("https://example.org/paper?q=1#notes"), Some("https://example.org/paper?q=1#notes"));
        let mut entry = Bibtex::parse(BIBTEX).expect("entries").remove(1);
        entry.fields.insert("url".into(), "javascript:alert(1)".into());
        assert!(entry.link().is_none());
    }

    #[test]
    fn exact_citation_markers_and_linked_bibliography_survive_both_formats() {
        let references = Bibtex::parse(BIBTEX).expect("entries");
        let page = vec![Block::Paragraph(vec![Span { text: "See [noether1918] and [test2024-extra].".into(), ..Default::default() }])];
        let keys = cited_keys(&page, &references);
        assert_eq!(keys, BTreeSet::from(["noether1918".to_owned()]));
        let blocks = bibliography(&references, &keys);
        assert_eq!(blocks.len(), 2);
        for format in PageFormat::ALL {
            assert_eq!(boxes::read(format, &boxes::write(format, &blocks, None)).0, blocks);
        }
        let Block::Paragraph(spans) = &blocks[1] else { panic!("bibliography paragraph") };
        assert_eq!(spans[1].link.as_deref(), Some("https://doi.org/10.1007/BF01456932"));
    }

    #[test]
    #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
    fn import_zotero_files_keeps_existing_library_on_invalid_batch() {
        let temp = TempDir::new("citation-import");
        let session = super::super::Session::new(&temp.path().join("notebooks"), Settings::at(temp.path().join("settings.toml"))).expect("session");
        let mut app = NocturneApp::new(session);
        app.open_citations();
        let path = temp.path().join("zotero.json");
        std::fs::write(&path, r#"[{"id":"http://zotero.org/users/local/example/items/ABC123","title":"Symmetry","issued":{"date-parts":[[1918]]},"author":[{"given":"Emmy","family":"Noether"}]}]"#).expect("write CSL");
        app.import_citation_path(&path);
        let saved = decode(&app.reference_settings().get(SETTINGS_KEY).expect("library")).expect("parse");
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].key, "ABC123");
        assert_eq!(saved[0].fields["author"], "Emmy Noether");
        assert_eq!(saved[0].fields["year"], "1918");
        std::fs::write(&path, r#"[{"id":2,"title":"Other"},{}]"#).expect("write invalid batch");
        app.import_citation_path(&path);
        assert!(matches!(app.workspace.citations.notice, Some(Notice::Error(_))));
        assert_eq!(decode(&app.reference_settings().get(SETTINGS_KEY).expect("library")).expect("parse"), saved);
        assert_eq!(app.workspace.citations.references, saved);
    }

    #[test]
    fn library_persists_in_real_settings_and_reopens() {
        let temp = TempDir::new("citation-library");
        let settings_path = temp.path().join("settings.toml");
        let session = super::super::Session::new(&temp.path().join("notebooks"), Settings::at(settings_path.clone())).expect("session");
        let mut app = NocturneApp::new(session);
        let references = Bibtex::parse(BIBTEX).expect("entries");
        app.save_citations(references.clone(), Notice::Imported);
        assert!(app.session.settings.get(SETTINGS_KEY).is_none(), "references do not live in application preferences");
        assert_eq!(decode(&app.reference_settings().get(SETTINGS_KEY).expect("dedicated library")).expect("library data"), references);
        app.session.settings.set("unrelated_preference", "value").expect("rewrite preferences");
        app.session.settings.reset().expect("reset preferences");
        let session = super::super::Session::new(&temp.path().join("notebooks"), Settings::at(settings_path)).expect("reopen");
        let mut reopened = NocturneApp::new(session);
        reopened.open_citations();
        assert_eq!(reopened.workspace.citations.references, references);
    }

    #[test]
    fn saving_a_new_reference_keeps_it_editable_and_preserves_failed_changes() {
        let temp = TempDir::new("citation-save-retry");
        let settings_path = temp.path().join("settings.toml");
        let session = super::super::Session::new(&temp.path().join("notebooks"), Settings::at(settings_path)).expect("session");
        let mut app = NocturneApp::new(session);
        let mut reference = Bibtex::parse(BIBTEX).expect("entries").remove(0);
        app.workspace.citations.draft = reference.clone();
        app.save_citation_draft();
        assert_eq!(app.workspace.citations.editing.as_ref(), Some(&reference.key));
        reference.fields.insert("title".into(), "A corrected title".into());
        app.workspace.citations.draft = reference.clone();
        app.save_citation_draft();
        assert_eq!(app.workspace.citations.references, vec![reference.clone()]);

        let stored = app.workspace.citations.references.clone();
        let library_path = app.reference_settings().path().to_path_buf();
        std::fs::remove_file(&library_path).expect("remove test library");
        std::fs::create_dir(&library_path).expect("replace with an unwritable file target");
        reference.fields.insert("title".into(), "An unsaved correction".into());
        app.workspace.citations.draft = reference.clone();
        app.workspace.citations.pending_remove = Some(reference.key.clone());
        app.save_citation_draft();
        assert_eq!(app.workspace.citations.references, stored);
        assert_eq!(app.workspace.citations.draft, reference);
        assert!(matches!(app.workspace.citations.notice, Some(Notice::Error(Error::Storage))));
        app.remove_citation_confirmed();
        assert_eq!(app.workspace.citations.references, stored);
        assert_eq!(app.workspace.citations.draft, reference);
        assert_eq!(app.workspace.citations.pending_remove.as_ref(), Some(&reference.key));
    }

    #[test]
    fn removing_a_reference_requires_confirmation_and_cancel_preserves_the_file() {
        let temp = TempDir::new("citation-remove-confirmation");
        let session = super::super::Session::new(&temp.path().join("notebooks"), Settings::at(temp.path().join("settings.toml"))).expect("session");
        let mut app = NocturneApp::new(session);
        app.save_citations(vec![Bibtex::parse(BIBTEX).expect("entries").remove(0)], Notice::Imported);
        app.open_citations();
        let before = std::fs::read(app.reference_settings().path()).expect("library file");
        let mut harness = Harness::builder().with_size(vec2(680.0, 1000.0)).with_accessibility_check(false).build_ui_state(
            |ui, app: &mut NocturneApp| {
                app.citations_panel(ui.ctx());
            },
            app,
        );
        for _ in 0..4 {
            harness.step();
        }
        let remove_before = harness.get_by_label("Remove from library").rect();
        harness.get_by_label("Remove from library").click();
        harness.run_steps(5);
        assert_eq!(harness.get_by_label("Remove from library").rect(), remove_before, "confirmation keeps the pointer target in place");
        assert_eq!(harness.state().workspace.citations.references.len(), 1);
        assert_eq!(std::fs::read(harness.state().reference_settings().path()).expect("unchanged library"), before);
        harness.get_by_label("Keep reference").click();
        harness.run_steps(5);
        assert!(harness.state().workspace.citations.pending_remove.is_none());
        assert_eq!(std::fs::read(harness.state().reference_settings().path()).expect("cancelled library"), before);
        harness.get_by_label("Remove from library").click();
        harness.run_steps(5);
        assert_eq!(harness.state().workspace.citations.pending_remove.as_deref(), Some("noether1918"));
        let confirm = harness.get_by_label("Remove reference").rect();
        assert!(confirm.top() >= 0.0 && confirm.bottom() <= 1000.0, "confirmation is a visible pointer target: {confirm:?}");
        harness.get_by_label("Remove reference").click();
        harness.run_steps(5);
        assert!(harness.state().workspace.citations.references.is_empty());
        assert!(decode(&harness.state().reference_settings().get(SETTINGS_KEY).expect("saved library")).expect("read library").is_empty());
    }

    #[test]
    fn citations_insert_into_real_pages_in_both_formats() {
        let temp = TempDir::new("citation-page-content");
        let settings = Settings::at(temp.path().join("settings.toml"));
        let mut session = super::super::Session::new(&temp.path().join("notebooks"), settings).expect("session");
        let sample = nocturne_engine::sample::create_sample(&mut session, None).expect("sample");
        let references = Bibtex::parse(BIBTEX).expect("entries");
        let reference = &references[0];
        let citation = vec![Block::Paragraph(vec![Span { text: format!("[{}]", reference.key), link: reference.link(), ..Default::default() }])];
        let mut app = NocturneApp::new(session);
        for path in [&sample.html_page, &sample.md_page] {
            app.open_page(path);
            app.insert_citation_blocks(&citation);
            let keys = cited_keys(&app.editor.as_ref().expect("editor").blocks, &references);
            assert_eq!(keys, BTreeSet::from([reference.key.clone()]));
            let bibliography = bibliography(&references, &keys);
            app.insert_citation_blocks(&bibliography);
            app.save_now();
            let saved = nocturne_store::page::load_page(path).expect("saved page");
            let blocks = boxes::read(saved.format, &saved.body).0;
            assert!(blocks.windows(bibliography.len()).any(|window| window == bibliography));
        }
    }

    #[test]
    fn citation_library_works_at_phone_width_and_edit_opens_the_form() {
        let temp = TempDir::new("citation-phone");
        let settings = Settings::at(temp.path().join("settings.toml"));
        let session = super::super::Session::new(&temp.path().join("notebooks"), settings).expect("session");
        let mut app = NocturneApp::new(session);
        let reference = Bibtex::parse(BIBTEX).expect("entries").remove(0);
        let references = (0..20).map(|index| Reference { key: format!("entry{index:02}"), ..reference.clone() }).collect();
        app.save_citations(references, Notice::Imported);
        app.open_citations();
        let mut harness = Harness::builder().with_size(vec2(320.0, 900.0)).with_accessibility_check(false).build_ui_state(
            |ui, app: &mut NocturneApp| {
                app.citations_panel(ui.ctx());
            },
            app,
        );
        for _ in 0..4 {
            harness.step();
        }
        let export = harness.get_by_label("Copy library as BibTeX").rect();
        assert!(export.height() >= 43.9);
        assert!(export.left() >= 0.0 && export.right() <= 320.0);
        harness.get_all_by_label("Edit").last().expect("last reference edit").scroll_to_me();
        for _ in 0..4 {
            harness.step();
        }
        harness.get_all_by_label("Edit").last().expect("last reference edit").click();
        for _ in 0..12 {
            harness.step();
        }
        assert_eq!(harness.state().workspace.citations.editing.as_deref(), Some("entry19"));
        let editor_top = harness.get_by_label("New reference").rect();
        assert!(
            editor_top.top() >= 0.0 && editor_top.bottom() <= 900.0,
            "editor must be revealed after editing a scrolled reference: {editor_top:?}"
        );
        assert_eq!(harness.ctx.memory(|memory| memory.focused()), Some(Id::new(("citation-field", "title"))));
        let field = harness.state().focused_text_field(&harness.ctx).expect("platform keyboard has the draft");
        assert_eq!(field.text, reference.field("title"));
    }
}
