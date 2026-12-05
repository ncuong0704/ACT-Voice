use std::{fs::File, io::Read, path::Path};

use roxmltree::Document;
use zip::ZipArchive;

use crate::Result;

const WORD_NAMESPACES: [&str; 2] = [
    "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
    "http://purl.oclc.org/ooxml/wordprocessingml/main",
];
const INVALID_WORD: &str = "Không đọc được tệp Word (.docx).";
const MAX_DOCUMENT_BYTES: u64 = 16 * 1024 * 1024;

pub fn read(path: &Path) -> Result<Vec<String>> {
    let file = File::open(path).map_err(|_| INVALID_WORD)?;
    let mut archive = ZipArchive::new(file).map_err(|_| INVALID_WORD)?;
    let document = archive
        .by_name("word/document.xml")
        .map_err(|_| INVALID_WORD)?;
    let mut xml = String::new();
    document
        .take(MAX_DOCUMENT_BYTES + 1)
        .read_to_string(&mut xml)
        .map_err(|_| INVALID_WORD)?;
    if xml.len() as u64 > MAX_DOCUMENT_BYTES {
        return Err("Nội dung tệp Word quá lớn để nạp.".into());
    }

    let document = Document::parse(&xml).map_err(|_| INVALID_WORD)?;
    let root = document.root_element();
    let namespace = root
        .tag_name()
        .namespace()
        .filter(|namespace| {
            WORD_NAMESPACES.contains(namespace) && root.tag_name().name() == "document"
        })
        .ok_or(INVALID_WORD)?;
    let body = root
        .children()
        .find(|node| node.has_tag_name((namespace, "body")))
        .ok_or(INVALID_WORD)?;
    let is_paragraph = |node: &roxmltree::Node<'_, '_>| node.has_tag_name((namespace, "p"));
    let mut paragraphs = Vec::new();
    for paragraph in body.descendants().filter(is_paragraph) {
        let mut text = String::new();
        for node in paragraph
            .descendants()
            .filter(|node| node.tag_name().namespace() == Some(namespace))
        {
            let content = match node.tag_name().name() {
                "t" => node.text().unwrap_or_default(),
                "br" | "cr" => "\n",
                "tab" => "\t",
                _ => continue,
            };
            if node.ancestors().find(is_paragraph) == Some(paragraph) {
                text.push_str(content);
            }
        }
        paragraphs.extend(
            text.lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_owned),
        );
    }

    if paragraphs.is_empty() {
        return Err("Tệp Word không có nội dung văn bản.".into());
    }
    Ok(paragraphs)
}
