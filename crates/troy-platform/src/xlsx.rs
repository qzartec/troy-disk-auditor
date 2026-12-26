use std::io::{self, BufWriter, Read, Write};
use std::path::Path;

use troy_model::{format_size, format_unix_timestamp, CollectorEntry, SizeUnit};

use crate::atomic_tx::{AtomicCommitOptions, AtomicFileTransaction};
use crate::zip_writer::{ZipCompressionLevel, ZipStreamWriter};

pub const MAX_EXCEL_CELL_UTF16_UNITS: usize = 32_767;
pub const MAX_DATA_ROWS_PER_SHEET: usize = 1_048_575;

pub fn export_collector_to_xlsx(
    entries: &[CollectorEntry],
    size_unit: SizeUnit,
    out_path: &Path,
) -> Result<(), String> {
    export_collector_to_xlsx_with_sheet_limit(entries, size_unit, out_path, MAX_DATA_ROWS_PER_SHEET)
}

pub fn export_collector_to_xlsx_with_sheet_limit(
    entries: &[CollectorEntry],
    size_unit: SizeUnit,
    out_path: &Path,
    rows_per_sheet: usize,
) -> Result<(), String> {
    let chunk_size = rows_per_sheet.clamp(1, MAX_DATA_ROWS_PER_SHEET);
    let sheet_count = if entries.is_empty() {
        1
    } else {
        entries.len().div_ceil(chunk_size)
    };

    let tx = AtomicFileTransaction::create(out_path)
        .map_err(|e| format!("Failed to create XLSX staging file for {}: {e}", out_path.display()))?;

    let write_res = (|| -> io::Result<AtomicFileTransaction> {
        let writer = BufWriter::with_capacity(64 * 1024, tx);
        let mut zip = ZipStreamWriter::new(writer);

        let content_types = build_content_types_xml(sheet_count);
        zip.write_bytes(
            "[Content_Types].xml",
            content_types.as_bytes(),
            ZipCompressionLevel::Medium,
        )?;
        zip.write_bytes(
            "_rels/.rels",
            RELS_XML.as_bytes(),
            ZipCompressionLevel::Medium,
        )?;
        let workbook = build_workbook_xml(sheet_count);
        zip.write_bytes(
            "xl/workbook.xml",
            workbook.as_bytes(),
            ZipCompressionLevel::Medium,
        )?;
        let workbook_rels = build_workbook_rels_xml(sheet_count);
        zip.write_bytes(
            "xl/_rels/workbook.xml.rels",
            workbook_rels.as_bytes(),
            ZipCompressionLevel::Medium,
        )?;
        zip.write_bytes(
            "xl/styles.xml",
            STYLES_XML.as_bytes(),
            ZipCompressionLevel::Medium,
        )?;

        for sheet_idx in 0..sheet_count {
            let start = sheet_idx * chunk_size;
            let end = (start + chunk_size).min(entries.len());
            let slice = if start < entries.len() {
                &entries[start..end]
            } else {
                &[]
            };
            let sheet_path = format!("xl/worksheets/sheet{}.xml", sheet_idx + 1);
            let mut reader = SheetXmlStreamReader::new(slice, size_unit);
            zip.write_stream(
                &sheet_path,
                &mut reader,
                ZipCompressionLevel::Medium,
                |_| Ok(()),
            )?;
        }

        let mut buf_writer = zip.finish()?;
        buf_writer.flush()?;
        buf_writer
            .into_inner()
            .map_err(|e| e.into_error())
    })();

    match write_res {
        Ok(tx) => {
            tx.commit(AtomicCommitOptions::default()).map_err(|e| {
                format!("Failed to finalize XLSX file {}: {e}", out_path.display())
            })?;
            Ok(())
        }
        Err(e) => Err(format!(
            "Failed to write XLSX file {}: {e}",
            out_path.display()
        )),
    }
}

#[must_use]
pub fn ooxml_sanitize_and_escape(input: &str) -> String {
    let mut sanitized = String::with_capacity(input.len());
    let mut utf16_units = 0usize;

    let chars: Vec<char> = input.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        let code = ch as u32;
        let valid_xml_1_0 = matches!(code, 0x09 | 0x0A | 0x0D | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF);
        if !valid_xml_1_0 {
            i += 1;
            continue;
        }

        if ch == '_'
            && i + 6 < chars.len()
            && chars[i + 1] == 'x'
            && chars[i + 2].is_ascii_hexdigit()
            && chars[i + 3].is_ascii_hexdigit()
            && chars[i + 4].is_ascii_hexdigit()
            && chars[i + 5].is_ascii_hexdigit()
            && chars[i + 6] == '_'
        {
            let replacement = "_x005F_";
            if utf16_units + replacement.len() > MAX_EXCEL_CELL_UTF16_UNITS {
                break;
            }
            sanitized.push_str(replacement);
            utf16_units += replacement.len();
            i += 1;
            continue;
        }

        let ch_units = ch.len_utf16();
        if utf16_units + ch_units > MAX_EXCEL_CELL_UTF16_UNITS {
            break;
        }
        sanitized.push(ch);
        utf16_units += ch_units;
        i += 1;
    }

    let mut out = String::with_capacity(sanitized.len());
    for ch in sanitized.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

fn needs_xml_space_preserve(s: &str) -> bool {
    s.starts_with(char::is_whitespace)
        || s.ends_with(char::is_whitespace)
        || s.contains('\n')
        || s.contains('\r')
        || s.contains('\t')
}

fn push_inline_str_cell(out: &mut String, col: &str, row: usize, style: u32, text: &str) {
    let escaped = ooxml_sanitize_and_escape(text);
    if needs_xml_space_preserve(text) {
        out.push_str(&format!(
            "<c r=\"{col}{row}\" t=\"inlineStr\" s=\"{style}\"><is><t xml:space=\"preserve\">{escaped}</t></is></c>"
        ));
    } else {
        out.push_str(&format!(
            "<c r=\"{col}{row}\" t=\"inlineStr\" s=\"{style}\"><is><t>{escaped}</t></is></c>"
        ));
    }
}

fn push_num_cell(out: &mut String, col: &str, row: usize, style: u32, val: u64) {
    out.push_str(&format!(
        "<c r=\"{col}{row}\" s=\"{style}\"><v>{val}</v></c>"
    ));
}

enum SheetStreamPhase {
    Header,
    Rows(usize),
    Footer,
    Done,
}

struct SheetXmlStreamReader<'a> {
    entries: &'a [CollectorEntry],
    size_unit: SizeUnit,
    phase: SheetStreamPhase,
    pending: Vec<u8>,
    offset: usize,
}

impl<'a> SheetXmlStreamReader<'a> {
    fn new(entries: &'a [CollectorEntry], size_unit: SizeUnit) -> Self {
        Self {
            entries,
            size_unit,
            phase: SheetStreamPhase::Header,
            pending: Vec::with_capacity(4096),
            offset: 0,
        }
    }

    fn refill(&mut self) {
        self.pending.clear();
        self.offset = 0;

        let mut chunk = String::with_capacity(4096);
        match self.phase {
            SheetStreamPhase::Header => {
                chunk.push_str(SHEET_XML_HEADER);
                chunk.push_str("<row r=\"1\">");
                for (col, title) in [
                    ("A", "Full Path"),
                    ("B", "Name"),
                    ("C", "Type"),
                    ("D", "Created"),
                    ("E", "Modified"),
                    ("F", "Size (Bytes)"),
                    ("G", "Size"),
                ] {
                    push_inline_str_cell(&mut chunk, col, 1, 1, title);
                }
                chunk.push_str("</row>\n");
                self.phase = SheetStreamPhase::Rows(0);
            }
            SheetStreamPhase::Rows(mut idx) => {
                let batch_end = (idx + 64).min(self.entries.len());
                while idx < batch_end {
                    let entry = &self.entries[idx];
                    let row = idx + 2;
                    let path_str = entry.path.to_string_lossy();
                    let kind = if entry.is_dir { "Folder" } else { "File" };
                    let created = format_unix_timestamp(entry.created_unix_secs);
                    let modified = format_unix_timestamp(entry.modified_unix_secs);
                    let formatted_size = format_size(entry.allocated_bytes, self.size_unit);

                    chunk.push_str(&format!("<row r=\"{row}\">"));
                    push_inline_str_cell(&mut chunk, "A", row, 0, &path_str);
                    push_inline_str_cell(&mut chunk, "B", row, 0, &entry.name);
                    push_inline_str_cell(&mut chunk, "C", row, 0, kind);
                    push_inline_str_cell(&mut chunk, "D", row, 0, &created);
                    push_inline_str_cell(&mut chunk, "E", row, 0, &modified);
                    push_num_cell(&mut chunk, "F", row, 2, entry.allocated_bytes);
                    push_inline_str_cell(&mut chunk, "G", row, 0, &formatted_size);
                    chunk.push_str("</row>\n");
                    idx += 1;
                }
                if idx >= self.entries.len() {
                    self.phase = SheetStreamPhase::Footer;
                } else {
                    self.phase = SheetStreamPhase::Rows(idx);
                }
            }
            SheetStreamPhase::Footer => {
                let last_row = self.entries.len() + 1;
                chunk.push_str(&format!(
                    "</sheetData><autoFilter ref=\"A1:G{last_row}\"/></worksheet>"
                ));
                self.phase = SheetStreamPhase::Done;
            }
            SheetStreamPhase::Done => return,
        }

        self.pending = chunk.into_bytes();
    }
}

impl Read for SheetXmlStreamReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while self.offset >= self.pending.len() {
            if matches!(self.phase, SheetStreamPhase::Done) {
                return Ok(0);
            }
            self.refill();
        }
        let avail = &self.pending[self.offset..];
        let take = avail.len().min(buf.len());
        buf[..take].copy_from_slice(&avail[..take]);
        self.offset += take;
        Ok(take)
    }
}

fn build_content_types_xml(sheet_count: usize) -> String {
    let mut xml = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>
"#,
    );
    for idx in 1..=sheet_count {
        xml.push_str(&format!(
            "  <Override PartName=\"/xl/worksheets/sheet{idx}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>\n"
        ));
    }
    xml.push_str("</Types>");
    xml
}

fn build_workbook_xml(sheet_count: usize) -> String {
    let mut xml = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>
"#,
    );
    for idx in 1..=sheet_count {
        let name = if sheet_count == 1 {
            "Collector".to_string()
        } else {
            format!("Collector {idx}")
        };
        xml.push_str(&format!(
            "    <sheet name=\"{name}\" sheetId=\"{idx}\" r:id=\"rId{idx}\"/>\n"
        ));
    }
    xml.push_str("  </sheets>\n</workbook>");
    xml
}

fn build_workbook_rels_xml(sheet_count: usize) -> String {
    let mut xml = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
"#,
    );
    for idx in 1..=sheet_count {
        xml.push_str(&format!(
            "  <Relationship Id=\"rId{idx}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet{idx}.xml\"/>\n"
        ));
    }
    let styles_rid = sheet_count + 1;
    xml.push_str(&format!(
        "  <Relationship Id=\"rId{styles_rid}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/>\n"
    ));
    xml.push_str("</Relationships>");
    xml
}

const SHEET_XML_HEADER: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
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
"#;

const RELS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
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


