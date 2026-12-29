//! Document-level XMP. Project RDF/XML into fields a reader can browse without
//! resolving references, loading external resources or evaluating XML entities.
use crate::Document;
use hayro::hayro_syntax::object::{Array, Name, Stream};
use roxmltree::{Node, ParsingOptions};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::io::Read;

const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const XML: &str = "http://www.w3.org/XML/1998/namespace";
const MAX_BYTES: usize = 2 * 1024 * 1024;
const MAX_DEPTH: usize = 32;

/// A read-only view of the document's XMP packet, separate from the Info
/// dictionary. Values retain their text, including dates, identifiers and URLs.
/// Lists are arrays, language alternatives and structures are objects.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Xmp {
    /// Qualified property names, e.g. `dc:title` or `xmp:CreatorTool`.
    pub properties: Map<String, Value>,
    /// Prefix to namespace URI, including publisher-defined schemas.
    pub namespaces: BTreeMap<String, String>,
}

impl Document {
    /// Missing, malformed, unsupported or excessive packets are ignored. They
    /// never prevent reading the PDF or its other document properties.
    pub fn xmp(&self) -> Option<Xmp> {
        let stream = self.root().get::<Stream>("Metadata")?;
        let dict = stream.dict();
        let data = stream.raw_data();
        if data.len() > MAX_BYTES {
            return None;
        }
        let mut decoded = Vec::new();
        let bytes = if dict.contains_key("Filter") {
            let filter = dict.get::<Name>("Filter").or_else(|| {
                let array = dict.get::<Array>("Filter")?;
                let mut filters = array.iter::<Name>();
                let first = filters.next()?;
                filters.next().is_none().then_some(first)
            })?;
            if !matches!(filter.as_str(), "FlateDecode" | "Fl") {
                return None;
            }
            flate2::read::ZlibDecoder::new(data.as_ref())
                .take(MAX_BYTES as u64 + 1)
                .read_to_end(&mut decoded)
                .ok()?;
            decoded.as_slice()
        } else {
            data.as_ref()
        };
        parse(bytes)
    }
}

fn parse(bytes: &[u8]) -> Option<Xmp> {
    if bytes.len() > MAX_BYTES {
        return None;
    }
    let xml = std::str::from_utf8(bytes).ok()?;
    let document = roxmltree::Document::parse_with_options(
        xml,
        ParsingOptions {
            allow_dtd: false,
            nodes_limit: 32_768,
            ..Default::default()
        },
    )
    .ok()?;
    let rdf = document
        .descendants()
        .find(|n| n.has_tag_name((RDF, "RDF")))?;
    let mut packet = Xmp::default();
    let mut properties = Map::new();
    for description in rdf
        .children()
        .filter(|n| n.has_tag_name((RDF, "Description")))
    {
        packet.fields(description, &mut properties, 0)?;
    }
    packet.properties = properties;
    (!packet.properties.is_empty()).then_some(packet)
}

impl Xmp {
    fn key(&mut self, node: Node<'_, '_>, namespace: Option<&str>, local: &str) -> Option<String> {
        let Some(uri) = namespace else {
            return Some(local.into());
        };
        let prefix = match uri {
            RDF => "rdf",
            XML => "xml",
            "http://purl.org/dc/elements/1.1/" => "dc",
            "http://ns.adobe.com/pdf/1.3/" => "pdf",
            "http://ns.adobe.com/xap/1.0/" => "xmp",
            _ => node.lookup_prefix(uri).unwrap_or("ns"),
        };
        // Namespace bindings may change between descriptions. Never combine
        // unrelated properties just because their publishers chose the same prefix.
        if prefix.len() > 128 || uri.len() > 4096 {
            return None;
        }
        let mut name = prefix.to_owned();
        let mut i = 1;
        while self.namespaces.get(&name).is_some_and(|u| u != uri) {
            i += 1;
            name = format!("{prefix}{i}");
        }
        if !self.namespaces.contains_key(&name) {
            if self.namespaces.len() >= 256 {
                return None;
            }
            self.namespaces.insert(name.clone(), uri.to_string());
        }
        Some(format!("{name}:{local}"))
    }

    fn fields(
        &mut self,
        node: Node<'_, '_>,
        out: &mut Map<String, Value>,
        depth: usize,
    ) -> Option<()> {
        for attr in node.attributes() {
            if matches!(attr.namespace(), Some(RDF | XML) | None) {
                continue;
            }
            let key = self.key(node, attr.namespace(), attr.name())?;
            out.insert(key, Value::String(attr.value().to_owned()));
        }
        for child in node.children().filter(Node::is_element) {
            let tag = child.tag_name();
            let key = self.key(child, tag.namespace(), tag.name())?;
            out.insert(key, self.value(child, depth + 1)?);
        }
        Some(())
    }

    fn value(&mut self, node: Node<'_, '_>, depth: usize) -> Option<Value> {
        if depth > MAX_DEPTH {
            return None;
        }
        let first = node.first_element_child();
        if let Some(list) = first.filter(|n| {
            n.tag_name().namespace() == Some(RDF)
                && matches!(n.tag_name().name(), "Bag" | "Seq" | "Alt")
        }) {
            let items = || list.children().filter(|n| n.has_tag_name((RDF, "li")));
            if list.has_tag_name((RDF, "Alt"))
                && items().all(|n| n.attribute((XML, "lang")).is_some())
            {
                let mut languages = Map::new();
                for item in items() {
                    let language = item.attribute((XML, "lang"))?;
                    languages.insert(language.into(), self.value(item, depth + 1)?);
                }
                return Some(Value::Object(languages));
            }
            return items()
                .map(|n| self.value(n, depth + 1))
                .collect::<Option<Vec<_>>>()
                .map(Value::Array);
        }
        let mut fields = Map::new();
        if let Some(description) = first.filter(|n| n.has_tag_name((RDF, "Description"))) {
            self.fields(description, &mut fields, depth)?;
        } else {
            self.fields(node, &mut fields, depth)?;
        }
        let literal = if let Some(resource) = node.attribute((RDF, "resource")) {
            resource.to_owned()
        } else {
            node.children()
                .filter(Node::is_text)
                .filter_map(|n| n.text())
                .collect::<String>()
        };
        if fields.is_empty()
            && first.is_none()
            && node.attribute((RDF, "parseType")) != Some("Resource")
        {
            return Some(Value::String(literal));
        }
        if !literal.trim().is_empty() {
            fields.insert("rdf:value".into(), Value::String(literal));
        }
        Some(Value::Object(fields))
    }
}
