//! Replace raster printouts with original page content when it can be imported safely.
use super::{Sheet, highlights};
use crate::reading::ReadingPage;
use lopdf::{Dictionary, Document, Object, ObjectId, Stream};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};

const MAX_CONTENT: usize = 32 * 1024 * 1024;

fn content(doc: &Document, page: ObjectId) -> Option<Vec<u8>> {
    let raw = doc.get_dictionary(page).ok()?.get(b"Contents").ok()?;
    // lopdf silently ignores direct or malformed elements in a contents array.
    // Reject these rather than exporting a partially rendered page.
    if let Some(Object::Array(items)) = resolved(doc, raw)
        && items.iter().any(|item| item.as_reference().is_err())
    {
        return None;
    }
    let ids = doc.get_page_contents(page);
    // Missing or unrecognized content must retain the rendered page, rather than
    // silently replacing it with a blank form.
    if ids.is_empty() || ids.len() > 4096 {
        return None;
    }
    let mut result = Vec::new();
    for id in ids {
        let stream = doc.get_object(id).ok()?.as_stream().ok()?;
        let remaining = MAX_CONTENT.checked_sub(result.len())?;
        match stream.dict.get(b"Filter") {
            Err(_) => {
                if stream.content.len() > remaining {
                    return None;
                }
                result.extend_from_slice(&stream.content);
            }
            Ok(filter) if is_flate(filter) && stream.dict.get(b"DecodeParms").is_err() => {
                let mut decoded = Vec::new();
                flate2::read::ZlibDecoder::new(stream.content.as_slice()).take((remaining as u64) + 1).read_to_end(&mut decoded).ok()?;
                if decoded.len() > remaining {
                    return None;
                }
                result.extend(decoded);
            }
            _ => return None,
        }
        result.push(b'\n');
    }
    if result.iter().all(u8::is_ascii_whitespace) { None } else { Some(result) }
}

fn is_flate(filter: &Object) -> bool {
    match filter {
        Object::Name(name) => name == b"FlateDecode",
        Object::Array(filters) if filters.len() == 1 => filters[0].as_name().is_ok_and(|name| name == b"FlateDecode"),
        _ => false,
    }
}

fn resource_objects(doc: &Document, target: &Document, root: &Object) -> Option<BTreeMap<ObjectId, Object>> {
    let mut pending = vec![root.clone()];
    let mut seen = HashSet::new();
    let mut objects = BTreeMap::new();
    while let Some(object) = pending.pop() {
        if seen.len() > 100_000 || pending.len() > 100_000 {
            return None;
        }
        match object {
            Object::Reference(id) if seen.insert(id) => {
                // The same source object may be shared by many pages. Objects already
                // copied into the destination were checked during the earlier import.
                if target.objects.contains_key(&id) {
                    continue;
                }
                let value = doc.get_object(id).ok()?.clone();
                pending.push(value.clone());
                objects.insert(id, value);
            }
            Object::Array(values) => pending.extend(values),
            Object::Dictionary(dict) => {
                if [b"JS".as_slice(), b"JavaScript", b"OpenAction", b"AA", b"EmbeddedFiles"].iter().any(|key| dict.get(key).is_ok()) {
                    return None;
                }
                if dict
                    .get(b"Type")
                    .ok()
                    .and_then(|v| v.as_name().ok())
                    .is_some_and(|t| matches!(t, b"Filespec" | b"EmbeddedFile" | b"Action" | b"OCG" | b"OCMD"))
                {
                    return None;
                }
                pending.extend(dict.into_iter().map(|(_, v)| v));
            }
            Object::Stream(stream) => pending.push(Object::Dictionary(stream.dict)),
            _ => {}
        }
    }
    Some(objects)
}

fn inherited(doc: &Document, mut id: ObjectId, key: &[u8]) -> Option<Object> {
    for _ in 0..100 {
        let dict = doc.get_dictionary(id).ok()?;
        if let Ok(value) = dict.get(key) {
            return Some(value.clone());
        }
        id = dict.get(b"Parent").ok()?.as_reference().ok()?;
    }
    None
}

fn resolved<'a>(doc: &'a Document, obj: &'a Object) -> Option<&'a Object> {
    match obj {
        Object::Reference(id) => doc.get_object(*id).ok(),
        _ => Some(obj),
    }
}

// Hayro renders annotation appearances into the printout. Importing only the page
// content would lose those appearances, so retain the raster unless every annotation
// is a link with no appearance. Malformed annotation data is also unsafe to import.
fn plain_page(source: &Document, page: ObjectId) -> Option<()> {
    let page = source.get_dictionary(page).ok()?;
    let Ok(annots) = page.get(b"Annots") else { return Some(()) };
    let annots = resolved(source, annots)?.as_array().ok()?;
    for annot in annots {
        let dict = resolved(source, annot)?.as_dict().ok()?;
        let is_link = dict.get(b"Subtype").ok().and_then(|v| v.as_name().ok()) == Some(b"Link".as_slice());
        if !is_link || dict.get(b"AP").is_ok() {
            return None;
        }
    }
    Some(())
}

fn import(doc: &mut Document, source: &Document, page: ObjectId, target: ObjectId) -> Option<()> {
    plain_page(source, page)?;
    let box_obj = inherited(source, page, b"CropBox").or_else(|| inherited(source, page, b"MediaBox"))?;
    let rect = resolved(source, &box_obj)?.as_array().ok()?;
    if rect.len() != 4 {
        return None;
    }
    let mut values: Vec<f32> = rect.iter().map(|x| resolved(source, x).and_then(|v| v.as_float().ok())).collect::<Option<_>>()?;
    let media_obj = inherited(source, page, b"MediaBox")?;
    let media = resolved(source, &media_obj)?.as_array().ok()?;
    if media.len() != 4 {
        return None;
    }
    let media: Vec<f32> = media.iter().map(|x| resolved(source, x).and_then(|v| v.as_float().ok())).collect::<Option<_>>()?;
    if values.iter().chain(&media).any(|value| !value.is_finite()) {
        return None;
    }
    values[0] = values[0].max(media[0]);
    values[1] = values[1].max(media[1]);
    values[2] = values[2].min(media[2]);
    values[3] = values[3].min(media[3]);
    let (x0, y0, x1, y1) = (values[0], values[1], values[2], values[3]);
    let (w, h) = (x1 - x0, y1 - y0);
    if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
        return None;
    }
    let rotate = inherited(source, page, b"Rotate").and_then(|o| resolved(source, &o)?.as_i64().ok()).unwrap_or(0).rem_euclid(360);
    let matrix = match rotate {
        0 => [1.0 / w, 0.0, 0.0, 1.0 / h, -x0 / w, -y0 / h],
        90 => [0.0, -1.0 / w, 1.0 / h, 0.0, -y0 / h, x1 / w],
        180 => [-1.0 / w, 0.0, 0.0, -1.0 / h, x1 / w, y1 / h],
        270 => [0.0, 1.0 / w, -1.0 / h, 0.0, y1 / h, -x0 / w],
        _ => return None,
    };
    let resources = inherited(source, page, b"Resources").unwrap_or(Object::Dictionary(Dictionary::new()));
    let group = source.get_dictionary(page).ok()?.get(b"Group").ok().cloned();
    let data = content(source, page)?;
    let mut roots = vec![resources.clone()];
    if let Some(group) = &group {
        roots.push(group.clone());
    }
    let objects = resource_objects(source, doc, &Object::Array(roots))?;
    let mut dict = Dictionary::new();
    dict.set("Type", "XObject");
    dict.set("Subtype", "Form");
    dict.set("BBox", Object::Array(values.into_iter().map(Object::Real).collect()));
    dict.set("Matrix", Object::Array(matrix.into_iter().map(Object::Real).collect()));
    dict.set("Resources", resources);
    if let Some(group) = group {
        dict.set("Group", group);
    }
    doc.objects.extend(objects);
    let form = doc.add_object(Stream::new(dict, data));
    let page = doc.get_object_mut(target).ok()?.as_dict_mut().ok()?;
    let resources = page.get_mut(b"Resources").ok()?.as_dict_mut().ok()?;
    let xobjects = resources.get_mut(b"XObject").ok()?.as_dict_mut().ok()?;
    // The raster writer owns one private image per sheet. Free each one
    // immediately as its original form takes over, even on long documents.
    let raster = xobjects.get(b"Print").ok()?.as_reference().ok()?;
    xobjects.set("Print", Object::Reference(form));
    doc.objects.remove(&raster);
    Some(())
}

pub(super) fn replace(raster: impl Read, folder: &Path, sheets: &[Sheet], marks: &HashMap<String, ReadingPage>, margin: f32) -> Option<Document> {
    if !sheets.iter().any(|sheet| crate::reading::original_page(folder, &sheet.src).is_some()) {
        return None;
    }
    let mut doc = Document::load_from(raster).ok()?;
    let pages: Vec<_> = doc.get_pages().into_values().collect();
    if pages.len() != sheets.len() {
        return None;
    }
    // Process one original at a time: its object IDs and shared resources are reused
    // for all of its sheets, without retaining every source PDF in memory.
    let mut sources: BTreeMap<PathBuf, Vec<(&Sheet, u32, ObjectId)>> = BTreeMap::new();
    for (sheet, target) in sheets.iter().zip(pages) {
        if let Some((path, number)) = crate::reading::original_page(folder, &sheet.src) {
            sources.entry(path).or_default().push((sheet, number, target));
        }
    }
    let mut changed = false;
    let mut pending = sheets.iter().filter(|sheet| marks.contains_key(&sheet.src)).count();
    for (path, targets) in sources {
        // Hash, import and position selections against a single bounded snapshot,
        // even if the original file is being replaced by a sync provider.
        const LIMIT: u64 = 64 * 1024 * 1024;
        let Ok(file) = std::fs::File::open(&path) else { continue };
        if !file.metadata().is_ok_and(|metadata| metadata.len() <= LIMIT) {
            continue;
        }
        let mut bytes = Vec::new();
        if file.take(LIMIT + 1).read_to_end(&mut bytes).is_err() || bytes.len() as u64 > LIMIT {
            continue;
        }
        let digest: [u8; 32] = Sha256::digest(&bytes).into();
        let Ok(mut source) = Document::load_mem(&bytes) else { continue };
        if !crate::reading::supports_original(&source) {
            continue;
        }
        let Some(start) = doc.max_id.checked_add(1) else { continue };
        if u32::try_from(source.objects.len()).ok().and_then(|count| start.checked_add(count)).is_none() {
            continue;
        }
        source.renumber_objects_with(start);
        // Reserve the entire source range before adding any forms, avoiding collisions
        // between a form and resources imported by a subsequent page.
        doc.max_id = source.max_id;
        let source_pages = source.get_pages();
        let geometry = targets.iter().any(|(sheet, _, _)| marks.contains_key(&sheet.src)).then(|| highlights::open(bytes)).flatten();
        for (sheet, number, target) in targets {
            if crate::reading::matches_printout(folder, &sheet.src, &digest)
                && let Some(&page) = source_pages.get(&number)
            {
                changed |= import(&mut doc, &source, page, target).is_some();
                if let Some(reading) = marks.get(&sheet.src) {
                    highlights::annotate(&mut doc, target, reading, geometry.as_ref(), margin)?;
                    pending -= 1;
                    changed = true;
                }
            }
        }
    }
    if !changed || pending > 0 {
        return None;
    }
    // Discard the raster XObjects replaced by forms, while preserving fallback pages.
    doc.prune_objects();
    Some(doc)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::{Object, dictionary};
    use nocturne_store::testing::TempDir;
    use std::{fs, fs::File};

    #[test]
    fn shares_resources_and_preserves_annotated_and_empty_rasters() {
        let t = TempDir::new("vector-shared");
        let folder = t.path();
        fs::create_dir_all(folder.join("assets")).unwrap();
        let mut source = Document::with_version("1.6");
        let pages_id = source.new_object_id();
        let font = source.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
        let shared = source.add_object(dictionary! { "Font" => dictionary! { "F1" => font } });
        let content = source.add_object(Stream::new(dictionary! {}, b"BT /F1 12 Tf (Hello) Tj ET".to_vec()));
        let mut children = Vec::new();
        for index in 0..4 {
            let mut page = dictionary! {
                "Type" => "Page", "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 100.into(), 100.into()],
                "Resources" => shared,
            };
            if index != 3 {
                page.set("Contents", content);
            }
            if index == 2 {
                page.set("Annots", vec![Object::Dictionary(dictionary! { "Subtype" => "Stamp", "AP" => dictionary! {} })]);
            }
            children.push(source.add_object(page));
        }
        source.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => children.into_iter().map(Object::Reference).collect::<Vec<_>>(), "Count" => 4
            }),
        );
        let catalog = source.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        source.trailer.set("Root", catalog);
        source.save(folder.join("assets/test.pdf")).unwrap();
        let mut sheets = Vec::new();
        let mut paths = Vec::new();
        for page in 1..=4 {
            let src = format!("assets/test.pdf.printout-{page:03}.png");
            let path = folder.join(&src);
            image::RgbImage::from_pixel(10, 10, image::Rgb([255, 255, 255])).save(&path).unwrap();
            sheets.push(Sheet { src, x: 0.0, y: 0.0, width: 100.0, height: 100.0 });
            paths.push(path);
        }
        let raster_path = folder.join("raster.pdf");
        super::super::write_pdf(&mut File::create(&raster_path).unwrap(), &sheets, &paths, &[], &[], 0.0).unwrap();
        let output = replace(File::open(raster_path).unwrap(), folder, &sheets, &HashMap::new(), 0.0).expect("import");
        let mut print_objects = Vec::new();
        for id in output.get_pages().into_values() {
            let page = output.get_dictionary(id).unwrap();
            let resources = page.get(b"Resources").unwrap().as_dict().unwrap();
            let xobjects = resources.get(b"XObject").unwrap().as_dict().unwrap();
            let id = xobjects.get(b"Print").unwrap().as_reference().unwrap();
            print_objects.push(output.get_object(id).unwrap().as_stream().unwrap());
        }
        assert_eq!(
            print_objects.iter().map(|s| s.dict.get(b"Subtype").unwrap().as_name().unwrap()).collect::<Vec<_>>(),
            vec![b"Form".as_slice(), b"Form", b"Image", b"Image"]
        );
        assert_eq!(print_objects[0].dict.get(b"Resources").unwrap(), print_objects[1].dict.get(b"Resources").unwrap());
        let images = output
            .objects
            .values()
            .filter_map(|o| o.as_stream().ok())
            .filter(|s| s.dict.get(b"Subtype").ok().and_then(|v| v.as_name().ok()) == Some(b"Image".as_slice()))
            .count();
        assert_eq!(images, 2, "unreferenced imported-page rasters were pruned");
    }

    #[test]
    fn only_unadorned_links_can_skip_annotation_fallback() {
        let mut doc = Document::with_version("1.6");
        let page = doc.add_object(dictionary! { "Annots" => vec![Object::Dictionary(dictionary! { "Subtype" => "Link" })] });
        assert!(plain_page(&doc, page).is_some());
        doc.get_dictionary_mut(page).unwrap().set("Annots", vec![Object::Dictionary(dictionary! { "Subtype" => "Link", "AP" => dictionary! {} })]);
        assert!(plain_page(&doc, page).is_none());
        assert!(is_flate(&Object::Array(vec![Object::Name(b"FlateDecode".to_vec())])));
    }
}
