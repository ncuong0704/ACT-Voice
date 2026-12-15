use std::{collections::HashMap, fs::File, io::Read, path::Path};

use roxmltree::{Document, Node};
use zip::result::ZipError;
use zip::ZipArchive;

use crate::Result;

const WORD_NAMESPACES: [&str; 2] = [
    "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
    "http://purl.oclc.org/ooxml/wordprocessingml/main",
];
const INVALID_WORD: &str = "Không đọc được tệp Word (.docx).";
const MAX_DOCUMENT_BYTES: u64 = 16 * 1024 * 1024;
type Letter = (char, bool);

pub fn read(path: &Path) -> Result<Vec<String>> {
    let file = File::open(path).map_err(|_| INVALID_WORD)?;
    let mut archive = ZipArchive::new(file).map_err(|_| INVALID_WORD)?;
    let xml = read_part(&mut archive, "word/document.xml")?.ok_or(INVALID_WORD)?;
    let styles_xml = read_part(&mut archive, "word/styles.xml")?;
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

    let styles = styles_xml
        .as_deref()
        .and_then(|xml| Document::parse(xml).ok());
    let mut styles = Styles::new(styles.as_ref().map(Document::root_element), namespace);
    let child = |node, name| word_child(node, namespace, name);
    let is_paragraph = |node: &roxmltree::Node<'_, '_>| node.has_tag_name((namespace, "p"));
    let mut paragraphs = Vec::new();
    for paragraph in body.descendants().filter(is_paragraph) {
        let style_id = child(paragraph, "pPr")
            .and_then(|properties| child(properties, "pStyle"))
            .and_then(|node| node.attribute((namespace, "val")));
        // Word styles toggle inherited bold, while direct run formatting sets it.
        let paragraph_bold =
            styles.default_bold ^ styles.toggles_bold(style_id.or(styles.default_paragraph));
        let mut text = Vec::new();
        for run in paragraph
            .descendants()
            .filter(|node| node.has_tag_name((namespace, "r")))
            .filter(|run| run.ancestors().find(is_paragraph) == Some(paragraph))
        {
            let properties = child(run, "rPr");
            let bold = if let Some(bold) = properties.and_then(|node| child(node, "b")) {
                enabled(bold, namespace)
            } else {
                let style_id = properties
                    .and_then(|node| child(node, "rStyle"))
                    .and_then(|node| node.attribute((namespace, "val")));
                paragraph_bold ^ styles.toggles_bold(style_id)
            };
            for node in run
                .children()
                .filter(|node| node.tag_name().namespace() == Some(namespace))
            {
                let content = match node.tag_name().name() {
                    "t" => node.text().unwrap_or_default(),
                    "br" | "cr" => "\n",
                    "tab" => "\t",
                    _ => continue,
                };
                text.extend(content.chars().map(|character| (character, bold)));
            }
        }
        paragraphs.extend(
            text.split(|&(character, _)| character == '\n')
                .map(trimmed)
                .filter(|line| !line.is_empty())
                .map(|line| render(line.to_vec())),
        );
    }

    if paragraphs.is_empty() {
        return Err("Tệp Word không có nội dung văn bản.".into());
    }
    Ok(paragraphs)
}

fn read_part(archive: &mut ZipArchive<File>, name: &str) -> Result<Option<String>> {
    let part = match archive.by_name(name) {
        Ok(part) => part,
        Err(ZipError::FileNotFound) => return Ok(None),
        Err(_) => return Err(INVALID_WORD.into()),
    };
    let mut xml = String::new();
    part.take(MAX_DOCUMENT_BYTES + 1)
        .read_to_string(&mut xml)
        .map_err(|_| INVALID_WORD)?;
    if xml.len() as u64 > MAX_DOCUMENT_BYTES {
        return Err("Nội dung tệp Word quá lớn để nạp.".into());
    }
    Ok(Some(xml))
}

fn word_child<'a, 'input>(
    node: Node<'a, 'input>,
    namespace: &str,
    name: &str,
) -> Option<Node<'a, 'input>> {
    node.children()
        .find(|child| child.has_tag_name((namespace, name)))
}

fn enabled(node: Node<'_, '_>, namespace: &str) -> bool {
    !matches!(
        node.attribute((namespace, "val")),
        Some("false" | "off" | "0")
    )
}

#[derive(Default)]
struct Styles<'a> {
    default_bold: bool,
    default_paragraph: Option<&'a str>,
    entries: HashMap<&'a str, (Option<&'a str>, bool)>,
    resolved: HashMap<&'a str, bool>,
}

impl<'a> Styles<'a> {
    fn new(root: Option<Node<'a, '_>>, namespace: &str) -> Self {
        let mut styles = Self::default();
        let Some(root) = root.filter(|node| node.has_tag_name((namespace, "styles"))) else {
            return styles;
        };
        let child = |node, name| word_child(node, namespace, name);
        let defaults = child(root, "docDefaults").and_then(|node| child(node, "rPrDefault"));
        styles.default_bold = defaults
            .and_then(|node| child(node, "rPr"))
            .and_then(|node| child(node, "b"))
            .is_some_and(|node| enabled(node, namespace));
        for style in root
            .children()
            .filter(|node| node.has_tag_name((namespace, "style")))
        {
            let Some(id) = style.attribute((namespace, "styleId")) else {
                continue;
            };
            if style.attribute((namespace, "type")) == Some("paragraph")
                && matches!(
                    style.attribute((namespace, "default")),
                    Some("true" | "on" | "1")
                )
            {
                styles.default_paragraph = Some(id);
            }
            let parent =
                child(style, "basedOn").and_then(|node| node.attribute((namespace, "val")));
            let bold = child(style, "rPr")
                .and_then(|node| child(node, "b"))
                .is_some_and(|node| enabled(node, namespace));
            styles.entries.insert(id, (parent, bold));
        }
        styles
    }

    fn toggles_bold(&mut self, mut id: Option<&'a str>) -> bool {
        let mut chain = Vec::new();
        let mut bold = false;
        while let Some(key) = id {
            if let Some(&resolved) = self.resolved.get(key) {
                bold = resolved;
                break;
            }
            let Some(&(parent, toggle)) = self.entries.get(key) else {
                break;
            };
            if chain.len() == self.entries.len() {
                self.resolved
                    .extend(chain.into_iter().map(|(key, _)| (key, false)));
                return false;
            }
            chain.push((key, toggle));
            id = parent;
        }
        for (key, toggle) in chain.into_iter().rev() {
            bold ^= toggle;
            self.resolved.insert(key, bold);
        }
        bold
    }
}

fn trimmed(text: &[Letter]) -> &[Letter] {
    let start = text
        .iter()
        .position(|&(ch, _)| !ch.is_whitespace())
        .unwrap_or(text.len());
    let end = text
        .iter()
        .rposition(|&(ch, _)| !ch.is_whitespace())
        .map_or(start, |i| i + 1);
    &text[start..end]
}

fn render(mut text: Vec<Letter>) -> String {
    // Keep existing speech tags and their scope intact when importing formatted scripts.
    let mut index = 0;
    let mut active = false;
    while index < text.len() {
        if text[index].0 == '[' {
            let rest = &text[index + 1..];
            if let Some(end) = rest
                .iter()
                .position(|&(ch, _)| matches!(ch, '[' | ']'))
                .filter(|&end| rest[end].0 == ']')
            {
                let tag: String = rest[..end]
                    .iter()
                    .map(|&(ch, _)| ch.to_ascii_lowercase())
                    .collect();
                let name = tag.strip_prefix('/').unwrap_or(&tag);
                if matches!(name, "emphasis" | "slow" | "fast" | "spell") {
                    active = !tag.starts_with('/');
                }
                let after = index + end + 2;
                for (_, bold) in &mut text[index..after] {
                    *bold = false;
                }
                index = after;
                continue;
            }
        }
        if active {
            text[index].1 = false;
        }
        index += 1;
    }
    let mut result = String::new();
    for run in text.chunk_by(|left, right| left.1 == right.1) {
        let content: String = run.iter().map(|&(character, _)| character).collect();
        let spoken = content.trim();
        if !run[0].1 || spoken.is_empty() {
            result.push_str(&content);
            continue;
        }
        let start = content.len() - content.trim_start().len();
        result.push_str(&content[..start]);
        result.push_str("[emphasis]");
        result.push_str(spoken);
        result.push_str("[/emphasis]");
        result.push_str(&content[start + spoken.len()..]);
    }
    result
}
