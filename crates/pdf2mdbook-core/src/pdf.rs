use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use anyhow::{Context, Result};
use image::DynamicImage;
use pdfium_render::prelude::*;

static PDFIUM_INSTANCE: LazyLock<Mutex<Option<Pdfium>>> = LazyLock::new(|| Mutex::new(None));

fn pdfium_search_paths() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(p) = std::env::var("PDFIUM_PATH") {
        let path = PathBuf::from(p);
        out.push(if path.is_file() {
            path.parent().unwrap_or(Path::new(".")).to_path_buf()
        } else {
            path
        });
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            out.push(dir.to_path_buf());
            out.push(dir.join("lib"));
        }
    }
    // Local development lookup under third_party/pdfium/bin.
    if let Ok(cwd) = std::env::current_dir() {
        out.push(cwd.join("third_party/pdfium/bin"));
    }
    out
}

fn with_pdfium<T>(f: impl FnOnce(&Pdfium) -> Result<T>) -> Result<T> {
    let mut guard = PDFIUM_INSTANCE
        .lock()
        .map_err(|_| anyhow::anyhow!("PDFium mutex poisoned"))?;
    if guard.is_none() {
        let mut bound = None;
        for dir in pdfium_search_paths() {
            if let Ok(bindings) =
                Pdfium::bind_to_library(Pdfium::pdfium_platform_library_name_at_path(&dir))
            {
                bound = Some(bindings);
                break;
            }
        }
        let bindings = match bound {
            Some(b) => b,
            None => Pdfium::bind_to_system_library().context(
                "Could not load pdfium shared library. Place pdfium.dll next to the executable or set PDFIUM_PATH.",
            )?,
        };
        *guard = Some(Pdfium::new(bindings));
    }
    f(guard.as_ref().unwrap())
}

pub struct PdfInfo {
    pub page_count: usize,
    pub pages_with_text: usize,
}

pub fn inspect_pdf(pdf_path: &Path) -> Result<PdfInfo> {
    with_pdfium(|pdfium| {
        let doc = pdfium
            .load_pdf_from_file(pdf_path, None)
            .with_context(|| format!("Failed opening PDF {}", pdf_path.display()))?;
        let page_count = doc.pages().len() as usize;
        let mut pages_with_text = 0usize;
        for page in doc.pages().iter() {
            if let Ok(text) = page.text() {
                if !text.all().trim().is_empty() {
                    pages_with_text += 1;
                }
            }
        }
        Ok(PdfInfo {
            page_count,
            pages_with_text,
        })
    })
}

pub fn render_page_image(pdf_path: &Path, page_index: usize, dpi: u16) -> Result<DynamicImage> {
    with_pdfium(|pdfium| {
        let doc = pdfium
            .load_pdf_from_file(pdf_path, None)
            .with_context(|| format!("Failed opening PDF {}", pdf_path.display()))?;
        let page = doc
            .pages()
            .get(page_index as i32)
            .with_context(|| format!("Page index {page_index} out of bounds"))?;
        // PDF points are 72 per inch.
        let scale = dpi as f32 / 72.0;
        let target_width = (page.width().value * scale).round().max(1.0) as i32;
        let target_height = (page.height().value * scale).round().max(1.0) as i32;
        let render_config = PdfRenderConfig::new()
            .set_target_width(target_width)
            .set_target_height(target_height)
            .render_form_data(true);
        let bitmap = page
            .render_with_config(&render_config)
            .with_context(|| format!("Failed rendering page {page_index}"))?;
        Ok(bitmap.as_image()?)
    })
}
