# Research and citations

## Jump to a result

Open a page, tap **Notebook tools > Research**, then enter part of a page title,
statement, equation or link. Results from the open page include your latest edits.
Other pages appear as the index reads them. Use **Refresh** if a file changed.

- Choose **This page**, **This notebook** or **All open notebooks** to change the scope.
- Under **Equations**, search both display equations and inline math, including table cells.
  Try `α₁` for `\alpha_{1}`, `∫` for `\int`, or `#eq-area` for an equation labelled `area`.
  Matching compares notation and ignores spacing. It does not evaluate formulas.
  Tap a result to jump to its block. Use **Copy LaTeX** to reuse the expression.
  Place the caret in an editable page before opening Research to **Insert reference** to
  a numbered display equation on another page.
- Under **Statements**, find a definition, theorem, lemma, proof, example or result.
  The index recognizes a heading or a paragraph beginning with the label in bold.
  **Insert a research block** adds a heading and a paragraph that you can edit.
- **Outline** lists headings. **Related pages** includes outgoing links and
  pages that link back to the current page. Open the source to read the context.

## Copy the current page to LaTeX

In the page editor, open **Notebook tools > Research > Equations** and tap
**Copy page as LaTeX**. Paste into a new `.tex` file. The document includes your
unsaved edits on this page regardless of search scope. Review it before compiling
with a Unicode-capable LaTeX engine and fonts for your writing system.

The export includes headings, prose, lists, tables, code as text, common math commands and
equation labels. Automatically named local equation links become `\eqref` references.
External links retain their captions. Unrecognized math commands appear as literal text.
Images and PDF sheets use text placeholders. Ink and canvas positioning stay in Nocturne.
For a visual copy with pen marks, use **Export annotated PDF** on a printout.

## Explore a collection

- **Concepts** searches notebook text and reference metadata on this device. Related vocabulary can
  match without repeating the search words. For example, searching *differential geometry* can
  find notes about geodesics or curvature. Exact matches appear above concept matches.
- **Equation dependencies** shows links between display equations. Use an existing equation
  reference in the paragraph immediately before a dependent equation, or a LaTeX `\ref{label}`
  or `\eqref{label}` within its source. Select a connected equation to explore further or open
  it in the notebook.
- **Research graph** follows page links, definitions, theorems, equations and citations to papers.
  Select a node, follow one of its connections or open the selected item. Adjust the scope to
  include related notes in another notebook.
- **PDF annotations** finds linked excerpts and figures across the selected collection. Open the
  note that contains an excerpt or go straight to its location on the source PDF printout.

Under a **Proof** heading, select **Collapse proof** to hide the blocks up to the next heading
of the same or greater rank in the same note container. Select **Expand proof** to read them.
Jumping to a search result inside a folded proof opens it automatically.

## Cite a source

1. Open **Notebook tools > Citations**. Choose **Add or edit a reference** to enter
   a title, a unique key and any available author, year, DOI or URL. Save the reference.
   Alternatively, open **Import Zotero, CSL JSON or BibTeX** and select an exported file or paste its contents.
2. Search by author, title, year, DOI, URL or citation key. Tap **Cite in page**
   to insert a marker such as `[Noether1918]`. A DOI or web address makes the
   marker a link. The marker stays readable without a link.
3. Choose **Insert cited bibliography** to add a References heading and entries for
   the keys used on that page. Citations and bibliography entries are ordinary page
   content in HTML and Markdown. Editing a library record leaves existing prose,
   links and bibliography entries intact.

## Move the reference library to another device

The library is local to this device. Choose **Copy library as BibTeX** and save
the text in a private file. On the other device, open the file in the import panel or paste its contents.
Import replaces entries with matching keys. Check those keys before importing.
A library holds up to 1,000 entries and 2 MiB of data. Keep your original BibTeX
file for specialized macros or formatting. Nocturne preserves common entry fields
and grouped text, and does not run a TeX processor.

Use **Edit** to correct an entry. Its key stays fixed so existing citations
continue to match. Removing an entry requires confirmation and leaves the notes
that cite it untouched.
