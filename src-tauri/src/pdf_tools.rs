use std::collections::BTreeMap;
use std::fs;
use std::io::Cursor;
use std::path::Path;

use lopdf::{dictionary, Bookmark, Document, Object, ObjectId, Stream};
use serde::{Deserialize, Serialize};

use crate::ffmpeg::{unique_output_path, ExportResult};

#[derive(Debug, Clone, Deserialize)]
pub struct ImagesToPdfReq {
    pub image_paths: Vec<String>,
    pub page_size: String, // "auto", "a4", "letter"
    pub margin: f64,       // points (0..72)
}

#[derive(Debug, Clone, Deserialize)]
pub struct MergePdfsReq {
    pub pdf_paths: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SplitPdfReq {
    pub pdf_path: String,
    pub page_spec: String, // e.g. "1-3, 5, 8-10"
}

#[derive(Debug, Clone, Serialize)]
pub struct PdfInfo {
    pub path: String,
    pub filename: String,
    pub pages: usize,
    pub size: u64,
}

pub fn get_pdf_info(path: &str) -> Result<PdfInfo, String> {
    let p = Path::new(path);
    if !p.is_file() {
        return Err("File not found".to_string());
    }
    let doc = Document::load(p).map_err(|e| format!("Invalid PDF: {e}"))?;
    let pages = doc.get_pages().len();
    let size = fs::metadata(p).map(|m| m.len()).unwrap_or(0);
    let filename = p
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("document.pdf")
        .to_string();
    Ok(PdfInfo {
        path: path.to_string(),
        filename,
        pages,
        size,
    })
}

pub fn images_to_pdf(out_dir: &Path, req: ImagesToPdfReq) -> Result<ExportResult, String> {
    if req.image_paths.is_empty() {
        return Err("Add at least 1 image".to_string());
    }
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let mut page_ids: Vec<Object> = Vec::new();
    let margin = req.margin.clamp(0.0, 96.0);

    for img_path in &req.image_paths {
        let img = image::open(img_path).map_err(|e| format!("Could not read image: {e}"))?;
        let rgb = img.to_rgb8();
        let (iw, ih) = rgb.dimensions();
        let mut jpg_buf = Cursor::new(Vec::new());
        let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpg_buf, 90);
        enc.encode_image(&rgb).map_err(|e| e.to_string())?;
        let jpg_bytes = jpg_buf.into_inner();

        let (pw, ph) = match req.page_size.as_str() {
            "a4" => (595.28f64, 841.89f64),
            "letter" => (612.0f64, 792.0f64),
            _ => {
                // Auto fit: scale to comfortable 595pt width while preserving aspect ratio
                let scale = 595.28 / (iw.max(1) as f64);
                (595.28, (ih as f64) * scale)
            }
        };

        let avail_w = (pw - margin * 2.0).max(10.0);
        let avail_h = (ph - margin * 2.0).max(10.0);
        let scale = (avail_w / (iw.max(1) as f64)).min(avail_h / (ih.max(1) as f64));
        let dw = (iw as f64) * scale;
        let dh = (ih as f64) * scale;
        let dx = (pw - dw) / 2.0;
        let dy = (ph - dh) / 2.0;

        let img_stream = Stream::new(
            dictionary! {
                "Type" => "XObject",
                "Subtype" => "Image",
                "Width" => iw as i64,
                "Height" => ih as i64,
                "ColorSpace" => "DeviceRGB",
                "BitsPerComponent" => 8,
                "Filter" => "DCTDecode",
                "Length" => jpg_bytes.len() as i64,
            },
            jpg_bytes,
        );
        let img_id = doc.add_object(img_stream);

        let content_str = format!("q {dw:.2} 0 0 {dh:.2} {dx:.2} {dy:.2} cm /Im0 Do Q");
        let content_id = doc.add_object(Stream::new(dictionary! {}, content_str.into_bytes()));

        let resources_id = doc.add_object(dictionary! {
            "XObject" => dictionary! { "Im0" => img_id },
        });

        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), (pw as f32).into(), (ph as f32).into()],
            "Resources" => resources_id,
            "Contents" => content_id,
        });
        page_ids.push(page_id.into());
    }

    let count = page_ids.len();
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => page_ids,
            "Count" => count as i64,
        }),
    );

    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);

    let out_path = unique_output_path(out_dir, "Images", "", "pdf");
    doc.save(&out_path)
        .map_err(|e| format!("Failed saving PDF: {e}"))?;
    let size = fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);
    Ok(ExportResult {
        ok: true,
        filename: out_path.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string(),
        output_path: out_path.to_string_lossy().to_string(),
        size,
        original_size: 0,
        message: format!("Created {count}-page PDF"),
    })
}

pub fn merge_pdfs(out_dir: &Path, req: MergePdfsReq) -> Result<ExportResult, String> {
    if req.pdf_paths.len() < 2 {
        return Err("Add at least 2 PDF files".to_string());
    }
    let mut max_id = 1u32;
    let mut documents_pages: BTreeMap<ObjectId, Object> = BTreeMap::new();
    let mut documents_objects: BTreeMap<ObjectId, Object> = BTreeMap::new();
    let mut document = Document::with_version("1.5");
    let mut orig_total = 0u64;

    for path in &req.pdf_paths {
        orig_total += fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        let mut doc = Document::load(path).map_err(|e| format!("Failed reading PDF: {e}"))?;
        let mut first = false;
        doc.renumber_objects_with(max_id);
        max_id = doc.max_id + 1;

        for (_, object_id) in doc.get_pages() {
            if !first {
                let name = Path::new(path)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Doc")
                    .to_string();
                let bm = Bookmark::new(name, [0.0, 0.0, 1.0], 0, object_id);
                document.add_bookmark(bm, None);
                first = true;
            }
            if let Ok(obj) = doc.get_object(object_id) {
                documents_pages.insert(object_id, obj.to_owned());
            }
        }
        documents_objects.extend(doc.objects);
    }

    let mut catalog_object: Option<(ObjectId, Object)> = None;
    let mut pages_object: Option<(ObjectId, Object)> = None;

    for (object_id, object) in documents_objects.iter() {
        match object.type_name().unwrap_or("") {
            "Catalog" => {
                catalog_object = Some((
                    if let Some((id, _)) = catalog_object { id } else { *object_id },
                    object.clone(),
                ));
            }
            "Pages" => {
                if let Ok(dictionary) = object.as_dict() {
                    let mut dictionary = dictionary.clone();
                    if let Some((_, ref existing)) = pages_object {
                        if let Ok(old_dict) = existing.as_dict() {
                            dictionary.extend(old_dict);
                        }
                    }
                    pages_object = Some((
                        if let Some((id, _)) = pages_object { id } else { *object_id },
                        Object::Dictionary(dictionary),
                    ));
                }
            }
            "Page" | "Outlines" | "Outline" => {}
            _ => {
                document.objects.insert(*object_id, object.clone());
            }
        }
    }

    let (pages_id, pages_obj) = pages_object.ok_or("Could not find PDF pages root")?;
    let (catalog_id, catalog_obj) = catalog_object.ok_or("Could not find PDF catalog")?;

    for (object_id, object) in documents_pages.iter() {
        if let Ok(dictionary) = object.as_dict() {
            let mut dictionary = dictionary.clone();
            dictionary.set("Parent", pages_id);
            document
                .objects
                .insert(*object_id, Object::Dictionary(dictionary));
        }
    }

    if let Ok(dictionary) = pages_obj.as_dict() {
        let mut dictionary = dictionary.clone();
        dictionary.set("Count", documents_pages.len() as u32);
        dictionary.set(
            "Kids",
            documents_pages
                .keys()
                .map(|&id| Object::Reference(id))
                .collect::<Vec<_>>(),
        );
        document
            .objects
            .insert(pages_id, Object::Dictionary(dictionary));
    }

    if let Ok(dictionary) = catalog_obj.as_dict() {
        let mut dictionary = dictionary.clone();
        dictionary.set("Pages", pages_id);
        dictionary.remove(b"Outlines");
        document
            .objects
            .insert(catalog_id, Object::Dictionary(dictionary));
    }

    document.trailer.set("Root", catalog_id);
    document.max_id = document.objects.len() as u32;
    document.renumber_objects();
    document.compress();

    let out_path = unique_output_path(out_dir, "Merged", "", "pdf");
    document
        .save(&out_path)
        .map_err(|e| format!("Failed saving merged PDF: {e}"))?;
    let size = fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);
    Ok(ExportResult {
        ok: true,
        filename: out_path.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string(),
        output_path: out_path.to_string_lossy().to_string(),
        size,
        original_size: orig_total,
        message: format!("Merged {} PDFs ({} pages)", req.pdf_paths.len(), documents_pages.len()),
    })
}

fn parse_page_spec(spec: &str, max_page: u32) -> Result<Vec<u32>, String> {
    let mut keep = Vec::new();
    for part in spec.split(',') {
        let t = part.trim();
        if t.is_empty() {
            continue;
        }
        if let Some((a, b)) = t.split_once('-') {
            let start = a.trim().parse::<u32>().map_err(|_| format!("Invalid range: {t}"))?;
            let end = b.trim().parse::<u32>().map_err(|_| format!("Invalid range: {t}"))?;
            if start == 0 || end == 0 || start > end || end > max_page {
                return Err(format!("Range {t} out of bounds (1–{max_page})"));
            }
            for p in start..=end {
                if !keep.contains(&p) {
                    keep.push(p);
                }
            }
        } else {
            let p = t.parse::<u32>().map_err(|_| format!("Invalid page number: {t}"))?;
            if p == 0 || p > max_page {
                return Err(format!("Page {p} out of bounds (1–{max_page})"));
            }
            if !keep.contains(&p) {
                keep.push(p);
            }
        }
    }
    if keep.is_empty() {
        return Err("Enter pages to extract (e.g. 1-3, 5)".to_string());
    }
    Ok(keep)
}

pub fn split_pdf(out_dir: &Path, req: SplitPdfReq) -> Result<ExportResult, String> {
    let orig_size = fs::metadata(&req.pdf_path).map(|m| m.len()).unwrap_or(0);
    let mut doc = Document::load(&req.pdf_path).map_err(|e| format!("Invalid PDF: {e}"))?;
    let total_pages = doc.get_pages().len() as u32;
    if total_pages == 0 {
        return Err("PDF has no pages".to_string());
    }
    let keep = parse_page_spec(&req.page_spec, total_pages)?;
    let to_delete: Vec<u32> = (1..=total_pages).filter(|p| !keep.contains(p)).collect();
    if !to_delete.is_empty() {
        doc.delete_pages(&to_delete);
    }
    doc.prune_objects();
    doc.compress();

    let stem = Path::new(&req.pdf_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("document");
    let out_path = unique_output_path(out_dir, stem, "pages", "pdf");
    doc.save(&out_path)
        .map_err(|e| format!("Failed saving extracted PDF: {e}"))?;
    let size = fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);
    Ok(ExportResult {
        ok: true,
        filename: out_path.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string(),
        output_path: out_path.to_string_lossy().to_string(),
        size,
        original_size: orig_size,
        message: format!("Extracted {} page(s)", keep.len()),
    })
}
