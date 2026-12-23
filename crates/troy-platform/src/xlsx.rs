//! Pure-Rust `.xlsx` (OOXML SpreadsheetML) exporter for the Collector table.

use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

use troy_model::{format_size, format_unix_timestamp, CollectorEntry, SizeUnit};

use crate::zip_writer::{ZipCompressionLevel, ZipStreamWriter};

/// Exports `entries` to a standards-compliant Excel `.xlsx` workbook at `out_path`.
///
/// Columns: `Full Path`, `Name`, `Type`, `Created`, `Modified`, `Size (Bytes)`, `Size`.
pub fn export_collector_to_xlsx(
    entries: &[CollectorEntry],
    size_unit: SizeUnit,
    out_path: &Path,
) -> Result<(), String> {
    let tmp_path = out_path.with_extension("xlsx.troy_tmp");
    let result = (|| -> std::io::Result<()> {
        let file = File::create(&tmp_path)?;
        let writer = BufWriter::new(file);
        let mut zip = ZipStreamWriter::new(writer);

        zip.write_bytes(
            "[Content_Types].xml",
            CONTENT_TYPES_XML.as_bytes(),
            ZipCompressionLevel::Medium,
        )?;
        zip.write_bytes(
            "_rels/.rels",
            RELS_XML.as_bytes(),
            ZipCompressionLevel::Medium,
        )?;
        zip.write_bytes(
            "xl/workbook.xml",
            WORKBOOK_XML.as_bytes(),
            ZipCompressionLevel::Medium,
        )?;
        zip.write_bytes(
            "xl/_rels/workbook.xml.rels",
            WORKBOOK_RELS_XML.as_bytes(),
            ZipCompressionLevel::Medium,
        )?;
        zip.write_bytes(
            "xl/styles.xml",
            STYLES_XML.as_bytes(),
            ZipCompressionLevel::Medium,
        )?;

        let sheet_xml = build_sheet_xml(entries, size_unit);
        zip.write_bytes(
            "xl/worksheets/sheet1.xml",
            sheet_xml.as_bytes(),
            ZipCompressionLevel::Medium,
        )?;

        let mut inner = zip.finish()?;
        use std::io::Write;
        inner.flush()?;
        Ok(())
    })();

    match result {
        Ok(()) => {
            if out_path.exists() {
                let _ = std::fs::remove_file(out_path);
            }
            std::fs::rename(&tmp_path, out_path).map_err(|e| {
                let _ = std::fs::remove_file(&tmp_path);
                format!("Failed to finalize XLSX file {}: {e}", out_path.display())
            })
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp_path);
            Err(format!("Failed to write XLSX file {}: {e}", out_path.display()))
        }
    }
}

fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if (c as u32) < 0x20 && c != '\t' && c != '\n' && c != '\r' => {}
            c => out.push(c),
        }
    }
    out
}

fn inline_str_cell(col: &str, row: usize, style: u32, text: &str) -> String {
    format!(
        "<c r=\"{col}{row}\" t=\"inlineStr\" s=\"{style}\"><is><t>{}</t></is></c>",
        xml_escape(text)
    )
}

fn num_cell(col: &str, row: usize, style: u32, val: u64) -> String {
    format!("<c r=\"{col}{row}\" s=\"{style}\"><v>{val}</v></c>")
}

fn build_sheet_xml(entries: &[CollectorEntry], size_unit: SizeUnit) -> String {
    let mut xml = String::with_capacity(1024 + entries.len() * 256);
    xml.push_str(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
<sheetViews><sheetView workbookViewId="0"><pane ySplit="1" topLeftCell="A2" activePane="bottomLeft" state="frozen"/></sheetView></sheetViews>
<cols>
  <col min="1" max="1" width="64" customWidth="1"/>
  <col min="2" max="2" width="28" customWidth="1"/>
  <col min="3" max="3" width="12" customWidth="1"/>
  <col min="4" max="4" width="22" customWidth="1"/>
  <col min="5" max="5" width="22" customWidth="1"/>
  <col min="6" max="6" width="18" customWidth="1"/>
  <col min="7" max="7" width="16" customWidth="1"/>
</cols>
<sheetData>
"#,
    );

    // Header row (style 1 = bold shaded header).
    xml.push_str("<row r=\"1\">");
    for (col, title) in [
        ("A", "Full Path"),
        ("B", "Name"),
        ("C", "Type"),
        ("D", "Created"),
        ("E", "Modified"),
        ("F", "Size (Bytes)"),
        ("G", "Size"),
    ] {
        xml.push_str(&inline_str_cell(col, 1, 1, title));
    }
    xml.push_str("</row>\n");

    for (idx, entry) in entries.iter().enumerate() {
        let row = idx + 2;
        let path_str = entry.path.to_string_lossy();
        let kind = if entry.is_dir { "Folder" } else { "File" };
        let created = format_unix_timestamp(entry.created_unix_secs);
        let modified = format_unix_timestamp(entry.modified_unix_secs);
        let formatted_size = format_size(entry.allocated_bytes, size_unit);

        xml.push_str(&format!("<row r=\"{row}\">"));
        xml.push_str(&inline_str_cell("A", row, 0, &path_str));
        xml.push_str(&inline_str_cell("B", row, 0, &entry.name));
        xml.push_str(&inline_str_cell("C", row, 0, kind));
        xml.push_str(&inline_str_cell("D", row, 0, &created));
        xml.push_str(&inline_str_cell("E", row, 0, &modified));
        xml.push_str(&num_cell("F", row, 2, entry.allocated_bytes));
        xml.push_str(&inline_str_cell("G", row, 0, &formatted_size));
        xml.push_str("</row>\n");
    }

    let last_row = entries.len() + 1;
    xml.push_str(&format!(
        "</sheetData><autoFilter ref=\"A1:G{last_row}\"/></worksheet>"
    ));
    xml
}

const CONTENT_TYPES_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
  <Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>
</Types>"#;

const RELS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#;

const WORKBOOK_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>
    <sheet name="Collector" sheetId="1" r:id="rId1"/>
  </sheets>
</workbook>"#;

const WORKBOOK_RELS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
</Relationships>"#;

const STYLES_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <fonts count="2">
    <font><sz val="11"/><name val="Calibri"/></font>
    <font><b/><sz val="11"/><name val="Calibri"/></font>
  </fonts>
  <fills count="3">
    <fill><patternFill patternType="none"/></fill>
    <fill><patternFill patternType="gray125"/></fill>
    <fill><patternFill patternType="solid"><fgColor rgb="FFE8EEF5"/></patternFill></fill>
  </fills>
  <borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders>
  <cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs>
  <cellXfs count="3">
    <xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/>
    <xf numFmtId="0" fontId="1" fillId="2" borderId="0" xfId="0" applyFont="1" applyFill="1"/>
    <xf numFmtId="3" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/>
  </cellXfs>
</styleSheet>"#;


