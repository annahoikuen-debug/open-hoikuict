use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Write as _;
use std::sync::{Mutex, OnceLock};

use flate2::write::ZlibEncoder;
use flate2::Compression;
use pdf_writer::types::{CidFontType, FontFlags, SystemInfo, UnicodeCmap};
use pdf_writer::{Content, Finish, Name, Pdf, Rect, Ref, Str, TextStr};
use rayon::prelude::*;
use serde::Deserialize;
use subsetter::GlyphRemapper;
use ttf_parser::Face;

use crate::doc_export::build_zip_archive;

const A4_LANDSCAPE_W: f32 = 841.8898;
const A4_LANDSCAPE_H: f32 = 595.2756;

static FONT_CACHE: OnceLock<Mutex<HashMap<String, Vec<u8>>>> = OnceLock::new();

fn load_font_bytes(font_path: &str) -> Result<Vec<u8>, String> {
    let cache = FONT_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    {
        let guard = cache.lock().map_err(|e| format!("Font cache lock error: {e}"))?;
        if let Some(bytes) = guard.get(font_path) {
            return Ok(bytes.clone());
        }
    }
    let bytes = fs::read(font_path)
        .map_err(|e| format!("Failed to read font file '{font_path}': {e}"))?;
    let mut guard = cache.lock().map_err(|e| format!("Font cache lock error: {e}"))?;
    guard.insert(font_path.to_string(), bytes.clone());
    Ok(bytes)
}

#[derive(Debug, Clone, Deserialize)]
pub struct PdfCell {
    pub row: f32,
    pub col: f32,
    pub height: f32,
    pub span: f32,
    pub lines: Vec<String>,
    pub style: String,
    pub font_size: f32,
    pub leading: f32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PdfPage {
    pub cells: Vec<PdfCell>,
    pub caption: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PdfLayout {
    pub title: String,
    pub width: f32,
    pub pages: Vec<PdfPage>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct BatchPdfItem {
    pub filename: String,
    pub layout: PdfLayout,
}

fn zlib_compress(data: &[u8]) -> Vec<u8> {
    let mut enc = ZlibEncoder::new(Vec::with_capacity(data.len() / 2), Compression::fast());
    let _ = enc.write_all(data);
    enc.finish().unwrap_or_else(|_| data.to_vec())
}

pub fn render_monthly_pdf_bytes(
    layout: &PdfLayout,
    font_path: &str,
    fixture: bool,
) -> Result<Vec<u8>, String> {
    let font_data = load_font_bytes(font_path)?;
    let face = Face::parse(&font_data, 0).map_err(|e| format!("Invalid TTF font: {e:?}"))?;
    let units_per_em = face.units_per_em() as f32;

    // 1. 使用される全文字を収集し、GlyphRemapper でグリフIDをリマップ
    let mut remapper = GlyphRemapper::new();
    remapper.remap(0); // .notdef = 0
    let mut char_to_sub_gid: HashMap<char, u16> = HashMap::new();
    let mut gid_to_char: BTreeMap<u16, char> = BTreeMap::new();
    let mut gid_widths: BTreeMap<u16, f32> = BTreeMap::new();
    gid_widths.insert(0, 1000.0);

    let mut register_str = |s: &str| {
        for ch in s.chars() {
            if !char_to_sub_gid.contains_key(&ch) {
                let orig_gid = face.glyph_index(ch).map(|g| g.0).unwrap_or(0);
                let sub_gid = remapper.remap(orig_gid);
                char_to_sub_gid.insert(ch, sub_gid);
                gid_to_char.entry(sub_gid).or_insert(ch);
                let adv = face.glyph_hor_advance(ttf_parser::GlyphId(orig_gid)).unwrap_or(0) as f32;
                gid_widths.insert(sub_gid, adv * 1000.0 / units_per_em);
            }
        }
    };

    let total_pages = layout.pages.len();
    for (idx, page) in layout.pages.iter().enumerate() {
        for cell in &page.cells {
            for line in &cell.lines {
                register_str(line);
            }
        }
        let footer_left = if fixture {
            format!("操作見本（架空データ）　{}", page.caption)
        } else {
            page.caption.clone()
        };
        register_str(&footer_left);
        register_str(&format!("{} / {}", idx + 1, total_pages));
    }

    let subset_bytes = subsetter::subset(&font_data, 0, &remapper)
        .map_err(|e| format!("Font subsetting failed: {e:?}"))?;
    let compressed_font = zlib_compress(&subset_bytes);

    let text_width_pt = |s: &str, font_size: f32| -> f32 {
        let mut total_units = 0.0f32;
        for ch in s.chars() {
            let gid = *char_to_sub_gid.get(&ch).unwrap_or(&0);
            total_units += *gid_widths.get(&gid).unwrap_or(&500.0);
        }
        total_units * font_size / 1000.0
    };

    let encode_gids_hex = |s: &str| -> Vec<u8> {
        let mut bytes = Vec::with_capacity(s.chars().count() * 2);
        for ch in s.chars() {
            let gid = *char_to_sub_gid.get(&ch).unwrap_or(&0);
            bytes.push((gid >> 8) as u8);
            bytes.push((gid & 0xFF) as u8);
        }
        bytes
    };

    // PDF オブジェクト構築
    let mut pdf = Pdf::new();
    let mut next_id = 1i32;
    let mut alloc = || {
        let r = Ref::new(next_id);
        next_id += 1;
        r
    };

    let catalog_id = alloc();
    let pages_id = alloc();
    let info_id = alloc();
    let font_id = alloc();
    let cid_font_id = alloc();
    let font_desc_id = alloc();
    let font_stream_id = alloc();
    let to_unicode_id = alloc();

    let page_ids: Vec<Ref> = (0..total_pages).map(|_| alloc()).collect();
    let content_ids: Vec<Ref> = (0..total_pages).map(|_| alloc()).collect();

    pdf.catalog(catalog_id).pages(pages_id);
    pdf.pages(pages_id)
        .kids(page_ids.iter().copied())
        .count(total_pages as i32);

    let mut info = pdf.document_info(info_id);
    info.title(TextStr(&layout.title));
    info.author(TextStr("open-hoikuict"));
    info.finish();

    // Type0 Font
    let font_name = Name(b"MonthlyNotoSansJP");
    let mut type0 = pdf.type0_font(font_id);
    type0.base_font(font_name);
    type0.encoding_predefined(Name(b"Identity-H"));
    type0.descendant_font(cid_font_id);
    type0.to_unicode(to_unicode_id);
    type0.finish();

    // CIDFont
    let mut cid_font = pdf.cid_font(cid_font_id);
    cid_font.subtype(CidFontType::Type2);
    cid_font.base_font(font_name);
    cid_font.system_info(SystemInfo {
        registry: Str(b"Adobe"),
        ordering: Str(b"Identity"),
        supplement: 0,
    });
    cid_font.font_descriptor(font_desc_id);
    cid_font.default_width(1000.0);
    cid_font.cid_to_gid_map_predefined(Name(b"Identity"));
    {
        let mut widths = cid_font.widths();
        for (&gid, &w) in &gid_widths {
            widths.consecutive(gid, [w]);
        }
    }
    cid_font.finish();

    // FontDescriptor
    let bbox = face.global_bounding_box();
    let scale = 1000.0 / units_per_em;
    let mut desc = pdf.font_descriptor(font_desc_id);
    desc.name(font_name);
    desc.flags(FontFlags::SYMBOLIC);
    desc.bbox(Rect::new(
        bbox.x_min as f32 * scale,
        bbox.y_min as f32 * scale,
        bbox.x_max as f32 * scale,
        bbox.y_max as f32 * scale,
    ));
    desc.italic_angle(0.0);
    desc.ascent(face.ascender() as f32 * scale);
    desc.descent(face.descender() as f32 * scale);
    desc.cap_height(face.capital_height().unwrap_or(face.ascender()) as f32 * scale);
    desc.stem_v(80.0);
    desc.font_file2(font_stream_id);
    desc.finish();

    // FontFile2 stream
    let mut fstream = pdf.stream(font_stream_id, &compressed_font);
    fstream.filter(pdf_writer::Filter::FlateDecode);
    fstream.pair(Name(b"Length1"), subset_bytes.len() as i32);
    fstream.finish();

    // ToUnicode CMap
    let mut cmap = UnicodeCmap::new(Name(b"MonthlyCMap"), SystemInfo {
        registry: Str(b"Adobe"),
        ordering: Str(b"Identity"),
        supplement: 0,
    });
    for (&gid, &ch) in &gid_to_char {
        cmap.pair(gid, ch);
    }
    let cmap_bytes = zlib_compress(&cmap.finish());
    pdf.stream(to_unicode_id, &cmap_bytes)
        .filter(pdf_writer::Filter::FlateDecode);

    // Pages
    let col_w = layout.width / 72.0;
    for (idx, page_data) in layout.pages.iter().enumerate() {
        let mut page = pdf.page(page_ids[idx]);
        page.parent(pages_id);
        page.media_box(Rect::new(0.0, 0.0, A4_LANDSCAPE_W, A4_LANDSCAPE_H));
        page.contents(content_ids[idx]);
        page.resources().fonts().pair(Name(b"F1"), font_id);
        page.finish();

        let mut content = Content::new();
        for cell in &page_data.cells {
            let x = 28.35 + cell.col * col_w;
            let top = 28.35 + cell.row * 6.0;
            let width = cell.span * col_w;
            let height = cell.height * 6.0;
            let y = A4_LANDSCAPE_H - top - height;

            if cell.style == "label" {
                content.set_fill_rgb(0.94, 0.95, 0.94);
            } else {
                content.set_fill_rgb(1.0, 1.0, 1.0);
            }
            content.set_stroke_rgb(0.35, 0.4, 0.37);
            content.set_line_width(0.6);
            content.rect(x, y, width, height);
            if cell.style != "title" {
                content.fill_nonzero_and_stroke();
            } else {
                content.fill_nonzero();
            }

            content.set_fill_rgb(0.08, 0.1, 0.09);
            content.begin_text();
            content.set_font(Name(b"F1"), cell.font_size);

            let pad = if cell.style == "calendar" { 2.0 } else { 3.0 };
            let centered = cell.style == "label" || cell.style == "name";
            for (li, line) in cell.lines.iter().enumerate() {
                if line.is_empty() {
                    continue;
                }
                let baseline = A4_LANDSCAPE_H
                    - top
                    - cell.font_size
                    - pad
                    - (li as f32) * cell.leading;
                let tx = if centered {
                    x + width / 2.0 - text_width_pt(line, cell.font_size) / 2.0
                } else {
                    x + 4.0
                };
                content.save_state();
                content.set_text_matrix([1.0, 0.0, 0.0, 1.0, tx, baseline]);
                let hex_bytes = encode_gids_hex(line);
                content.show(Str(&hex_bytes));
                content.restore_state();
            }
            content.end_text();
        }

        // Footer
        content.set_fill_rgb(0.08, 0.1, 0.09);
        content.begin_text();
        content.set_font(Name(b"F1"), 8.0);
        let footer_left = if fixture {
            format!("操作見本（架空データ）　{}", page_data.caption)
        } else {
            page_data.caption.clone()
        };
        if !footer_left.is_empty() {
            content.set_text_matrix([1.0, 0.0, 0.0, 1.0, 28.35, 17.0]);
            content.show(Str(&encode_gids_hex(&footer_left)));
        }
        let page_num = format!("{} / {}", idx + 1, total_pages);
        let right_x = 813.55 - text_width_pt(&page_num, 8.0);
        content.set_text_matrix([1.0, 0.0, 0.0, 1.0, right_x, 17.0]);
        content.show(Str(&encode_gids_hex(&page_num)));
        content.end_text();

        let raw_stream = content.finish();
        let comp_stream = zlib_compress(&raw_stream);
        pdf.stream(content_ids[idx], &comp_stream)
            .filter(pdf_writer::Filter::FlateDecode);
    }

    Ok(pdf.finish())
}

pub fn render_monthly_batch_zip_bytes(
    items: Vec<BatchPdfItem>,
    font_path: &str,
    fixture: bool,
) -> Result<Vec<u8>, String> {
    // 事前にフォントをキャッシュへ読み込んでおく
    let _ = load_font_bytes(font_path)?;

    let entries: Result<Vec<(String, Vec<u8>)>, String> = items
        .into_par_iter()
        .map(|item| {
            let pdf = render_monthly_pdf_bytes(&item.layout, font_path, fixture)?;
            Ok((item.filename, pdf))
        })
        .collect();

    build_zip_archive(entries?)
}
