//! Local concept matching and interactive neighbourhoods of cited research results.

use std::collections::{BTreeMap, BTreeSet};

use egui::{Ui, vec2};
use nocturne_formats::equations;

use super::{Action, Kind, Research, ResearchPage, Scope, Tab};
use crate::modal::{ButtonKind, touch_button};
use crate::theme::Tokens;
use std::path::{Path, PathBuf};

const CONCEPTS: &[&[&str]] = &[
    &[
        "linear algebra",
        "matrix",
        "matrices",
        "vector space",
        "eigenvalue",
        "eigenvalues",
        "eigenvector",
        "determinant",
        "algèbre linéaire",
        "matrice",
        "valeur propre",
    ],
    &["analysis", "calculus", "derivative", "differentiation", "integration", "integral", "antiderivative", "analyse", "dérivée", "intégrale"],
    &["limit", "limits", "convergence", "continuity", "continuous", "epsilon delta", "continu", "continuité", "limite"],
    &["topology", "topological", "open set", "closed set", "compactness", "connectedness", "topologie", "ensemble ouvert", "compacité"],
    &["group theory", "abelian", "subgroup", "homomorphism", "isomorphism", "group action", "groupe", "sous groupe", "homomorphisme"],
    &[
        "number theory",
        "divisibility",
        "prime",
        "primes",
        "congruence",
        "modular arithmetic",
        "théorie des nombres",
        "divisibilité",
        "nombre premier",
    ],
    &[
        "probability",
        "random variable",
        "expectation",
        "variance",
        "distribution",
        "probabilité",
        "variable aléatoire",
        "espérance",
        "loi de probabilité",
    ],
    &["graph theory", "adjacency", "spanning tree", "vertices", "vertex", "edges", "théorie des graphes", "sommet", "arête"],
    &[
        "optimization",
        "minimization",
        "maximization",
        "objective function",
        "lagrange multiplier",
        "optimisation",
        "minimisation",
        "multiplicateur de lagrange",
    ],
    &["geometry", "metric", "euclidean", "pythagorean", "angle", "géométrie", "métrique", "euclidien"],
    &["combinatorics", "counting", "permutation", "binomial coefficient", "pigeonhole", "combinatoire", "dénombrement", "coefficient binomial"],
    &[
        "quantum computing",
        "quantum computation",
        "qubit",
        "qubits",
        "quantum circuit",
        "quantum gate",
        "entanglement",
        "quantum information",
        "calcul quantique",
        "informatique quantique",
        "circuit quantique",
        "porte quantique",
        "intrication",
    ],
    &[
        "quantum field theory",
        "field theory",
        "quantum fields",
        "gauge field",
        "feynman diagram",
        "renormalization",
        "théorie quantique des champs",
        "théorie des champs",
        "champ de jauge",
        "diagramme de feynman",
        "renormalisation",
    ],
    &[
        "relativity",
        "special relativity",
        "general relativity",
        "spacetime",
        "light cone",
        "lorentz transformation",
        "relativité",
        "relativité générale",
        "espace temps",
        "cône de lumière",
        "transformation de lorentz",
    ],
    &[
        "symmetry",
        "symmetries",
        "noether",
        "conservation law",
        "conserved current",
        "invariance",
        "symétrie",
        "symétries",
        "loi de conservation",
        "courant conservé",
    ],
    &[
        "lagrangian mechanics",
        "lagrangian",
        "hamiltonian mechanics",
        "hamiltonian",
        "euler lagrange",
        "principle of least action",
        "mécanique lagrangienne",
        "lagrangien",
        "mécanique hamiltonienne",
        "hamiltonien",
        "principe de moindre action",
    ],
    &[
        "differential geometry",
        "manifold",
        "tangent space",
        "curvature",
        "geodesic",
        "riemannian",
        "géométrie différentielle",
        "variété différentielle",
        "espace tangent",
        "courbure",
        "géodésique",
        "riemannien",
    ],
    &["proof", "theorem", "lemma", "corollary", "induction", "contradiction", "preuve", "théorème", "lemme", "récurrence"],
];

fn normalized(text: &str) -> String {
    let mut result = String::new();
    for word in text.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()) {
        result.push(' ');
        result.extend(word.chars().flat_map(char::to_lowercase));
    }
    result.push(' ');
    result
}

fn contains_term(value: &str, term: &str) -> bool {
    value
        .match_indices(term)
        .any(|(start, term)| value.as_bytes().get(start.wrapping_sub(1)) == Some(&b' ') && value.as_bytes().get(start + term.len()) == Some(&b' '))
}

struct ConceptQuery {
    query: String,
    related_groups: Vec<&'static [&'static str]>,
}

impl ConceptQuery {
    fn new(raw: &str) -> Self {
        let query = normalized(raw);
        let related_groups = CONCEPTS.iter().copied().filter(|group| group.iter().any(|term| contains_term(&query, term))).collect();
        Self { query, related_groups }
    }

    fn score(&self, text: &str) -> u8 {
        let value = normalized(text);
        if self.query.trim().is_empty() {
            return 1;
        }
        if value.contains(&self.query) {
            return 3;
        }
        if self.query.split_whitespace().all(|word| contains_term(&value, word)) {
            return 2;
        }
        u8::from(self.related_groups.iter().any(|group| group.iter().any(|term| contains_term(&value, term))))
    }
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(super) enum Node {
    Note(std::path::PathBuf),
    Block(std::path::PathBuf, usize),
    Paper(String),
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Relation {
    Contains,
    Links,
    Cites,
    Depends,
}

impl Relation {
    fn label(self) -> &'static str {
        match self {
            Self::Contains => crate::tl_id!("ui.research.graph_contains"),
            Self::Links => crate::tl_id!("ui.research.graph_links"),
            Self::Cites => crate::tl_id!("ui.research.graph_cites"),
            Self::Depends => crate::tl_id!("ui.research.graph_depends"),
        }
    }
}

#[derive(Default)]
struct Graph {
    nodes: BTreeMap<Node, String>,
    incoming: BTreeMap<Node, Vec<(Node, Relation)>>,
    outgoing: BTreeMap<Node, Vec<(Node, Relation)>>,
}

impl Graph {
    fn index(pages: &[&ResearchPage], papers: &[super::super::citations::Paper], dependencies: bool) -> Self {
        let mut graph = Self::default();
        let mut edges = BTreeSet::new();
        let mut equations = BTreeMap::new();
        if !dependencies {
            for paper in papers {
                graph.nodes.insert(Node::Paper(paper.key.clone()), paper.title.clone());
            }
        }
        for page in pages {
            let note = Node::Note(page.path.clone());
            if !dependencies {
                graph.nodes.insert(note.clone(), page.title.clone());
            }
            for entry in &page.entries {
                let node = Node::Block(page.path.clone(), entry.block);
                if let Some((number, key)) = &entry.equation {
                    equations.insert((page.path.as_path(), key.as_str()), node.clone());
                    let label = crate::i18n::format_message_id("ui.equation_reference_number", &[("number", &number.to_string())]);
                    graph.nodes.insert(node.clone(), format!("{label} · {} · {}", entry.text, page.title));
                } else if !dependencies && !matches!(entry.kind, Kind::Heading | Kind::InlineMath) {
                    graph.nodes.insert(node.clone(), format!("{} · {}", entry.text, page.title));
                }
                if !dependencies && graph.nodes.contains_key(&node) {
                    edges.insert((note.clone(), Relation::Contains, node));
                }
            }
        }
        for page in pages {
            let mut linked_equations = BTreeMap::<usize, Vec<&Node>>::new();
            for link in &page.links {
                if let Some(target) = link.target.as_deref().zip(equations::fragment(&link.href)).and_then(|address| equations.get(&address)) {
                    linked_equations.entry(link.block + 1).or_default().push(target);
                }
            }
            for entry in &page.entries {
                if entry.equation.is_none() {
                    continue;
                }
                let source = Node::Block(page.path.clone(), entry.block);
                for key in tex_references(&entry.text) {
                    if let Some(target) = equations.get(&(page.path.as_path(), key)).filter(|&node| node != &source) {
                        edges.insert((source.clone(), Relation::Depends, target.clone()));
                    }
                }
                if let Some(targets) = linked_equations.get(&entry.block) {
                    for &target in targets.iter().filter(|&&node| node != &source) {
                        edges.insert((source.clone(), Relation::Depends, target.clone()));
                    }
                }
            }
            if dependencies {
                continue;
            }
            let note = Node::Note(page.path.clone());
            for link in &page.links {
                if let Some(target) = &link.target {
                    let to = Node::Note(target.clone());
                    if note != to && graph.nodes.contains_key(&to) {
                        edges.insert((note.clone(), Relation::Links, to));
                    }
                }
            }
            for (block, key) in &page.citations {
                let paper = Node::Paper(key.clone());
                if graph.nodes.contains_key(&paper) {
                    edges.insert((note.clone(), Relation::Cites, paper.clone()));
                    if let Some(statement) = page.entries.iter().rev().find(|entry| entry.block <= *block) {
                        let source = Node::Block(page.path.clone(), statement.block);
                        if graph.nodes.contains_key(&source) {
                            edges.insert((source, Relation::Cites, paper));
                        }
                    }
                }
            }
        }
        for (source, relation, target) in edges {
            graph.incoming.entry(target.clone()).or_default().push((source.clone(), relation));
            graph.outgoing.entry(source).or_default().push((target, relation));
        }
        graph
    }
}

fn tex_references(tex: &str) -> impl Iterator<Item = &str> {
    [r"\eqref{", r"\ref{"].into_iter().flat_map(move |command| {
        tex.match_indices(command).filter_map(move |(start, marker)| {
            let escapes = tex[..start].bytes().rev().take_while(|byte| *byte == b'\\').count();
            if !escapes.is_multiple_of(2) {
                return None;
            }
            let (key, _) = tex[start + marker.len()..].split_once('}')?;
            (!key.is_empty() && key.bytes().all(|value| value.is_ascii_alphanumeric() || matches!(value, b'-' | b'_' | b':' | b'.'))).then_some(key)
        })
    })
}

#[derive(Default)]
pub(super) struct Cache {
    scope: Option<(Scope, Option<PathBuf>, Option<PathBuf>)>,
    graph: Option<Graph>,
    dependencies: Option<Graph>,
    concepts: Option<(String, Vec<ConceptHit>, bool)>,
}

pub(super) fn show(ui: &mut Ui, state: &mut Research, current: Option<&Path>, notebook: Option<&Path>, tokens: &Tokens) -> (usize, Option<Action>) {
    let key = (state.scope, current.map(Path::to_path_buf), notebook.map(Path::to_path_buf));
    if state.cache.scope.as_ref() != Some(&key) {
        state.cache = Cache { scope: Some(key), ..Cache::default() };
    }
    let pages = || {
        state
            .pages
            .iter()
            .filter(|page| match state.scope {
                Scope::Page => current == Some(&page.path),
                Scope::Notebook => notebook.is_none_or(|book| book == page.notebook),
                Scope::All => true,
            })
            .collect::<Vec<_>>()
    };
    match state.tab {
        Tab::Concepts => {
            if state.query.trim().is_empty() {
                ui.weak(crate::tl_id!("ui.research.concepts_hint"));
                return (1, None);
            }
            if state.cache.concepts.as_ref().is_none_or(|(query, _, _)| query != &state.query) {
                let (hits, truncated) = concept_hits(&pages(), &state.papers, &state.query);
                state.cache.concepts = Some((state.query.clone(), hits, truncated));
            }
            state.cache.concepts.as_ref().map_or((0, None), |(_, hits, truncated)| show_concepts(ui, hits, *truncated, tokens))
        }
        Tab::Annotations => annotations(ui, &pages(), &state.pages, &state.query, tokens),
        Tab::Dependencies | Tab::Graph => {
            let dependencies = state.tab == Tab::Dependencies;
            let (cached, selected) =
                if dependencies { (&mut state.cache.dependencies, &mut state.equation) } else { (&mut state.cache.graph, &mut state.graph) };
            let graph = cached.get_or_insert_with(|| Graph::index(&pages(), &state.papers, dependencies));
            if !dependencies
                && selected.is_none()
                && state.query.trim().is_empty()
                && let Some(path) = current
            {
                *selected = Some(Node::Note(path.to_path_buf()));
            }
            show_graph(ui, graph, selected, &state.query, dependencies, tokens)
        }
        _ => (0, None),
    }
}

fn show_graph(ui: &mut Ui, graph: &Graph, selected: &mut Option<Node>, query: &str, dependencies: bool, tokens: &Tokens) -> (usize, Option<Action>) {
    if dependencies {
        ui.weak(crate::tl_id!("ui.research.dependencies_hint"));
    }
    let roots = || graph.nodes.iter().filter(|(_, label)| super::matches_query(query, &[label]));
    let current = selected.as_ref().and_then(|node| graph.nodes.get_key_value(node)).or_else(|| roots().next());
    let Some((center, label)) = current else { return (0, None) };
    egui::ComboBox::from_id_salt("research-graph-node")
        .selected_text(short(label, 48))
        .width((ui.available_width() - 12.0).max(0.0))
        .height(300.0)
        .show_ui(ui, |ui| {
            for (node, title) in roots() {
                if ui.selectable_label(node == center, short(title, 100)).on_hover_text(title).clicked() {
                    *selected = Some(node.clone());
                }
            }
        });
    let mut next = None;
    let mut action = None;
    let incoming = graph.incoming.get(center).map_or(&[][..], Vec::as_slice);
    let outgoing = graph.outgoing.get(center).map_or(&[][..], Vec::as_slice);
    let paint_branches = |ui: &mut Ui, incoming: bool, branches: &[(Node, Relation)], next: &mut Option<Node>| {
        if branches.is_empty() {
            return;
        }
        ui.weak(if incoming { crate::tl_id!("ui.research.graph_incoming") } else { crate::tl_id!("ui.research.graph_outgoing") });
        let origin = ui.cursor().min;
        let mut tail = origin.y;
        let connector = egui::Stroke::new(1.5, tokens.border);
        // Keep the branches inside the pane. A single arrow as long as a whole
        // collection would also scale up its arrowhead beyond the page margins.
        ui.horizontal_top(|ui| {
            ui.add_space(24.);
            ui.vertical(|ui| {
                for (node, relation) in branches {
                    let Some(label) = graph.nodes.get(node) else { continue };
                    let text = format!("{} · {}", relation.label(), short(label, 110));
                    let button = egui::Button::new(text).wrap().min_size(vec2(ui.available_width(), 44.)).corner_radius(9);
                    let response = ui.add(button).on_hover_text(label);
                    let joint = egui::pos2(origin.x + 6., response.rect.center().y);
                    let end = response.rect.left_center() - vec2(3., 0.);
                    let p = ui.painter();
                    p.line_segment([egui::pos2(joint.x, tail), joint], connector);
                    let edge = if response.hovered() || response.has_focus() { egui::Stroke::new(2., tokens.accent_text) } else { connector };
                    let (from, to) = if incoming { (end, joint + vec2(4., 0.)) } else { (joint, end) };
                    p.arrow(from, to - from, edge);
                    p.circle_filled(joint, 3.5, tokens.accent_text);
                    tail = joint.y;
                    if response.clicked() {
                        *next = Some(node.clone());
                    }
                }
            });
        });
    };
    let linked = !incoming.is_empty() || !outgoing.is_empty();
    egui::Frame::NONE.fill(tokens.faint).stroke((1., tokens.border_subtle)).corner_radius(10).inner_margin(10).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(egui::RichText::new(label).strong());
        if touch_button(ui, crate::tl_id!("ui.research.graph_open_node"), ButtonKind::Secondary, true, tokens).clicked() {
            action = Some(match center {
                Node::Note(path) => Action::Jump(path.clone(), 0),
                Node::Block(path, block) => Action::Jump(path.clone(), *block),
                Node::Paper(key) => Action::Paper(key.clone()),
            });
        }
    });
    paint_branches(ui, true, incoming, &mut next);
    paint_branches(ui, false, outgoing, &mut next);
    if !linked {
        ui.weak(crate::tl_id!("ui.research.graph_no_edges"));
    }
    if next.is_some() {
        *selected = next;
    }
    (1, action)
}

fn short(text: &str, limit: usize) -> String {
    let mut chars = text.chars();
    let mut result = chars.by_ref().take(limit).collect::<String>();
    if chars.next().is_some() {
        result.push('…');
    }
    result
}

type ConceptHit = (u8, String, String, Node);

fn concept_hits(pages: &[&ResearchPage], papers: &[super::super::citations::Paper], raw: &str) -> (Vec<ConceptHit>, bool) {
    let query = ConceptQuery::new(raw);
    let mut hits = Vec::new();
    for page in pages {
        for (block, text) in &page.prose {
            let score = query.score(text);
            if score > 0 {
                hits.push((score, text.as_str(), page.title.as_str(), Node::Block(page.path.clone(), *block)));
            }
        }
        let score = query.score(&page.title);
        if score > 0 {
            hits.push((score, page.title.as_str(), "", Node::Note(page.path.clone())));
        }
    }
    for paper in papers {
        let score = query.score(&paper.title).max(query.score(&paper.details));
        if score > 0 {
            hits.push((score, paper.title.as_str(), paper.key.as_str(), Node::Paper(paper.key.clone())));
        }
    }
    hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.cmp(b.2)).then_with(|| a.3.cmp(&b.3)));
    let truncated = hits.len() > 100;
    let hits = hits.into_iter().take(100).map(|(score, text, context, node)| (score, short(text, 220), context.to_owned(), node)).collect();
    (hits, truncated)
}

fn show_concepts(ui: &mut Ui, hits: &[ConceptHit], truncated: bool, tokens: &Tokens) -> (usize, Option<Action>) {
    let mut action = None;
    for (score, text, context, node) in hits {
        ui.label(egui::RichText::new(context).color(tokens.muted));
        if *score == 1 {
            ui.weak(crate::tl_id!("ui.research.concept_match"));
        }
        if ui.add_sized(vec2(ui.available_width(), 44.0), egui::Button::new(text).wrap()).clicked() {
            action = Some(match node {
                Node::Note(path) => Action::Jump(path.clone(), 0),
                Node::Block(path, block) => Action::Jump(path.clone(), *block),
                Node::Paper(key) => Action::Paper(key.clone()),
            });
        }
    }
    if truncated {
        ui.weak(crate::tl_id!("ui.research.concept_limit"));
    }
    (hits.len(), action)
}

fn annotations(ui: &mut Ui, pages: &[&ResearchPage], known_pages: &[ResearchPage], query: &str, tokens: &Tokens) -> (usize, Option<Action>) {
    let mut shown = 0;
    let mut action = None;
    for page in pages {
        for link in &page.links {
            if !super::super::pdf_excerpt::is_pdf_excerpt_link(&link.href) {
                continue;
            }
            let context = page.prose.iter().find(|(index, _)| index.checked_add(1) == Some(link.block)).map_or("", |(_, text)| text);
            let source = link.target.as_deref().and_then(|path| known_pages.iter().find(|page| page.path == path)).map_or("", |page| &page.title);
            if !super::matches_query(query, &[&page.title, context, &link.text, source]) {
                continue;
            }
            shown += 1;
            ui.label(egui::RichText::new(&page.title).strong());
            if !context.is_empty() {
                ui.label(short(context, 360));
            }
            ui.label(if source.is_empty() { &link.text } else { source });
            ui.horizontal_wrapped(|ui| {
                if touch_button(ui, crate::tl_id!("ui.research.annotation_note"), ButtonKind::Secondary, true, tokens).clicked() {
                    action = Some(Action::Jump(page.path.clone(), link.block));
                }
                if let Some(target) = &link.target
                    && touch_button(ui, crate::tl_id!("ui.research.annotation_pdf"), ButtonKind::Secondary, true, tokens).clicked()
                {
                    action = Some(Action::Pdf(target.clone(), link.href.clone()));
                }
            });
            ui.separator();
        }
    }
    (shown, action)
}

pub(super) fn citations_from_text(prose: &[(usize, String)]) -> Vec<(usize, String)> {
    prose
        .iter()
        .flat_map(|(block, text)| {
            text.split('[').skip(1).filter_map(move |part| {
                let (key, _) = part.split_once(']')?;
                (!key.is_empty() && key.len() <= 128 && key.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | ':' | '.' | '+' | '/')))
                    .then(|| (*block, key.to_owned()))
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::Entry;
    use super::*;

    #[test]
    fn related_concepts_match_without_shared_words_and_rank_after_literal_hits() {
        let q = ConceptQuery::new("linear algebra");
        assert_eq!(q.score("Linear algebra notes"), 3);
        assert_eq!(q.score("Diagonalizing a matrix"), 1);
        assert_eq!(q.score("Valeur propre et polynôme caractéristique"), 1);
        assert_eq!(q.score("Complex analysis"), 0);
        assert_eq!(ConceptQuery::new("matrix").score("matrixed text"), 0);
    }

    #[test]
    fn dependencies_link_only_explicit_same_page_references() {
        let page = ResearchPage {
            path: "test".into(),
            notebook: "book".into(),
            title: "Methods".into(),
            prose: Vec::new(),
            citations: Vec::new(),
            links: Vec::new(),
            entries: vec![
                Entry {
                    block: 1,
                    kind: Kind::Equation,
                    heading: None,
                    text: "x=2".into(),
                    equation: Some((1, "start".into())),
                    math_key: Some("x=2".into()),
                },
                Entry {
                    block: 2,
                    kind: Kind::Equation,
                    heading: None,
                    text: r"x^2=4\quad\eqref{start}\ref{missing}".into(),
                    equation: Some((2, "square".into())),
                    math_key: Some("x^2=4".into()),
                },
            ],
        };
        let start = Node::Block(page.path.clone(), 1);
        let end = Node::Block(page.path.clone(), 2);
        let graph = Graph::index(&[&page], &[], true);
        assert_eq!(graph.outgoing.get(&end), Some(&vec![(start.clone(), Relation::Depends)]));
        assert_eq!(graph.incoming.get(&start), Some(&vec![(end, Relation::Depends)]));
        assert_eq!(tex_references(r"\\ref{not-a-reference}\ref{real}").collect::<Vec<_>>(), ["real"]);
    }
}
