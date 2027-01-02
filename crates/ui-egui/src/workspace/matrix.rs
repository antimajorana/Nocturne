//! A small matrix grid editing the same LaTeX that the page already stores.

use egui::{Context, Id, Ui};
use nocturne_formats::{Block, boxes};

use super::{Dialog, NocturneApp, Panel};
use crate::modal::{ButtonKind, Modal, touch_button};

const SIDE: usize = 6;
const CELL_CHARS: usize = 88;
const STYLES: &[(&str, &str)] = &[("pmatrix", "( )"), ("bmatrix", "[ ]"), ("vmatrix", "| |"), ("Bmatrix", "{ }"), ("matrix", "A")];

pub(super) struct Matrix {
    rows: usize,
    columns: usize,
    style: &'static str,
    // Preserve values outside the current dimensions when resizing back and forth.
    cells: [[String; SIDE]; SIDE],
    replacement: Option<String>,
}

impl Default for Matrix {
    fn default() -> Self {
        Self { rows: 2, columns: 2, style: "pmatrix", cells: Default::default(), replacement: None }
    }
}

fn cell_id(row: usize, column: usize) -> Id {
    Id::new(("matrix-cell", row, column))
}

fn valid_cell(cell: &str) -> bool {
    !cell.contains(['$', '&', '%'])
        && !cell.contains(r"\\")
        && !cell.ends_with('\\')
        && !cell.contains(r"\begin")
        && !cell.contains(r"\end")
        && !cell.contains(r"\label")
        && !cell.chars().any(char::is_control)
        && cell.chars().count() <= CELL_CHARS
}

impl Matrix {
    /// Only take over complete, rectangular, single-level environments. A
    /// matrix inside a larger expression remains ordinary editable TeX.
    fn parse(source: &str) -> Option<Self> {
        let (style, body) = source.trim().strip_prefix(r"\begin{")?.split_once('}')?;
        let &(style, _) = STYLES.iter().find(|(name, _)| *name == style)?;
        let body = body.strip_suffix(&format!(r"\end{{{style}}}"))?.trim();
        if body.is_empty() || body.contains(r"\&") {
            return None;
        }
        let mut matrix = Self { rows: 0, columns: 0, style, ..Self::default() };
        for row in body.split(r"\\") {
            let cells = matrix.cells.get_mut(matrix.rows)?;
            let mut columns = 0;
            for cell in row.split('&').map(str::trim) {
                if cell.is_empty() || !valid_cell(cell) {
                    return None;
                }
                *cells.get_mut(columns)? = cell.to_owned();
                columns += 1;
            }
            if matrix.columns != 0 && columns != matrix.columns {
                return None;
            }
            matrix.columns = columns;
            matrix.rows += 1;
        }
        matrix.replacement = Some(source.into());
        Some(matrix)
    }

    fn source(&self) -> Option<String> {
        let mut rows = Vec::new();
        for row in &self.cells[..self.rows] {
            let mut cells = Vec::new();
            for cell in row[..self.columns].iter().map(|value| value.trim()) {
                if !valid_cell(cell) {
                    return None;
                }
                cells.push(if cell.is_empty() { "0" } else { cell });
            }
            rows.push(cells.join(" & "));
        }
        Some(format!(r"\begin{{{}}} {} \end{{{}}}", self.style, rows.join(r" \\ "), self.style))
    }

    pub(super) fn focused_text(&self, id: Id) -> Option<&str> {
        for row in 0..self.rows {
            for column in 0..self.columns {
                if cell_id(row, column) == id {
                    return Some(&self.cells[row][column]);
                }
            }
        }
        None
    }

    fn grid(&mut self, ui: &mut Ui, tokens: &crate::theme::Tokens) {
        ui.spacing_mut().interact_size = egui::Vec2::splat(44.);
        ui.spacing_mut().item_spacing.x = 2.;
        for (label, count) in [(crate::tl_id!("ui.number_of_rows"), &mut self.rows), (crate::tl_id!("ui.number_of_columns"), &mut self.columns)] {
            ui.label(label);
            ui.horizontal_wrapped(|ui| {
                for n in 1..=SIDE {
                    if crate::tool_settings::sized_choice(ui, &n.to_string(), *count == n, Some(44.), tokens) {
                        *count = n;
                    }
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            for &(style, delimiters) in STYLES {
                if crate::tool_settings::sized_choice(ui, delimiters, self.style == style, Some(52.), tokens) {
                    self.style = style;
                }
            }
        });
        ui.weak(crate::tl_id!("ui.research.matrix_hint"));
        let width = ((ui.available_width() - ui.spacing().item_spacing.x * (self.columns - 1) as f32) / self.columns as f32).clamp(72., 200.);
        egui::ScrollArea::horizontal().id_salt("matrix-grid").show(ui, |ui| {
            for row in 0..self.rows {
                ui.horizontal(|ui| {
                    for column in 0..self.columns {
                        let label = crate::i18n::format_message_id(
                            "ui.research.matrix_cell",
                            &[("row", &(row + 1).to_string()), ("column", &(column + 1).to_string())],
                        );
                        let response = ui.add_sized(
                            [width, 44.],
                            egui::TextEdit::singleline(&mut self.cells[row][column])
                                .id(cell_id(row, column))
                                .font(egui::TextStyle::Monospace)
                                .hint_text("0")
                                .char_limit(CELL_CHARS),
                        );
                        if response.gained_focus() {
                            response.scroll_to_me(None);
                        }
                        ui.ctx().accesskit_node_builder(response.id, |node| node.set_label(label.clone()));
                        response.on_hover_text(label);
                    }
                });
            }
        });
    }
}

impl NocturneApp {
    fn equation_source(&self) -> Option<&str> {
        let ed = self.editor.as_ref()?;
        let caret = ed.caret.as_ref()?;
        matches!(ed.blocks.get(caret.block), Some(Block::MathBlock(_))).then_some(caret.text.as_str())
    }

    pub(in crate::app) fn open_matrix(&mut self) {
        self.workspace.symbols.matrix = Some(self.equation_source().and_then(Matrix::parse).unwrap_or_default());
        self.dialog = Some(Dialog::NotebookTools(Panel::Symbols));
    }

    pub(super) fn matrix_panel(&mut self, ctx: &Context) -> bool {
        let tokens = self.tokens;
        let writable = self.page_is_writable() && !self.show_source;
        let Some(matrix) = self.workspace.symbols.matrix.as_mut() else { return false };
        let label = if matrix.replacement.is_some() { crate::tl_id!("ui.save") } else { crate::tl_id!("ui.insert") };
        let result = Modal::new("matrix", crate::tl_id!("ui.research.matrix")).width(555.).max_height_fraction(0.94).show(ctx, &tokens, |ui| {
            matrix.grid(ui, &tokens);
            let source = matrix.source().filter(|tex| crate::math_ocr::typesets(ui, tex));
            if let Some(tex) = &source {
                egui::ScrollArea::horizontal().id_salt("matrix-preview").show(ui, |ui| {
                    crate::mathview::display(ui, tex, 20., tokens.text);
                });
            } else {
                ui.colored_label(tokens.warn, crate::tl_id!("ui.latex_not_typeset"));
            }
            if !writable {
                ui.weak(crate::tl_id!("ui.research.writable_required"));
            }
            if touch_button(ui, label, ButtonKind::Primary, writable && source.is_some(), &tokens).clicked() {
                return source;
            }
            None
        });
        if let Some(tex) = result.inner {
            let original = matrix.replacement.take();
            self.workspace.symbols.matrix = None;
            if let Some(original) = original {
                if self.equation_source() != Some(&original) {
                    self.complain(crate::tl_id!("ui.research.writable_required"));
                    return false;
                }
                if let Some(ed) = self.editor.as_mut()
                    && let Some(caret) = ed.caret.as_mut()
                {
                    caret.selection = (0, caret.text.chars().count());
                    ed.across = None;
                }
                self.insert_in_page(&tex);
            } else if self.equation_source().is_some() {
                self.insert_in_page(&tex);
            } else if let Some(ed) = self.editor.as_ref() {
                self.insert_snippet_blocks(&boxes::write(ed.format, &[Block::MathBlock(tex)], None));
            }
            return false;
        }
        if result.closed || result.backdrop_clicked {
            self.workspace.symbols.matrix = None;
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matrix_editor_saves_a_live_equation_and_keeps_its_label() {
        use egui_kittest::{Harness, kittest::Queryable as _};
        use nocturne_store::{Settings, page, testing::TempDir};

        let temp = TempDir::new("matrix-touch");
        let settings = Settings::at(temp.path().join("settings.toml"));
        settings.set("privacy_welcome_seen", "true").expect("settings");
        let mut session = nocturne_engine::Session::new(&temp.path().join("notebooks"), settings).expect("session");
        let sample = nocturne_engine::sample::create_sample(&mut session, None).expect("sample");
        let source = r"\begin{pmatrix} 1 & 2 \\ 3 & 4 \end{pmatrix}";
        page::save_body(&sample.md_page, &format!("$$\n{source} \\label{{rotation}}\n$$\n")).expect("save");
        let mut app = NocturneApp::new(session);
        app.open_page(&sample.md_page);
        app.editor.as_mut().expect("editor").caret = Some(crate::pageedit::Caret { block: 0, text: source.into(), ..Default::default() });
        app.open_matrix();
        let grid = app.workspace.symbols.matrix.as_mut().expect("reopen");
        assert_eq!(grid.focused_text(cell_id(0, 0)), Some("1"));
        grid.cells[0][0] = r"\alpha".into();
        let mut harness = Harness::builder().with_size(egui::vec2(375., 760.)).with_accessibility_check(false).build_ui_state(
            |ui, app: &mut NocturneApp| {
                app.matrix_panel(ui.ctx());
            },
            app,
        );
        harness.run_steps(4);
        for label in ["1", "2", "3", "4", "5", "6"] {
            let choices = harness.query_all_by_label(label).map(|node| node.rect()).collect::<Vec<_>>();
            assert_eq!(choices.len(), 2);
            assert!(choices.iter().all(|rect| rect.width() >= 43.9 && rect.height() >= 43.9 && rect.right() <= 375.));
        }
        let save = harness.get_by_label("Save");
        assert!(save.rect().height() >= 43.9 && save.rect().right() <= 375.);
        save.click();
        harness.run_steps(3);
        harness.state_mut().save_now();
        let page = page::load_page(&sample.md_page).expect("updated");
        let blocks = boxes::read(page.format, &page.body).0;
        assert_eq!(blocks, [Block::MathBlock(r"\begin{pmatrix} \alpha & 2 \\ 3 & 4 \end{pmatrix} \label{rotation}".into())]);
    }

    #[test]
    fn matrix_editor_round_trips_rectangular_formulas_and_labels() {
        let mut grid = Matrix { columns: 3, ..Default::default() };
        grid.cells[0][0] = r"\alpha".into();
        grid.cells[1][2] = r"\frac{x}{y}".into();
        grid.columns = 2;
        assert!(!grid.source().expect("smaller").contains("frac"));
        grid.columns = 3;
        assert_eq!(grid.focused_text(cell_id(1, 2)), Some(r"\frac{x}{y}"));
        for &(name, _) in STYLES {
            grid.style = name;
            let source = grid.source().expect("valid");
            assert!(source.contains(r"\alpha & 0 & 0 \\ 0 & 0 & \frac{x}{y}"));
            let parsed = Matrix::parse(&source).expect("reopen");
            assert_eq!(parsed.source().as_ref(), Some(&source));
            assert_eq!(parsed.replacement.as_ref(), Some(&source));
            let blocks = [Block::MathBlock(nocturne_formats::equations::with_label(&source, "rotation"))];
            for format in nocturne_model::PageFormat::ALL {
                let body = boxes::write(format, &blocks, None);
                let read = boxes::read(format, &body).0;
                assert_eq!(read, blocks);
                assert_eq!(nocturne_formats::equations::locate(&read, "rotation"), Some(0));
            }
        }
    }

    #[test]
    fn matrix_editor_rejects_ragged_nested_or_oversized_input() {
        for source in [
            r"\begin{matrix} x & y \\ z \end{matrix}",
            r"\begin{matrix} \begin{matrix} a \end{matrix} \end{matrix}",
            r"\begin{matrix} a & b & c & d & e & f & g \end{matrix}",
            r"\begin{matrix} a \end{matrix}+1",
            r"\begin{matrix} a \& b \end{matrix}",
        ] {
            assert!(Matrix::parse(source).is_none());
        }
        let mut grid = Matrix::default();
        for invalid in [r"a & b", r"x \\ y", "$", r"\label{other}", "%"] {
            grid.cells[0][0] = invalid.to_owned();
            assert!(grid.source().is_none());
        }
    }
}
