use std::io::{Cursor, Write};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

/// Build a DEFLATE-compressed ZIP archive in memory from (filename, bytes) entries.
pub fn build_zip_archive(entries: Vec<(String, Vec<u8>)>) -> Result<Vec<u8>, String> {
    let total_raw: usize = entries.iter().map(|(_, data)| data.len()).sum();
    let buf = Vec::with_capacity((total_raw / 2).max(1024));
    let cursor = Cursor::new(buf);
    let mut writer = ZipWriter::new(cursor);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    for (name, data) in entries {
        writer
            .start_file(name, options)
            .map_err(|e| format!("ZIP start_file failed: {e}"))?;
        writer
            .write_all(&data)
            .map_err(|e| format!("ZIP write_all failed: {e}"))?;
    }

    let cursor = writer
        .finish()
        .map_err(|e| format!("ZIP finish failed: {e}"))?;
    Ok(cursor.into_inner())
}
